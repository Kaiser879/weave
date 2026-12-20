use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const LIMIT: u64 = 8 * 1024 * 1024;
type Sessions = BTreeMap<String, Session>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    next_session: u64,
    sessions: Vec<Saved>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    id: String,
    name: String,
    model: Model,
    hidden: BTreeMap<WindowId, Hidden>,
    shells: BTreeMap<WindowId, String>,
}

fn width(w: Width) -> Result<()> {
    ensure!(
        match w {
            Width::Auto => true,
            Width::Cells(n) => (12..=400).contains(&n),
            Width::Fraction(n, d) => n > 0 && n <= d,
        },
        "invalid layout width"
    );
    Ok(())
}

impl Saved {
    fn capture(s: &Session) -> Self {
        let mut model = s.model.clone();
        model.restore.clear();
        let shells = s
            .jobs
            .iter()
            .filter(|(_, j)| matches!(j.launch.restart, Restart::Shell) && j.closing.is_none())
            .map(|(id, j)| (*id, j.launch.cwd.clone()))
            .collect();
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            model,
            hidden: s.hidden.clone(),
            shells,
        }
    }
    fn validate(&self) -> Result<()> {
        valid_name(&self.name)?;
        let m = &self.model;
        ensure!(
            m.workspaces.len() <= 128
                && m.shown.len() <= 128
                && self.hidden.len() <= 128
                && m.restore.is_empty()
                && m.outer_offset.unsigned_abs() <= 1_000_000,
            "invalid layout bounds"
        );
        let mut ids = BTreeSet::new();
        let mut columns = BTreeMap::new();
        let mut names = BTreeSet::new();
        let mut windows = BTreeSet::new();
        for ws in &m.workspaces {
            valid_name(&ws.name)?;
            ensure!(
                names.insert(&ws.name)
                    && ids.insert(ws.id.0)
                    && ws.offset.unsigned_abs() <= 1_000_000,
                "invalid workspace"
            );
            width(ws.width)?;
            for c in &ws.columns {
                ensure!(
                    ids.insert(c.id.0) && c.vertical_offset.unsigned_abs() <= 1_000_000,
                    "invalid column"
                );
                columns.insert(c.id, ws.id);
                width(c.width)?;
                if let Some(w) = c.saved_width {
                    width(w)?;
                }
                for w in &c.windows {
                    ensure!(
                        ids.insert(w.id.0) && windows.insert(w.id) && (1..=100).contains(&w.weight),
                        "invalid window"
                    );
                }
            }
        }
        for (&id, h) in &self.hidden {
            ensure!(
                id == h.window.id
                    && ids.insert(id.0)
                    && windows.insert(id)
                    && m.workspace(h.workspace).is_some()
                    && h.index < 128
                    && (1..=100).contains(&h.window.weight),
                "invalid hidden window"
            );
            width(h.width)?;
            if let Some(owner) = columns.insert(h.column, h.workspace) {
                ensure!(owner == h.workspace, "invalid hidden column")
            } else {
                ensure!(ids.insert(h.column.0), "duplicate column")
            }
        }
        ensure!(
            windows.len() <= 128
                && (1..=u64::MAX / 2).contains(&m.next_id)
                && ids.iter().all(|i| (1..m.next_id).contains(i)),
            "invalid window count or allocator"
        );
        ensure!(
            self.shells.iter().all(|(id, path)| windows.contains(id)
                && path.len() <= 4096
                && Path::new(path).is_absolute()
                && !path.contains('\0')),
            "invalid shell slot"
        );
        m.validate()?;
        let mut checked = m.clone();
        checked.repair_scope();
        ensure!(checked.scope == m.scope, "invalid scope");
        Ok(())
    }
}

impl Snapshot {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.sessions.len() <= 32
                && (1..=u64::MAX / 2).contains(&self.next_session),
            "unsupported or invalid snapshot"
        );
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for s in &self.sessions {
            let n =
                s.id.strip_prefix('s')
                    .context("invalid session")?
                    .parse::<u64>()?;
            ensure!(
                s.id == format!("s{n}")
                    && (1..self.next_session).contains(&n)
                    && names.insert(&s.name)
                    && ids.insert(n),
                "invalid session identity"
            );
            s.validate()?;
        }
        Ok(())
    }
}

pub fn load(path: &Path, config: &Config, socket: &str) -> Result<(Sessions, u64)> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Sessions::new(), 1)),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "unsafe layout snapshot"
    );
    let mut bytes = vec![];
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "layout too large");
    let snapshot: Snapshot = serde_json::from_slice(&bytes).context("invalid layout snapshot")?;
    snapshot.validate()?;
    let mut sessions = Sessions::new();
    for saved in snapshot.sessions {
        let mut s = Session::blank(saved.id, saved.name, config.clone())?;
        s.model = saved.model;
        s.hidden = saved.hidden;
        if config.restart_shells {
            for (id, cwd) in saved.shells {
                if let Err(error) = s.launch(id, &[], socket, Some(&cwd)) {
                    eprintln!("could not restart shell t{}: {error}", id.0);
                }
            }
        }
        s.reflow(true)?;
        sessions.insert(s.id.clone(), s);
    }
    Ok((sessions, snapshot.next_session))
}

pub fn save(path: &Path, sessions: &Sessions, next_session: u64) -> Result<()> {
    let snapshot = Snapshot {
        version: 1,
        next_session,
        sessions: sessions.values().map(Saved::capture).collect(),
    };
    snapshot.validate()?;
    let bytes = serde_json::to_vec(&snapshot)?;
    ensure!(bytes.len() as u64 <= LIMIT, "layout too large");
    replace(path, |file| {
        file.write_all(&bytes)?;
        Ok(())
    })
}

fn replace(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let tmp = path.with_extension(format!("layout.{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        File::open(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?
        .sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_records_only_managed_environment_and_keeps_argv_private() -> Result<()> {
        let mut session = Session::blank("s1".into(), "demo".into(), Config::default())?;
        let args = ["sh", "-c", "exec sleep 30", "private-argument"].map(String::from);
        let workspace = session.create_workspace("main")?;
        session.model.shown.push(workspace);
        session.model.focused = Some(workspace);
        let id = session.spawn(workspace, &args, "private-socket", Some("/"), true)?;
        let launch = &session.jobs[&id].launch;
        assert_eq!(launch.argv, args);
        assert_eq!(launch.cwd, "/");
        assert_eq!(
            launch
                .env
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            ["WEAVE_SOCKET", "WEAVE_SESSION", "WEAVE_WINDOW"]
        );
        assert!(matches!(launch.restart, Restart::Empty));
        let json = serde_json::to_string(&Saved::capture(&session))?;
        assert!(!json.contains("private-") && !json.contains("WEAVE_"));
        Ok(())
    }

    #[test]
    fn interrupted_replace_preserves_valid_snapshot() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("weave-replace-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("daemon.layout");
        save(&path, &Sessions::new(), 42)?;
        let failed = replace(&path, |file| {
            file.write_all(b"{")?;
            bail!("interrupted")
        });
        assert!(failed.is_err());
        assert_eq!(load(&path, &Config::default(), "")?.1, 42);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
