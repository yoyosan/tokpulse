use super::ProviderAdapter;
use crate::model::{ProviderId, RequestRecord};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct OpenCodeAdapter;

impl ProviderAdapter for OpenCodeAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::OpenCode
    }

    fn default_root(&self) -> Option<PathBuf> {
        let home = dirs::home_dir()?;
        let xdg = home
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db");
        if xdg.is_file() {
            return Some(xdg);
        }
        let data = dirs::data_local_dir()?.join("opencode").join("opencode.db");
        if data.is_file() {
            return Some(data);
        }
        Some(xdg)
    }

    fn collect_since(&self, min_mtime: Option<SystemTime>) -> Vec<RequestRecord> {
        let Some(db_path) = self.default_root() else {
            return vec![];
        };
        if !db_path.is_file() {
            return vec![];
        }
        let min_ms: i64 = min_mtime
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let Ok(conn) = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return vec![];
        };
        let _ = conn.busy_timeout(std::time::Duration::from_millis(200));

        let mut recs = Vec::new();
        let Ok(mut stmt) = conn.prepare(
            "SELECT session_id, data FROM message
             WHERE time_created >= ?1 AND data LIKE '%\"assistant\"%'
             ORDER BY time_created ASC",
        ) else {
            return vec![];
        };

        let Ok(rows) = stmt.query_map(params![min_ms], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) else {
            return vec![];
        };

        for (sid, raw) in rows.flatten() {
            let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if v.get("role").and_then(|x| x.as_str()) != Some("assistant") {
                continue;
            }
            let Some(t_obj) = v.get("time") else { continue };
            let Some(c_ms) = t_obj.get("created").and_then(|x| x.as_f64()) else {
                continue;
            };
            let Some(e_ms) = t_obj.get("completed").and_then(|x| x.as_f64()) else {
                continue;
            };
            let start = c_ms / 1000.0;
            let end = e_ms / 1000.0;
            if end <= start {
                continue;
            }

            let Some(tok) = v.get("tokens") else { continue };
            let out = tok.get("output").and_then(|x| x.as_u64()).unwrap_or(0);
            let inp = tok.get("input").and_then(|x| x.as_u64()).unwrap_or(0);
            let reas = tok.get("reasoning").and_then(|x| x.as_u64()).unwrap_or(0);
            let cache = tok.get("cache");
            let cr = cache
                .and_then(|c| c.get("read"))
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            let cw = cache
                .and_then(|c| c.get("write"))
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            if out == 0 && reas == 0 {
                continue;
            }

            let model = v
                .get("modelID")
                .and_then(|x| x.as_str())
                .unwrap_or("unknown")
                .to_string();
            let project = v
                .get("path")
                .and_then(|p| p.get("cwd").or_else(|| p.get("root")))
                .and_then(|x| x.as_str())
                .and_then(|s| Path::new(s).file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("opencode")
                .to_string();

            let req_id = v
                .get("id")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_else(|| format!("oc:{}", c_ms as i64));

            recs.push(RequestRecord {
                provider: ProviderId::OpenCode,
                start,
                end,
                first_block: None,
                output_tokens: out.saturating_add(reas),
                input_tokens: inp,
                cache_read_tokens: cr,
                cache_write_tokens: cw,
                thinking_tokens: reas,
                text_chars: 0,
                model,
                session_id: sid,
                request_id: req_id,
                project,
                is_subagent: false,
                tool_exec_sec: 0.0,
                harness_sec: 0.0,
                prev_tools: Vec::new(),
            });
        }
        recs
    }
}
