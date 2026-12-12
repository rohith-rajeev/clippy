//! Line-delimited JSON over a Unix socket: one request, one response.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::config;
use crate::store::Entry;

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    /// History revision (in `info`); changes whenever history changes.
    Rev,
    /// Entries newest-first; text is truncated to `preview_bytes`.
    List { preview_bytes: Option<usize> },
    /// Full entry.
    Get { id: u64 },
    /// Put an entry on the clipboard. With `paste`, the daemon simulates the
    /// paste keystroke once this connection closes (i.e. the picker exited).
    Copy { id: u64, paste: bool },
    Pin { id: u64, pinned: bool },
    Delete { id: u64 },
    /// Join these clips' text (in this order) with the configured separator,
    /// put the result on the clipboard and optionally paste it.
    BulkPaste { ids: Vec<u64>, paste: bool },
    Clear { all: bool },
    Quit,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<Entry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<String>,
}

impl Response {
    pub fn ok() -> Self {
        Self { ok: true, ..Default::default() }
    }
    pub fn err(e: impl Into<String>) -> Self {
        Self { ok: false, error: Some(e.into()), ..Default::default() }
    }
}

/// Send a request and return the response together with the still-open stream.
pub fn request_keep(req: &Request) -> std::io::Result<(Response, UnixStream)> {
    let mut stream = UnixStream::connect(config::socket_path())?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut buf = String::new();
    reader.read_line(&mut buf)?;
    let resp: Response = serde_json::from_str(&buf).map_err(std::io::Error::other)?;
    Ok((resp, stream))
}

pub fn request(req: &Request) -> std::io::Result<Response> {
    request_keep(req).map(|(r, _)| r)
}

pub fn daemon_running() -> bool {
    matches!(request(&Request::Ping), Ok(r) if r.ok)
}
