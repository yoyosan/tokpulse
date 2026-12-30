use crate::config::{save_config, TokPulseConfig};
use crate::{db, pricing};
use serde_json::json;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SETTINGS_HTML: &str = include_str!("../assets/settings.html");
const MAX_CONCURRENT_CONNS: usize = 8;
const MAX_REQUEST_BYTES: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

struct ConnGuard(Arc<AtomicUsize>);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok();
    #[cfg(not(unix))]
    let filled = false;

    if !filled {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut h1 = RandomState::new().build_hasher();
        h1.write_u32(std::process::id());
        h1.write_u128(nanos);
        let a = h1.finish().to_le_bytes();
        let mut h2 = RandomState::new().build_hasher();
        h2.write_u128(nanos ^ 0x9e37_79b9_7f4a_7c15);
        let b = h2.finish().to_le_bytes();
        bytes[..8].copy_from_slice(&a);
        bytes[8..].copy_from_slice(&b);
    }
    let mut hex = String::with_capacity(32);
    for b in bytes {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

struct ParsedHttp {
    method: String,
    target: String,
    host: Option<String>,
    origin: Option<String>,
    body: String,
}

fn read_http_request<R: Read>(reader: &mut R) -> Result<ParsedHttp, &'static str> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        if buf.len() >= MAX_REQUEST_BYTES {
            return Err("request too large");
        }
        let n = reader.read(&mut chunk).map_err(|_| "read error")?;
        if n == 0 {
            return Err("empty request");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head_str.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    let mut host: Option<String> = None;
    let mut origin: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match kl.as_str() {
                "content-length" => {
                    content_length = val.parse::<usize>().map_err(|_| "invalid content-length")?;
                }
                "host" => host = Some(val.to_string()),
                "origin" => origin = Some(val.to_string()),
                _ => {}
            }
        }
    }

    if header_end.saturating_add(content_length) > MAX_REQUEST_BYTES {
        return Err("body too large");
    }

    while buf.len() < header_end + content_length {
        let remaining = (header_end + content_length) - buf.len();
        let to_read = remaining.min(chunk.len());
        let n = reader
            .read(&mut chunk[..to_read])
            .map_err(|_| "body read error")?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let body_slice = &buf[header_end..(header_end + content_length).min(buf.len())];
    let body = String::from_utf8_lossy(body_slice).into_owned();
    Ok(ParsedHttp {
        method,
        target,
        host,
        origin,
        body,
    })
}

fn is_valid_loopback_host(host: &str, port: u16) -> bool {
    host.eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
        || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
}

fn is_valid_loopback_origin(origin: &str, port: u16) -> bool {
    origin.eq_ignore_ascii_case(&format!("http://127.0.0.1:{port}"))
        || origin.eq_ignore_ascii_case(&format!("http://localhost:{port}"))
}

/// Starts a strictly loopback-only (`127.0.0.1:0`) settings server with a per-session CSPRNG token.
pub fn spawn_settings_server<F>(cfg: Arc<RwLock<TokPulseConfig>>, on_update: F) -> Option<String>
where
    F: Fn(TokPulseConfig) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let token = generate_session_token();
    let expected_token = token.clone();
    let on_update = Arc::new(on_update);
    let active_conns = Arc::new(AtomicUsize::new(0));

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if active_conns.load(Ordering::Relaxed) >= MAX_CONCURRENT_CONNS {
                let mut s = stream;
                let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
                write_response(
                    &mut s,
                    "503 Service Unavailable",
                    "text/plain",
                    "Too many concurrent connections",
                );
                continue;
            }
            active_conns.fetch_add(1, Ordering::Relaxed);
            let guard = ConnGuard(Arc::clone(&active_conns));
            let cfg = Arc::clone(&cfg);
            let on_update = Arc::clone(&on_update);
            let tok = expected_token.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                handle_conn(stream, cfg, on_update, &tok, port);
            });
        }
    });

    Some(format!("http://127.0.0.1:{port}/?token={token}"))
}

