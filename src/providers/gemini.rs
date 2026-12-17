use super::{file_modified_since, iso_ts, ProviderAdapter};
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct GeminiAdapter;

impl ProviderAdapter for GeminiAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::Gemini
    }

    fn default_root(&self) -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".gemini").join("antigravity"))
    }

    fn collect_since(&self, min_mtime: Option<SystemTime>) -> Vec<RequestRecord> {
        let Some(root) = self.default_root() else {
            return vec![];
        };
        let brain = root.join("brain");
        let convs = root.join("conversations");
        if !brain.is_dir() {
            return vec![];
        }
        let Ok(entries) = std::fs::read_dir(&brain) else {
            return vec![];
        };
        let cids: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();

        cids.par_iter()
            .flat_map(|cid| {
                let tp = brain
                    .join(cid)
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");
                if !tp.is_file() || !file_modified_since(&tp, min_mtime) {
                    return vec![];
                }
                let db_p = convs.join(format!("{cid}.db"));
                parse_conversation(cid, &tp, &db_p)
            })
            .collect()
    }
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        *pos += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
    None
}

fn parse_pb_timestamps(blob: &[u8]) -> HashMap<u32, f64> {
    let mut out = HashMap::new();
    let mut i = 0usize;
    while i < blob.len() {
        let Some(tag) = read_varint(blob, &mut i) else {
            break;
        };
        let fn_num = (tag >> 3) as u32;
        let wt = tag & 7;
        match wt {
            0 => {
                if read_varint(blob, &mut i).is_none() {
                    break;
                }
            }
            2 => {
                let Some(ln64) = read_varint(blob, &mut i) else {
                    break;
                };
                let ln = ln64 as usize;
                if i + ln > blob.len() {
                    break;
                }
                if (5..=16).contains(&ln) && blob[i] == 0x08 {
                    let mut sp = i + 1;
                    if let Some(sec) = read_varint(blob, &mut sp) {
                        if (1_700_000_000..=1_950_000_000).contains(&sec) {
                            let mut nanos = 0u64;
                            if sp < i + ln && blob[sp] == 0x10 {
                                sp += 1;
                                nanos = read_varint(blob, &mut sp).unwrap_or(0);
                            }
                            out.insert(fn_num, sec as f64 + nanos as f64 / 1e9);
                        }
                    }
                }
                i += ln;
            }
            1 => i += 8,
            5 => i += 4,
            _ => break,
        }
    }
    out
}

fn load_db_timings(db_path: &Path) -> HashMap<i64, (f64, Option<f64>, f64)> {
    let mut map = HashMap::new();
    if !db_path.is_file() {
        return map;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db_path, flags) else {
        return map;
    };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(200));
    let Ok(mut stmt) = conn.prepare("SELECT idx, metadata FROM steps WHERE step_type = 15") else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        let idx: i64 = row.get(0)?;
        let blob: Vec<u8> = row.get(1)?;
        Ok((idx, blob))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let ts = parse_pb_timestamps(&row.1);
        if let (Some(&s), Some(&e)) = (
            ts.get(&1),
            ts.get(&7).or_else(|| ts.get(&8)).or_else(|| ts.get(&32)),
        ) {
            if e >= s {
                let t0 = ts.get(&6).copied().filter(|&v| v >= s && v <= e);
                map.insert(row.0, (s, t0, e));
            }
        }
    }
    map
}

fn parse_conversation(cid: &str, tpath: &Path, db_path: &Path) -> Vec<RequestRecord> {
    let timings = load_db_timings(db_path);
    let Ok(f) = File::open(tpath) else {
        return vec![];
    };
    let entries: Vec<Value> = BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .collect();

    let mut out = Vec::new();
    let mut prev_tools: Vec<String> = Vec::new();
    let sid: String = cid.chars().take(8).collect();

    for (i, d) in entries.iter().enumerate() {
        if d.get("type").and_then(|v| v.as_str()) != Some("PLANNER_RESPONSE") {
            continue;
        }
        let out_tok = d.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
        if out_tok == 0 {
            continue;
        }
        let idx = d.get("step_index").and_then(|v| v.as_i64()).unwrap_or(-1);
        let (start, t0, end) = if let Some(&(s, t0, e)) = timings.get(&idx) {
            (s, t0, e)
        } else {
            let Some(s) = d
                .get("created_at")
                .and_then(|v| v.as_str())
                .and_then(iso_ts)
            else {
                continue;
            };
            let Some(e) = entries
                .get(i + 1)
                .and_then(|n| n.get("created_at"))
                .and_then(|v| v.as_str())
                .and_then(iso_ts)
                .filter(|&e| e > s && e - s <= 900.0)
            else {
                continue;
            };
            (s, None, e)
        };
        let next_tools: Vec<String> = d
            .get("tool_calls")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|tc| tc.get("name").and_then(|v| v.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let pt = std::mem::replace(&mut prev_tools, next_tools);

        let think_chars = d
            .get("thinking")
            .and_then(|v| v.as_str())
            .map(|s| s.len() as u64)
            .unwrap_or(0);
        let text_chars = d
            .get("response")
            .or_else(|| d.get("content"))
            .and_then(|v| v.as_str())
            .map(|s| s.len() as u64)
            .unwrap_or(0);
        out.push(RequestRecord {
            provider: ProviderId::Gemini,
            start,
            end,
            first_block: t0,
            output_tokens: out_tok,
            input_tokens: d.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
            cache_read_tokens: d
                .get("cache_read_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            cache_write_tokens: 0,
            thinking_tokens: think_chars / 4,
            text_chars,
            model: d
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string(),
            session_id: sid.clone(),
            project: "antigravity".to_string(),
            is_subagent: false,
            tool_exec_sec: 0.0,
            harness_sec: 0.0,
            prev_tools: pt,
        });
    }
    out
}
