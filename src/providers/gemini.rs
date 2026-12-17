use super::{file_modified_since, iso_ts, read_lossy_lines, ProviderAdapter};
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashMap;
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
                super::cached_parse_file(&tp, |fp| parse_conversation(cid, fp, &db_p))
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
                let Ok(ln) = usize::try_from(ln64) else {
                    break;
                };
                let Some(end) = i.checked_add(ln) else {
                    break;
                };
                if end > blob.len() {
                    break;
                }
                let sub = &blob[i..end];
                if (5..=16).contains(&ln) && sub.first() == Some(&0x08) {
                    let mut sp = 1usize;
                    if let Some(sec) = read_varint(sub, &mut sp) {
                        if (1_700_000_000..=1_950_000_000).contains(&sec) {
                            let mut nanos = 0u64;
                            if sp < sub.len() && sub[sp] == 0x10 {
                                sp += 1;
                                nanos = read_varint(sub, &mut sp).unwrap_or(0);
                            }
                            out.insert(fn_num, sec as f64 + nanos as f64 / 1e9);
                        }
                    }
                }
                i = end;
            }
            1 => {
                let Some(next) = i.checked_add(8) else { break };
                i = next;
            }
            5 => {
                let Some(next) = i.checked_add(4) else { break };
                i = next;
            }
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
    let entries: Vec<Value> = read_lossy_lines(tpath)
        .into_iter()
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .collect();

    let mut out = Vec::new();
    let mut prev_tools: Vec<String> = Vec::new();
    let sid = cid.to_string();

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
            .map(|s| s.chars().count() as u64)
            .unwrap_or(0);
        let text_chars = d
            .get("response")
            .or_else(|| d.get("content"))
            .and_then(|v| v.as_str())
            .map(|s| s.chars().count() as u64)
            .unwrap_or(0);
        let req_id = if idx >= 0 {
            format!("step:{idx}")
        } else {
            format!("ts:{}", (start * 1000.0).round() as i64)
        };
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
            request_id: req_id,
            project: "antigravity".to_string(),
            is_subagent: false,
            tool_exec_sec: 0.0,
            harness_sec: 0.0,
            prev_tools: pt,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_protobuf_length_does_not_overflow_or_loop() {
        // Field 1, wire type 2 (0x0a), varint length = u64::MAX
        let bad = [
            0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        let ts = parse_pb_timestamps(&bad);
        assert!(ts.is_empty());
    }
}
