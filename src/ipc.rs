use crate::wire::MAX_PACKET;
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::PathBuf,
};

pub fn socket_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("WEAVE_SOCKET") {
        return Ok(path.into());
    }
    let uid = unsafe { libc::geteuid() };
    let directory = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/weave-{uid}")))
        .join("weave");
    if !directory.exists() {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&directory)?;
    }
    let metadata = std::fs::symlink_metadata(&directory)?;
    ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.permissions().mode() & 0o077 == 0,
        "runtime directory must be owned by you with mode 0700"
    );
    Ok(directory.join("daemon.sock"))
}
use std::os::unix::fs::DirBuilderExt;

pub fn check_peer(stream: &UnixStream) -> Result<()> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut _ as *mut _,
            &mut len,
        )
    };
    ensure!(
        result == 0 && credentials.uid == unsafe { libc::geteuid() },
        "socket peer identity mismatch"
    );
    Ok(())
}
pub fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(value)?;
    ensure!(body.len() <= MAX_PACKET, "packet exceeds limit");
    let mut bytes = Vec::with_capacity(body.len() + 4);
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
    bytes.extend(body);
    Ok(bytes)
}
pub fn send(stream: &mut UnixStream, value: &impl Serialize) -> Result<()> {
    stream.write_all(&encode(value)?).context("write socket")
}
pub fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut length = [0; 4];
    stream
        .read_exact(&mut length)
        .context("read socket header")?;
    let len = u32::from_be_bytes(length) as usize;
    ensure!(len > 0 && len <= MAX_PACKET, "invalid packet length");
    let mut body = vec![0; len];
    stream.read_exact(&mut body).context("read socket body")?;
    Ok(serde_json::from_slice(&body)?)
}
pub fn connect() -> Result<UnixStream> {
    let mut stream =
        UnixStream::connect(socket_path()?).context("connect daemon; run weave new NAME")?;
    check_peer(&stream)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(5)))?;
    send(
        &mut stream,
        &crate::wire::Request::Hello {
            version: crate::wire::VERSION,
        },
    )?;
    match receive::<crate::wire::Response>(&mut stream)? {
        crate::wire::Response::Hello { version } if version == crate::wire::VERSION => Ok(stream),
        other => anyhow::bail!("protocol negotiation failed: {other:?}"),
    }
}
