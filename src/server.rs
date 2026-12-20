use crate::{
    config::Config,
    ipc,
    session::{Session, take_option},
    wire::{self, Request, Response},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_PEER_QUEUE: usize = 64;
const MAX_SUB_QUEUE: usize = 32;

struct Subscription {
    session: String,
    cursor: u64,
}

struct PendingWait {
    session: String,
    after: u64,
    deadline: Instant,
}

struct Peer {
    socket: UnixStream,
    input: Vec<u8>,
    replies: VecDeque<Vec<u8>>,
    writing: Option<(Vec<u8>, usize)>,
    pending: Option<Vec<u8>>,
    hello: bool,
    attachment: Option<(String, u64)>,
    subscription: Option<Subscription>,
    wait: Option<PendingWait>,
    dead: bool,
    close_after_write: bool,
    created: Instant,
    last_frame: Instant,
}
impl Peer {
    fn new(socket: UnixStream) -> Result<Self> {
        ipc::check_peer(&socket)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            input: vec![],
            replies: VecDeque::new(),
            writing: None,
            pending: None,
            hello: false,
            attachment: None,
            subscription: None,
            wait: None,
            dead: false,
            close_after_write: false,
            created: Instant::now(),
            last_frame: Instant::now() - Duration::from_secs(1),
        })
    }
    fn reply(&mut self, response: Response) -> Result<()> {
        ensure!(
            self.replies.len() < MAX_PEER_QUEUE,
            "too many queued responses"
        );
        self.replies.push_back(ipc::encode(&response)?);
        Ok(())
    }
    fn read(&mut self) -> Result<Vec<Request>> {
        let mut buffer = [0; 16384];
        for _ in 0..4 {
            match self.socket.read(&mut buffer) {
                Ok(0) => {
                    self.dead = true;
                    break;
                }
                Ok(n) => self.input.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
            ensure!(self.input.len() <= 300_000, "incoming queue exceeds limit");
        }
        let mut messages = vec![];
        for _ in 0..16 {
            if self.input.len() < 4 {
                break;
            }
            let length = u32::from_be_bytes(self.input[..4].try_into().unwrap()) as usize;
            ensure!(length > 0 && length <= 262_144, "invalid request length");
            if self.input.len() < length + 4 {
                break;
            }
            messages.push(serde_json::from_slice(&self.input[4..length + 4])?);
            self.input.drain(..length + 4);
        }
        Ok(messages)
    }
    fn flush(&mut self) -> Result<()> {
        let mut budget = 65536;
        while budget > 0 {
            if self.writing.is_none() {
                self.writing = self
                    .replies
                    .pop_front()
                    .or_else(|| self.pending.take())
                    .map(|b| (b, 0));
            }
            let Some((bytes, offset)) = &mut self.writing else {
                break;
            };
            let end = (*offset + budget).min(bytes.len());
            match self.socket.write(&bytes[*offset..end]) {
                Ok(0) => bail!("socket closed"),
                Ok(n) => {
                    *offset += n;
                    budget -= n;
                    if *offset == bytes.len() {
                        self.writing = None;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        if self.close_after_write && self.writing.is_none() && self.replies.is_empty() {
            self.dead = true;
        }
        Ok(())
    }
}
struct SocketGuard(std::path::PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn startup_lock(path: &std::path::Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.with_extension("lock"))?;
    ensure!(
        file.metadata()?.uid() == unsafe { libc::geteuid() },
        "startup lock owner mismatch"
    );
    ensure!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
        "daemon already running or starting"
    );
    Ok(file)
}
pub fn run() -> Result<()> {
    let config = Config::load()?;
    let path = ipc::socket_path()?;
    let _lock = startup_lock(&path)?;
    if path.exists() {
        ensure!(
            UnixStream::connect(&path).is_err(),
            "a daemon is already listening"
        );
        let metadata = std::fs::symlink_metadata(&path)?;
        use std::os::unix::fs::FileTypeExt;
        ensure!(
            metadata.file_type().is_socket() && metadata.uid() == unsafe { libc::geteuid() },
            "refusing to replace an unowned or non-socket path"
        );
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path).context("bind daemon socket")?;
    let _guard = SocketGuard(path.clone());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let socket = path.to_string_lossy().into_owned();
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    let snapshot = std::path::PathBuf::from(format!("{socket}.layout"));
    let (mut sessions, mut next_session) =
        crate::session::recovery::load(&snapshot, &config, &socket)?;
    let mut peers: BTreeMap<u64, Peer> = BTreeMap::new();
    let mut next_peer = 1;
    let mut next_lease = 1;
    let mut sequence = 0;
    while !stop.load(Ordering::Relaxed) {
        for _ in 0..8 {
            match listener.accept() {
                Ok((stream, _)) => {
                    if peers.len() < 32 {
                        if let Ok(peer) = Peer::new(stream) {
                            peers.insert(next_peer, peer);
                            next_peer += 1;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        let ids: Vec<_> = peers.keys().copied().collect();
        for id in &ids {
            let requests = match peers.get_mut(id).unwrap().read() {
                Ok(r) => r,
                Err(_) => {
                    peers.get_mut(id).unwrap().dead = true;
                    continue;
                }
            };
            if !requests.is_empty() {
                peers.get_mut(id).unwrap().created = Instant::now();
            }
            for request in requests {
                if peers[id].dead || peers[id].close_after_write {
                    break;
                }
                let outcome = (|| -> Result<()> {
                    if let Request::Hello { version } = request {
                        ensure!(
                            !peers[id].hello && version == wire::VERSION,
                            "incompatible protocol version"
                        );
                        peers.get_mut(id).unwrap().hello = true;
                        return peers.get_mut(id).unwrap().reply(Response::Hello {
                            version: wire::VERSION,
                        });
                    }
                    ensure!(peers[id].hello, "Hello required before requests");
                    match request {
                        Request::Command {
                            session,
                            origin,
                            args,
                        } => {
                            ensure!(
                                args.len() <= 256 && args.iter().all(|s| s.len() <= 8192),
                                "command exceeds limits"
                            );
                            let words: Vec<_> = args.iter().map(String::as_str).collect();
                            let value=match words.as_slice(){
                                ["new",name,rest @ ..]=>{
                                    ensure!(sessions.len()<32,"session limit (32) reached");ensure!(!sessions.values().any(|s|s.name==*name),"session already exists");
                                    let mut rest:Vec<_>=rest.iter().map(|s|(*s).to_owned()).collect();let cwd=take_option(&mut rest,"--cwd")?;ensure!(rest.is_empty(),"invalid new option");
                                    let sid=format!("s{next_session}");
                                    let s=Session::new(sid.clone(),(*name).into(),config.clone(),&socket,cwd.as_deref())?;let value=s.info();sessions.insert(sid,s);next_session+=1;value
                                }
                                ["list"]=>json!(sessions.values().map(|s|json!({"id":s.id,"name":s.name,"windows":s.windows().count(),"attached":peers.values().any(|p|p.attachment.as_ref().is_some_and(|(sid,_)|*sid==s.id)&&!p.dead)})).collect::<Vec<_>>()),
                                ["end",target]=>{
                                    let sid=resolve(&sessions,Some(target))?;
                                    sessions.remove(&sid);
                                    for p in peers.values_mut(){
                                        let attached=p.attachment.as_ref().is_some_and(|(s,_)|*s==sid);
                                        let subscribed=p.subscription.as_ref().is_some_and(|s|s.session==sid);
                                        let waiting=p.wait.as_ref().is_some_and(|w|w.session==sid);
                                        if attached||subscribed||waiting{
                                            if attached{p.attachment=None;p.pending=None;}
                                            if subscribed{p.subscription=None;}
                                            if waiting{p.wait=None;}
                                            p.reply(Response::Ended)?;
                                            p.close_after_write=true;
                                        }
                                    }
                                    json!({"ended":sid})
                                }
                                ["shutdown"]=>{ensure!(sessions.is_empty(),"end all sessions before shutdown");stop.store(true,Ordering::Relaxed);json!({"shutdown":true})}
                                _=>{let sid=resolve(&sessions,session.as_deref())?;sessions.get_mut(&sid).unwrap().command(&args,origin,&socket)?}
                            };
                            peers
                                .get_mut(id)
                                .unwrap()
                                .reply(Response::Result { value })?;
                        }
                        Request::Attach {
                            session,
                            width,
                            height,
                            takeover,
                        } => {
                            wire::dimensions(width, height)?;
                            ensure!(peers[id].attachment.is_none(), "already attached");
                            ensure!(
                                peers[id].wait.is_none() && peers[id].subscription.is_none(),
                                "cancel wait and unsubscribe before attaching"
                            );
                            let sid = resolve(&sessions, Some(&session))?;
                            let old = peers
                                .iter()
                                .find(|(_, p)| {
                                    !p.dead
                                        && !p.close_after_write
                                        && p.attachment.as_ref().is_some_and(|(s, _)| *s == sid)
                                })
                                .map(|(id, _)| *id);
                            ensure!(old.is_none() || takeover, "session busy; use --takeover");
                            if let Some(old) = old {
                                let p = peers.get_mut(&old).unwrap();
                                p.attachment = None;
                                p.pending = None;
                                p.reply(Response::Revoked)?;
                                p.close_after_write = true;
                            }
                            let s = sessions.get_mut(&sid).unwrap();
                            s.live();
                            s.resize(width, height)?;
                            s.reflow(true)?;
                            s.last_frame = None;
                            let lease = next_lease;
                            next_lease += 1;
                            let p = peers.get_mut(id).unwrap();
                            p.attachment = Some((sid, lease));
                            p.reply(Response::Attached {
                                lease,
                                config: s.config.clone(),
                            })?;
                        }
                        Request::Read { session } => {
                            let sid = resolve(&sessions, Some(&session))?;
                            let (name, pane) = {
                                let s = sessions.get_mut(&sid).context("unknown session")?;
                                (s.name.clone(), s.read_pane()?)
                            };
                            let (width, height) = (pane.grid.width, pane.grid.height);
                            peers.get_mut(id).unwrap().reply(Response::Read {
                                session: name,
                                sequence: pane.sequence,
                                revision: pane.revision,
                                width,
                                height,
                                text: pane.text,
                                grid: pane.grid,
                            })?;
                        }
                        Request::Send {
                            session,
                            target,
                            text,
                            submit,
                        } => {
                            let sid = resolve(&sessions, Some(&session))?;
                            let bytes = sessions
                                .get_mut(&sid)
                                .context("unknown session")?
                                .send(target, &text, submit)?;
                            peers.get_mut(id).unwrap().reply(Response::Sent {
                                target,
                                bytes,
                                submitted: submit,
                            })?;
                        }
                        Request::Wait {
                            session,
                            after,
                            timeout_ms,
                        } => {
                            ensure!(peers[id].wait.is_none(), "wait already pending");
                            ensure!(
                                timeout_ms <= wire::MAX_WAIT_MS,
                                "timeout exceeds {} ms",
                                wire::MAX_WAIT_MS
                            );
                            let sid = resolve(&sessions, Some(&session))?;
                            let s = sessions.get(&sid).context("unknown session")?;
                            let base = after.unwrap_or_else(|| s.event_sequence());
                            let next = s.events_after(base, 1).events.into_iter().next();
                            if let Some(event) = next {
                                let sequence = event.sequence;
                                peers.get_mut(id).unwrap().reply(Response::Wait {
                                    event: Some(event),
                                    sequence,
                                    outcome: wire::WaitOutcome::Event,
                                })?;
                            } else if timeout_ms == 0 {
                                peers.get_mut(id).unwrap().reply(Response::Wait {
                                    event: None,
                                    sequence: base,
                                    outcome: wire::WaitOutcome::Timeout,
                                })?;
                            } else {
                                peers.get_mut(id).unwrap().wait = Some(PendingWait {
                                    session: sid,
                                    after: base,
                                    deadline: Instant::now() + Duration::from_millis(timeout_ms),
                                });
                            }
                        }
                        Request::Subscribe { session, after } => {
                            ensure!(
                                peers[id].attachment.is_none(),
                                "subscription requires an unattached connection"
                            );
                            ensure!(peers[id].subscription.is_none(), "already subscribed");
                            let sid = resolve(&sessions, Some(&session))?;
                            let s = sessions.get(&sid).context("unknown session")?;
                            let base = after.unwrap_or_else(|| s.event_sequence());
                            let name = s.name.clone();
                            let p = peers.get_mut(id).unwrap();
                            p.subscription = Some(Subscription {
                                session: sid,
                                cursor: base,
                            });
                            p.reply(Response::Subscribed {
                                session: name,
                                sequence: base,
                            })?;
                        }
                        Request::Cancel => {
                            let p = peers.get_mut(id).unwrap();
                            if let Some(wait) = p.wait.take() {
                                p.reply(Response::Wait {
                                    event: None,
                                    sequence: wait.after,
                                    outcome: wire::WaitOutcome::Cancelled,
                                })?;
                                p.reply(Response::Cancelled { cancelled: true })?;
                            } else {
                                p.reply(Response::Cancelled { cancelled: false })?;
                            }
                        }
                        Request::Unsubscribe => {
                            let p = peers.get_mut(id).unwrap();
                            let unsubscribed = p.subscription.take().is_some();
                            p.reply(Response::Unsubscribed { unsubscribed })?;
                        }
                        Request::Hello { .. } => unreachable!(),
                        request => {
                            let (sid, current) = peers[id]
                                .attachment
                                .clone()
                                .context("no active attachment")?;
                            let s = sessions.get_mut(&sid).context("session ended")?;
                            let lease = match &request {
                                Request::Input { lease, .. }
                                | Request::Paste { lease, .. }
                                | Request::Mouse { lease, .. }
                                | Request::Resize { lease, .. }
                                | Request::Act { lease, .. }
                                | Request::History { lease, .. }
                                | Request::Scroll { lease, .. }
                                | Request::Live { lease }
                                | Request::Detach { lease } => *lease,
                                _ => unreachable!(),
                            };
                            ensure!(lease == current, "stale attachment lease");
                            match request {
                                Request::Input { bytes, .. } => s.input(&bytes)?,
                                Request::Paste { target, bytes, .. } => s.paste(target, &bytes)?,
                                Request::Mouse {
                                    target,
                                    x,
                                    y,
                                    button,
                                    release,
                                    ..
                                } => s.mouse(target, x, y, button, release)?,
                                Request::Resize { width, height, .. } => s.resize(width, height)?,
                                Request::Act { action, .. } => s.act(action, &socket)?,
                                Request::Scroll { lines, .. } => s.scroll(lines),
                                Request::History { target, .. } => {
                                    ensure!(s.copy == Some(target), "history source changed");
                                    ensure!(
                                        peers[id].replies.is_empty(),
                                        "previous reply still queued"
                                    );
                                    let snapshot = s
                                        .jobs
                                        .get(&target)
                                        .context("history source closed")?
                                        .runtime
                                        .history()?;
                                    peers
                                        .get_mut(id)
                                        .unwrap()
                                        .reply(Response::History { target, snapshot })?;
                                }
                                Request::Live { .. } => s.live(),
                                Request::Detach { .. } => {
                                    s.live();
                                    let p = peers.get_mut(id).unwrap();
                                    p.attachment = None;
                                    p.pending = None;
                                    p.reply(Response::Ended)?;
                                    p.close_after_write = true;
                                }
                                _ => unreachable!(),
                            }
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = outcome {
                    let code = wire::ErrorCode::of(&error);
                    let p = peers.get_mut(id).unwrap();
                    if p.reply(Response::Error {
                        code,
                        message: format!("{error:#}"),
                    })
                    .is_err()
                    {
                        p.dead = true;
                    }
                    if !p.hello {
                        p.close_after_write = true;
                    }
                }
            }
        }
        for s in sessions.values_mut() {
            s.pump()?;
        }
        for id in ids {
            let p = peers.get_mut(&id).unwrap();
            if let Some((sid, after, deadline)) = p
                .wait
                .as_ref()
                .map(|wait| (wait.session.clone(), wait.after, wait.deadline))
            {
                if let Some(s) = sessions.get(&sid) {
                    if let Some(event) = s.events_after(after, 1).events.into_iter().next() {
                        let sequence = event.sequence;
                        p.wait = None;
                        p.reply(Response::Wait {
                            event: Some(event),
                            sequence,
                            outcome: wire::WaitOutcome::Event,
                        })?;
                    } else if Instant::now() >= deadline {
                        p.wait = None;
                        p.reply(Response::Wait {
                            event: None,
                            sequence: after,
                            outcome: wire::WaitOutcome::Timeout,
                        })?;
                    }
                } else {
                    p.wait = None;
                    if !p.close_after_write {
                        p.reply(Response::Ended)?;
                        p.close_after_write = true;
                    }
                }
            }
            if let Some((sid, cursor)) = p
                .subscription
                .as_ref()
                .map(|sub| (sub.session.clone(), sub.cursor))
            {
                if let Some(s) = sessions.get(&sid) {
                    let capacity = MAX_SUB_QUEUE.saturating_sub(p.replies.len());
                    if capacity > 0 {
                        let delivery = s.events_after(cursor, capacity);
                        let mut next_cursor = cursor;
                        if let Some((after, next)) = delivery.gap {
                            if p.replies.len() < MAX_SUB_QUEUE {
                                p.reply(Response::Gap { after, next })?;
                                next_cursor = next.saturating_sub(1);
                            }
                        }
                        for event in delivery.events {
                            if p.replies.len() >= MAX_SUB_QUEUE {
                                break;
                            }
                            let sequence = event.sequence;
                            p.reply(Response::Event { event })?;
                            next_cursor = sequence;
                        }
                        if let Some(sub) = p.subscription.as_mut() {
                            sub.cursor = next_cursor;
                        }
                    }
                } else {
                    p.subscription = None;
                    if !p.close_after_write {
                        p.reply(Response::Ended)?;
                        p.close_after_write = true;
                    }
                }
            }
            if let Some((sid, _)) = &p.attachment {
                if let Some(s) = sessions.get_mut(sid) {
                    let interval = Duration::from_secs_f64(1.0 / f64::from(s.config.fps));
                    if (s.dirty || s.motion.active(Instant::now()))
                        && p.last_frame.elapsed() >= interval
                    {
                        let frame = s.compose();
                        s.dirty = s.motion.active(Instant::now());
                        if s.last_frame.as_ref() != Some(&frame) {
                            sequence += 1;
                            p.pending = Some(ipc::encode(&Response::Frame {
                                sequence,
                                revision: s.revision,
                                grid: frame.clone(),
                            })?);
                            s.last_frame = Some(frame);
                        }
                        p.last_frame = Instant::now();
                    }
                }
            }
            if (!p.hello
                || (p.attachment.is_none() && p.subscription.is_none() && p.wait.is_none()))
                && p.created.elapsed() > Duration::from_secs(10)
            {
                p.dead = true;
            }
            if p.flush().is_err() {
                p.dead = true;
            }
        }
        peers.retain(|_, p| !p.dead);
        std::thread::sleep(Duration::from_millis(5));
    }
    crate::session::recovery::save(&snapshot, &sessions, next_session)?;
    // Owned runtimes terminate and reap on drop; the socket guard permits a clean restart.
    Ok(())
}
fn resolve(sessions: &BTreeMap<String, Session>, target: Option<&str>) -> Result<String> {
    if let Some(target) = target {
        return sessions
            .values()
            .find(|s| s.id == target || s.name == target)
            .map(|s| s.id.clone())
            .context("unknown session");
    }
    ensure!(
        sessions.len() == 1,
        "specify --session NAME (session is ambiguous or absent)"
    );
    Ok(sessions.keys().next().unwrap().clone())
}
