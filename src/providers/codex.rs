use super::{
    file_modified_since, filter_recent_records, for_each_lossy_line, iso_ts, ProviderAdapter,
};
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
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

        let use_cache = min_mtime.is_some();
        files
            .par_iter()
            .flat_map(|p| {
                let recs = super::cached_parse_file(p, use_cache, parse_rollout);
                filter_recent_records(recs, min_mtime)
            })
            .collect()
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
    let fallback_sid = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("codex")
        .to_string();
    let mut out = Vec::new();
    let mut last_input_ts: Option<f64> = None;
    let mut first_output_ts: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut text_acc = 0u64;
    let mut tools_acc: Vec<String> = Vec::new();
    let mut prev_tools: Vec<String> = Vec::new();
    let mut model = "?".to_string();
    let mut cwd = String::new();
    let mut saw_modern_usage = false;

    for_each_lossy_line(path, |line| {
        if !line.contains("\"timestamp\"") {
            return;
        }
        let Ok(d) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(ts) = d.get("timestamp").and_then(|v| v.as_str()).and_then(iso_ts) else {
            return;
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
                                    .map(|s| s.chars().count() as u64)
                                    .unwrap_or(0);
                            }
                        }
                    }
                }
            }
            "token_usage_record" => {
                saw_modern_usage = true;
                let start = last_input_ts.or(prev_end);
                let t0 = first_output_ts;
                last_input_ts = None;
                first_output_ts = None;
                let tx = std::mem::take(&mut text_acc);
                let pt = std::mem::replace(&mut prev_tools, std::mem::take(&mut tools_acc));
                let Some(u) = payload.get("usage") else {
                    prev_end = Some(ts);
                    return;
                };
                let out_tok = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let Some(s) = start.filter(|&s| out_tok > 0 && s <= ts) else {
                    prev_end = Some(prev_end.map(|p| p.max(ts)).unwrap_or(ts));
                    return;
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
                let raw_sid = payload
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let sid = if raw_sid.is_empty() {
                    fallback_sid.clone()
                } else {
                    raw_sid.to_string()
                };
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
                    request_id: format!("codex:{:.3}", ts),
                    project: project_of(&cwd),
                    is_subagent: false,
                    tool_exec_sec: 0.0,
                    harness_sec: 0.0,
                    prev_tools: pt,
                });
                prev_end = Some(prev_end.map(|p| p.max(ts)).unwrap_or(ts));
            }
            "event_msg" if !saw_modern_usage => {
                // Legacy Codex rollout schema: `event_msg` with `payload.type == "token_count"`
                if payload.get("type").and_then(|v| v.as_str()) != Some("token_count") {
                    return;
                }
                let Some(u) = payload
                    .pointer("/info/last_token_usage")
                    .or_else(|| payload.get("usage"))
                else {
                    return;
                };
                let start = last_input_ts.or(prev_end);
                let t0 = first_output_ts;
                last_input_ts = None;
                first_output_ts = None;
                let tx = std::mem::take(&mut text_acc);
                let pt = std::mem::replace(&mut prev_tools, std::mem::take(&mut tools_acc));
                let out_tok = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let Some(s) = start.filter(|&s| out_tok > 0 && s <= ts) else {
                    prev_end = Some(prev_end.map(|p| p.max(ts)).unwrap_or(ts));
                    return;
                };
                let inp = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let cr = u
                    .get("cached_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let rz = u
                    .get("reasoning_output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                out.push(RequestRecord {
                    provider: ProviderId::Codex,
                    start: s,
                    end: ts,
                    first_block: t0,
                    output_tokens: out_tok,
                    input_tokens: inp.saturating_sub(cr),
                    cache_read_tokens: cr,
                    cache_write_tokens: 0,
                    thinking_tokens: rz,
                    text_chars: tx,
                    model: model.clone(),
                    session_id: fallback_sid.clone(),
                    request_id: format!("codex:{:.3}", ts),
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
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_parses_legacy_event_msg_token_count_and_uses_fallback_sid() {
        let tmp = std::env::temp_dir().join(format!("rollout-legacy-{}.jsonl", std::process::id()));
        let lines = [
            r#"{"timestamp":"2026-12-17T10:00:00.000Z","type":"turn_context","payload":{"model":"gpt-6.2-sol","cwd":"/tmp/demo"}}"#,
            r#"{"timestamp":"2026-12-17T10:00:02.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"text":"Hello"}]}}"#,
            r#"{"timestamp":"2026-12-17T10:00:06.000Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"output_tokens":360,"input_tokens":5000,"cached_input_tokens":4000}}}}"#,
        ]
        .join("\n");
        std::fs::write(&tmp, format!("{lines}\n")).unwrap();
        let recs = parse_rollout(&tmp);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].output_tokens, 360);
        assert_eq!(recs[0].input_tokens, 1000);
        assert_eq!(recs[0].cache_read_tokens, 4000);
        assert!(recs[0].session_id.starts_with("rollout-legacy-"));
    }
}
