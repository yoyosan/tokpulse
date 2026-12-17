use super::{file_modified_since, iso_ts, ProviderAdapter};
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

pub struct CodexAdapter;

impl ProviderAdapter for CodexAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn default_root(&self) -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".codex").join("sessions"))
    }

    fn collect_since(&self, min_mtime: Option<SystemTime>) -> Vec<RequestRecord> {
        let Some(root) = self.default_root() else {
            return vec![];
        };
        if !root.is_dir() {
            return vec![];
        }
        let files: Vec<PathBuf> = WalkDir::new(&root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_type().is_file()
                    && e.file_name()
                        .to_str()
                        .map(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
                        .unwrap_or(false)
                    && file_modified_since(e.path(), min_mtime)
            })
            .map(|e| e.into_path())
            .collect();

        files.par_iter().flat_map(|p| parse_rollout(p)).collect()
    }
}

fn project_of(cwd: &str) -> String {
    if cwd.is_empty() {
        return "?".to_string();
    }
    Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cwd)
        .to_string()
}

fn parse_rollout(path: &Path) -> Vec<RequestRecord> {
    let Ok(f) = File::open(path) else {
        return vec![];
    };
    let reader = BufReader::new(f);
    let mut out = Vec::new();
    let mut last_input_ts: Option<f64> = None;
    let mut first_output_ts: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut text_acc = 0u64;
    let mut tools_acc: Vec<String> = Vec::new();
    let mut prev_tools: Vec<String> = Vec::new();
    let mut model = "?".to_string();
    let mut cwd = String::new();

    for line in reader.lines().map_while(Result::ok) {
        if !line.contains("\"timestamp\"") {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(ts) = d.get("timestamp").and_then(|v| v.as_str()).and_then(iso_ts) else {
            continue;
        };
        let dtype = d.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let payload = d.get("payload").unwrap_or(&Value::Null);

        match dtype {
            "turn_context" => {
                if let Some(m) = payload.get("model").and_then(|v| v.as_str()) {
                    model = m.to_string();
                }
                if let Some(c) = payload.get("cwd").and_then(|v| v.as_str()) {
                    cwd = c.to_string();
                }
                if first_output_ts.is_none() {
                    last_input_ts = Some(ts);
                }
            }
            "response_item" => {
                let ptype = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let role = payload.get("role").and_then(|v| v.as_str()).unwrap_or("");
                let is_input = matches!(
                    ptype,
                    "custom_tool_call_output"
                        | "function_call_output"
                        | "configuration_update"
                        | "additional_tools"
                ) || (ptype == "message"
                    && matches!(role, "user" | "developer" | "system"));
                let is_output = matches!(ptype, "reasoning" | "custom_tool_call" | "function_call")
                    || (ptype == "message" && role == "assistant");
                if is_input && first_output_ts.is_none() {
                    last_input_ts = Some(ts);
                } else if is_output {
                    if first_output_ts.is_none() {
                        first_output_ts = Some(ts);
                    }
                    if matches!(ptype, "custom_tool_call" | "function_call") {
                        if let Some(n) = payload.get("name").and_then(|v| v.as_str()) {
                            tools_acc.push(n.to_string());
                        }
                    }
                    if ptype == "message" && role == "assistant" {
                        if let Some(arr) = payload.get("content").and_then(|v| v.as_array()) {
                            for c in arr {
                                text_acc += c
                                    .get("text")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.len() as u64)
                                    .unwrap_or(0);
                            }
                        }
                    }
                }
            }
            "token_usage_record" => {
                let start = last_input_ts.or(prev_end);
                let t0 = first_output_ts;
                last_input_ts = None;
                first_output_ts = None;
                let tx = std::mem::take(&mut text_acc);
                let pt = std::mem::replace(&mut prev_tools, std::mem::take(&mut tools_acc));
                let Some(u) = payload.get("usage") else {
                    prev_end = Some(ts);
                    continue;
                };
                let out_tok = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let Some(s) = start.filter(|&s| out_tok > 0 && s <= ts) else {
                    prev_end = Some(prev_end.map(|p| p.max(ts)).unwrap_or(ts));
                    continue;
                };
                let inp = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let cr = u
                    .get("cached_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let cw = u
                    .get("cache_write_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let rz = u
                    .get("reasoning_output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let sid = payload
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(8)
                    .collect();
                out.push(RequestRecord {
                    provider: ProviderId::Codex,
                    start: s,
                    end: ts,
                    first_block: t0,
                    output_tokens: out_tok,
                    input_tokens: inp.saturating_sub(cr),
                    cache_read_tokens: cr,
                    cache_write_tokens: cw,
                    thinking_tokens: rz,
                    text_chars: tx,
                    model: model.clone(),
                    session_id: sid,
                    project: project_of(&cwd),
                    is_subagent: false,
                    tool_exec_sec: 0.0,
                    harness_sec: 0.0,
                    prev_tools: pt,
                });
                prev_end = Some(prev_end.map(|p| p.max(ts)).unwrap_or(ts));
            }
            _ => {}
        }
    }
    out
}