fn handle_conn<F>(
    mut stream: std::net::TcpStream,
    cfg: Arc<RwLock<TokPulseConfig>>,
    on_update: Arc<F>,
    expected_token: &str,
    port: u16,
) where
    F: Fn(TokPulseConfig) + Send + Sync + 'static,
{
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let req = match read_http_request(&mut stream) {
        Ok(r) => r,
        Err(msg) => {
            write_json_err(&mut stream, "400 Bad Request", msg);
            return;
        }
    };

    if let Some(ref h) = req.host {
        if !is_valid_loopback_host(h, port) {
            write_response(&mut stream, "403 Forbidden", "text/plain", "Invalid Host");
            return;
        }
    }
    if let Some(ref o) = req.origin {
        if !is_valid_loopback_origin(o, port) {
            write_response(&mut stream, "403 Forbidden", "text/plain", "Invalid Origin");
            return;
        }
    }

    let (path, query) = req.target.split_once('?').unwrap_or((&req.target, ""));
    let has_valid_token = query
        .split('&')
        .any(|kv| kv.strip_prefix("token=") == Some(expected_token));

    if !has_valid_token {
        write_response(&mut stream, "403 Forbidden", "text/plain", "Forbidden");
        return;
    }

    match (req.method.as_str(), path) {
        ("GET", "/") => {
            let html = SETTINGS_HTML
                .replace("__TOKEN__", expected_token)
                .replace("__VERSION__", env!("CARGO_PKG_VERSION"));
            write_response(&mut stream, "200 OK", "text/html; charset=utf-8", &html);
        }
        ("GET", "/api/config") => {
            let body = {
                let r = cfg.read().unwrap();
                serde_json::to_string(&*r).unwrap_or_else(|_| "{}".to_string())
            };
            write_response(&mut stream, "200 OK", "application/json", &body);
        }
        ("POST", "/api/config") => match serde_json::from_str::<TokPulseConfig>(req.body.trim()) {
            Ok(mut next) => {
                next.poll_secs = next.poll_secs.clamp(1, 30);
                let mut w = cfg.write().unwrap();
                if let Err(e) = save_config(&next) {
                    write_json_err(&mut stream, "500 Internal Server Error", &e);
                    return;
                }
                *w = next.clone();
                drop(w);
                on_update(next.clone());
                let resp = serde_json::to_string(&next).unwrap_or_else(|_| "{}".to_string());
                write_response(&mut stream, "200 OK", "application/json", &resp);
            }
            Err(e) => write_json_err(&mut stream, "400 Bad Request", &e.to_string()),
        },
        ("GET", "/api/warehouse") => {
            let stats = db::warehouse_stats();
            let body = serde_json::to_string(&stats).unwrap_or_else(|_| "{}".to_string());
            write_response(&mut stream, "200 OK", "application/json", &body);
        }
        ("POST", "/api/warehouse/vacuum") => match db::vacuum_db() {
            Ok(()) => {
                let stats = db::warehouse_stats();
                let body = serde_json::to_string(&stats).unwrap_or_else(|_| "{}".to_string());
                write_response(&mut stream, "200 OK", "application/json", &body);
            }
            Err(e) => write_json_err(&mut stream, "500 Internal Server Error", &e),
        },
        ("POST", "/api/warehouse/export") => {
            let out = db::state_dir().join("tokpulse-history.csv");
            match db::export_csv(&out) {
                Ok(count) => {
                    let body = json!({
                        "rows": count,
                        "path": out.display().to_string(),
                    })
                    .to_string();
                    write_response(&mut stream, "200 OK", "application/json", &body);
                }
                Err(e) => write_json_err(&mut stream, "500 Internal Server Error", &e.to_string()),
            }
        }
        ("POST", "/api/reports/refresh") => {
            let dir = db::state_dir().join("reports");
            match crate::report::regenerate_all_reports(&dir, true) {
                Ok(written) => {
                    let body = json!({
                        "ok": true,
                        "files": written.len(),
                    })
                    .to_string();
                    write_response(&mut stream, "200 OK", "application/json", &body);
                }
                Err(e) => write_json_err(&mut stream, "500 Internal Server Error", &e.to_string()),
            }
        }
        ("POST", "/api/pricing/open") => {
            let p = pricing::ensure_starter_pricing_file();
            let _ = open::that(&p);
            let _ = pricing::reload_pricing_overrides();
            let body = json!({ "path": p.display().to_string() }).to_string();
            write_response(&mut stream, "200 OK", "application/json", &body);
        }
        ("POST", "/api/pricing/reload") => match pricing::reload_pricing_overrides() {
            Ok(rules) => {
                let body = json!({ "ok": true, "rules": rules }).to_string();
                write_response(&mut stream, "200 OK", "application/json", &body);
            }
            Err(e) => write_json_err(&mut stream, "400 Bad Request", &e),
        },
        _ => {
            write_response(&mut stream, "404 Not Found", "text/plain", "Not Found");
        }
    }
}

fn write_json_err(stream: &mut std::net::TcpStream, status: &str, msg: &str) {
    let body = json!({ "error": msg }).to_string();
    write_response(stream, status, "application/json", &body);
}

fn write_response(stream: &mut std::net::TcpStream, status: &str, content_type: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: frame-ancestors 'none'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_fragmented_http_post_body() {
        struct SplitReader {
            parts: Vec<Vec<u8>>,
            idx: usize,
        }
        impl Read for SplitReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.idx >= self.parts.len() {
                    return Ok(0);
                }
                let p = &self.parts[self.idx];
                let n = p.len().min(buf.len());
                buf[..n].copy_from_slice(&p[..n]);
                self.idx += 1;
                Ok(n)
            }
        }
        let body = r#"{"poll_secs":5}"#;
        let head = format!(
            "POST /api/config?token=abc HTTP/1.1\r\nHost: 127.0.0.1:9999\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut reader = SplitReader {
            parts: vec![head.into_bytes(), body.as_bytes().to_vec()],
            idx: 0,
        };
        let parsed = read_http_request(&mut reader).unwrap();
        assert_eq!(parsed.method, "POST");
        assert_eq!(parsed.body, body);
        assert!(is_valid_loopback_host(
            parsed.host.as_deref().unwrap(),
            9999
        ));
    }

    #[test]
    fn json_escapes_windows_paths_and_quotes() {
        let s = json!({ "path": r"C:\Users\alice\.tokpulse\tokpulse-history.csv" }).to_string();
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(
            v["path"].as_str().unwrap(),
            r"C:\Users\alice\.tokpulse\tokpulse-history.csv"
        );
        let _ = Cursor::new(s);
    }
}
