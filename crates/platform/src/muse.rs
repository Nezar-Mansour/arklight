//! Strictly loopback poller for local Pyroclast / Muse Glimmer (`http://127.0.0.1:11437`).
//! Respects `game-mode.on` (never wakes or stresses GPU while gaming) and uses raw `TcpStream`
//! with short loopback timeouts so it adds zero overhead and never hits external networks.
use crate::Post;
use smooth_core::muse::{self, MuseStatus};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

/// How often to look for a server that is not there: soon at first, then less and less.
const SOON: Duration = Duration::from_secs(6);
const LATE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub enum Cmd {
    Enable(bool),
    SetUrl(String),
    Refresh,
    Stop,
}

fn game_mode_flag() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(r"llama-cpp\router\game-mode.on")
}

fn parse_loopback(url: &str) -> Option<(String, u16)> {
    if !muse::is_loopback_url(url) {
        return None;
    }
    let rest = url.strip_prefix("http://")?;
    let host_port = rest.split('/').next()?;
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (host_port, 80),
    };
    Some((host.to_string(), port))
}

/// Minimal HTTP/1.1 GET over loopback with strict 450ms timeouts.
fn loopback_get(host: &str, port: u16, path: &str) -> Option<(u16, String)> {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().ok()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(450)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nAccept: application/json, text/plain\r\n\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut total = 0usize;
    while total < 256 * 1024 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                total += n;
            }
            Err(_) => break,
        }
    }
    parse_http_response(&buf)
}

fn parse_http_response(raw: &[u8]) -> Option<(u16, String)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let status = head.lines().next()?.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    let body_bytes = &raw[split + 4..];
    let is_chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked { decode_chunked(body_bytes) } else { String::from_utf8_lossy(body_bytes).into_owned() };
    Some((status, body))
}

fn decode_chunked(mut data: &[u8]) -> String {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = std::str::from_utf8(&data[..pos]).unwrap_or("").split(';').next().unwrap_or("").trim();
        let Ok(n) = usize::from_str_radix(size_str, 16) else { break };
        if n == 0 {
            break;
        }
        let start = pos + 2;
        if data.len() < start + n {
            out.extend_from_slice(&data[start..]);
            break;
        }
        out.extend_from_slice(&data[start..start + n]);
        data = &data[(start + n + 2).min(data.len())..];
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn poll_once(url: &str) -> MuseStatus {
    let game_mode = game_mode_flag().exists();
    let mut st = MuseStatus { game_mode, last_updated: crate::util::now(), ..Default::default() };
    let Some((host, port)) = parse_loopback(url) else {
        return st;
    };
    if game_mode {
        // Still check if the lightweight gateway answers /status without waking any GPU backend,
        // or simply report game mode cleanly.
        if let Some((200, body)) = loopback_get(&host, port, "/status") {
            let _ = muse::merge_status(&mut st, &body);
            st.game_mode = true;
            st.generating = false;
        }
        return st;
    }
    if let Some((code, body)) = loopback_get(&host, port, "/status") {
        if code == 200 {
            let _ = muse::merge_status(&mut st, &body);
        } else if code == 503 && body.contains("game_mode") {
            st.online = true;
            st.game_mode = true;
            return st;
        }
    } else if let Some((200, _)) = loopback_get(&host, port, "/health") {
        st.online = true;
    } else {
        return st;
    }
    if let Some((200, body)) = loopback_get(&host, port, "/gateway/status") {
        let _ = muse::merge_gateway_status(&mut st, &body);
    }
    if let Some((200, body)) = loopback_get(&host, port, "/metrics") {
        let _ = muse::merge_metrics_text(&mut st, &body);
    }
    st
}

/// Start the loopback Muse/Pyroclast poller thread.
pub fn start(initial_enabled: bool, initial_url: String, post: Post<MuseStatus>) -> Sender<Cmd> {
    let (tx, rx) = channel();
    crate::util::thread("muse", move || {
        let mut enabled = initial_enabled;
        let mut url = initial_url;
        let mut last: Option<MuseStatus> = None;
        let mut quiet = SOON;
        loop {
            let wait = if !enabled {
                if last.as_ref().is_some_and(|s| s.online || s.generating) {
                    let off = MuseStatus::default();
                    last = Some(off.clone());
                    post(off);
                }
                Duration::from_secs(60)
            } else {
                let mut cur = poll_once(&url);
                // Ignore timestamp-only changes when comparing for UI repainting.
                let changed = last.as_ref().is_none_or(|prev| {
                    let mut a = prev.clone();
                    let mut b = cur.clone();
                    a.last_updated = 0;
                    b.last_updated = 0;
                    a != b
                });
                if changed {
                    cur.last_updated = crate::util::now();
                    last = Some(cur.clone());
                    post(cur.clone());
                }
                if !cur.online && !cur.game_mode {
                    let now = quiet;
                    quiet = (quiet * 2).min(LATE);
                    now
                } else {
                    quiet = SOON;
                    match (cur.game_mode, cur.generating) {
                        (true, _) => SOON,
                        (_, true) => Duration::from_millis(500),
                        _ => Duration::from_millis(2500),
                    }
                }
            };
            match rx.recv_timeout(wait) {
                Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Cmd::Enable(on)) => enabled = on,
                Ok(Cmd::SetUrl(u)) => url = u,
                Ok(Cmd::Refresh) => {}
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Drain coalesced commands.
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Stop => return,
                    Cmd::Enable(on) => enabled = on,
                    Cmd::SetUrl(u) => url = u,
                    Cmd::Refresh => {}
                }
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_chunked_http_responses() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"busy\":false}";
        assert_eq!(parse_http_response(plain), Some((200, "{\"busy\":false}".into())));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(parse_http_response(chunked), Some((200, "hello world".into())));
    }

    #[test]
    fn parses_loopback_urls_only() {
        assert_eq!(parse_loopback("http://127.0.0.1:11437"), Some(("127.0.0.1".into(), 11437)));
        assert_eq!(parse_loopback("http://localhost:11437/"), Some(("localhost".into(), 11437)));
        assert_eq!(parse_loopback("https://127.0.0.1:11437"), None);
        assert_eq!(parse_loopback("http://10.0.0.1:11437"), None);
    }
}
