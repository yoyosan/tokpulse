use crate::config::{save_config, TokPulseConfig};
use crate::{db, pricing};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

const SETTINGS_HTML: &str = include_str!("../assets/settings.html");

/// Starts a strictly loopback-only (`127.0.0.1:0`) settings server with a per-session token.
pub fn spawn_settings_server<F>(cfg: Arc<RwLock<TokPulseConfig>>, on_update: F) -> Option<String>
where
    F: Fn(TokPulseConfig) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let token = format!("{:x}{:x}", std::process::id(), nanos);
    let expected_token = token.clone();
    let on_update = Arc::new(on_update);

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let cfg = Arc::clone(&cfg);
            let on_update = Arc::clone(&on_update);
            let tok = expected_token.clone();
            std::thread::spawn(move || {
                handle_conn(stream, cfg, on_update, &tok);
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
) where
    F: Fn(TokPulseConfig) + Send + Sync + 'static,
{
    let mut buf = [0u8; 8192];
    let Ok(n) = stream.read(&mut buf) else { return };
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let has_valid_token = query
        .split('&')
        .any(|kv| kv.strip_prefix("token=") == Some(expected_token));

    if !has_valid_token {
        write_response(&mut stream, "403 Forbidden", "text/plain", "Forbidden");
        return;
    }

    match (method, path) {
        ("GET", "/") => {
            let html = SETTINGS_HTML.replace("__TOKEN__", expected_token);
            write_response(&mut stream, "200 OK", "text/html; charset=utf-8", &html);
        }
        ("GET", "/api/config") => {
            let body = {
                let r = cfg.read().unwrap();
                serde_json::to_string(&*r).unwrap_or_else(|_| "{}".to_string())
            };
            write_response(&mut stream, "200 OK", "application/json", &body);
        }
        ("POST", "/api/config") => {
            let body = req.split("\r\n\r\n").nth(1).unwrap_or("").trim();
            match serde_json::from_str::<TokPulseConfig>(body) {
                Ok(mut next) => {
                    next.poll_secs = next.poll_secs.clamp(1, 30);
                    save_config(&next);
                    {
                        let mut w = cfg.write().unwrap();
                        *w = next.clone();
                    }
                    on_update(next.clone());
                    let resp = serde_json::to_string(&next).unwrap_or_else(|_| "{}".to_string());
                    write_response(&mut stream, "200 OK", "application/json", &resp);
                }
                Err(e) => {
                    write_response(
                        &mut stream,
                        "400 Bad Request",
                        "application/json",
                        &format!("{{\"error\":\"{e}\"}}"),
                    );
                }
            }
        }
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
            Err(e) => write_response(
                &mut stream,
                "500 Internal Server Error",
                "application/json",
                &format!("{{\"error\":\"{e}\"}}"),
            ),
        },
        ("POST", "/api/warehouse/export") => {
            let out = dirs::home_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join(".tokpulse")
                .join("tokpulse-history.csv");
            match db::export_csv(&out) {
                Ok(count) => {
                    let _ = open::that(&out);
                    write_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &format!("{{\"rows\":{count},\"path\":\"{}\"}}", out.display()),
                    );
                }
                Err(e) => write_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "application/json",
                    &format!("{{\"error\":\"{e}\"}}"),
                ),
            }
        }
        ("POST", "/api/pricing/open") => {
            let p = pricing::ensure_starter_pricing_file();
            let _ = open::that(&p);
            pricing::reload_pricing_overrides();
            write_response(
                &mut stream,
                "200 OK",
                "application/json",
                &format!("{{\"path\":\"{}\"}}", p.display()),
            );
        }
        ("POST", "/api/pricing/reload") => {
            pricing::reload_pricing_overrides();
            write_response(&mut stream, "200 OK", "application/json", "{\"ok\":true}");
        }
        _ => {
            write_response(&mut stream, "404 Not Found", "text/plain", "Not Found");
        }
    }
}

fn write_response(stream: &mut std::net::TcpStream, status: &str, content_type: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}
