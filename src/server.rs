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

struct Peer {
    socket: UnixStream,
    input: Vec<u8>,
    replies: VecDeque<Vec<u8>>,
    writing: Option<(Vec<u8>, usize)>,
    pending: Option<Vec<u8>>,
    hello: bool,
    attachment: Option<(String, u64)>,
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
            dead: false,
            close_after_write: false,
            created: Instant::now(),
            last_frame: Instant::now() - Duration::from_secs(1),
        })
    }
    fn reply(&mut self, response: Response) -> Result<()> {
        ensure!(self.replies.len() < 16, "too many queued responses");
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
    let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
    let mut peers: BTreeMap<u64, Peer> = BTreeMap::new();
    let mut next_peer = 1;
    let mut next_session = 1;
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
                                ["list"]=>json!(sessions.values().map(|s|json!({"id":s.id,"name":s.name,"windows":s.jobs.len(),"attached":peers.values().any(|p|p.attachment.as_ref().is_some_and(|(sid,_)|*sid==s.id)&&!p.dead)})).collect::<Vec<_>>()),
                                ["end",target]=>{let sid=resolve(&sessions,Some(target))?;sessions.remove(&sid);for p in peers.values_mut(){if p.attachment.as_ref().is_some_and(|(s,_)|*s==sid){p.attachment=None;p.pending=None;p.reply(Response::Ended)?;p.close_after_write=true;}}json!({"ended":sid})}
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
                    let p = peers.get_mut(id).unwrap();
                    if p.reply(Response::Error {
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
            if (!p.hello || p.attachment.is_none()) && p.created.elapsed() > Duration::from_secs(10)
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
