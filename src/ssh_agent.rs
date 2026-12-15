//! The public keys a running ssh-agent holds.

use std::io::{Read, Write};

use base64::Engine;

const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;

/// Each key as `<type> <base64>`. Empty when no agent answers.
pub fn keys() -> Vec<String> {
    let blobs = list().unwrap_or_default();
    blobs
        .iter()
        .filter_map(|blob| {
            let kind = std::str::from_utf8(string(&mut &blob[..])?).ok()?;
            let encoded = base64::engine::general_purpose::STANDARD.encode(blob);
            Some(format!("{kind} {encoded}"))
        })
        .collect()
}

fn list() -> Option<Vec<Vec<u8>>> {
    let mut agent = connect()?;
    agent.write_all(&[0, 0, 0, 1, REQUEST_IDENTITIES]).ok()?;
    let mut length = [0; 4];
    agent.read_exact(&mut length).ok()?;
    let length = u32::from_be_bytes(length) as usize;
    if length > 1 << 20 {
        return None;
    }
    let mut reply = vec![0; length];
    agent.read_exact(&mut reply).ok()?;
    let (&kind, mut rest) = reply.split_first()?;
    if kind != IDENTITIES_ANSWER {
        return None;
    }
    let count = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?);
    rest = &rest[4..];
    let mut keys = Vec::new();
    for _ in 0..count {
        keys.push(string(&mut rest)?.to_vec());
        string(&mut rest)?;
    }
    Some(keys)
}

/// Takes one length-prefixed string off the front.
fn string<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let value = data.get(4..4 + length)?;
    *data = &data[4 + length..];
    Some(value)
}

#[cfg(unix)]
fn connect() -> Option<std::os::unix::net::UnixStream> {
    let path = std::env::var_os("SSH_AUTH_SOCK").filter(|path| !path.is_empty())?;
    let stream = std::os::unix::net::UnixStream::connect(path).ok()?;
    let wait = Some(std::time::Duration::from_secs(2));
    stream.set_read_timeout(wait).ok()?;
    stream.set_write_timeout(wait).ok()?;
    Some(stream)
}

/// OpenSSH for Windows: the agent service's named pipe. Only ever a pipe:
/// under Git Bash `SSH_AUTH_SOCK` names a file, which the request would
/// overwrite. Whatever serves the pipe may not act as this user.
#[cfg(windows)]
fn connect() -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;

    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    let path = std::env::var("SSH_AUTH_SOCK")
        .ok()
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into());
    if !path.replace('/', r"\").starts_with(r"\\.\pipe\") {
        return None;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
        .ok()
}
