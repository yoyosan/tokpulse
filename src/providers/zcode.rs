use super::{file_modified_since, iso_ts, ProviderAdapter};
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

pub struct ZCodeAdapter;

impl ProviderAdapter for ZCodeAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::ZCode
    }

    fn default_root(&self) -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".zcode").join("cli").join("rollout"))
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
                        .map(|n| {
                            (n.starts_with("model-io-sess_") || n.starts_with("model-io-session_"))
                                && n.ends_with(".jsonl")
                        })
                        .unwrap_or(false)
                    && file_modified_since(e.path(), min_mtime)
            })
            .map(|e| e.into_path())
            .collect();

        files.par_iter().flat_map(|p| parse_rollout(p)).collect()
    }
}

fn norm_sid(raw: &str) -> String {
    let mut s = raw.trim();
    for pfx in ["model-io-session_", "model-io-sess_", "session_", "sess_"] {
        if let Some(rest) = s.strip_prefix(pfx) {
            s = rest;
        }
    }
    s.chars().take(8).collect()
}

fn parse_rollout(path: &Path) -> Vec<RequestRecord> {
    let Ok(f) = File::open(path) else {
        return vec![];
    };
    let mut out = Vec::new();
    let mut prev_tools: Vec<String> = Vec::new();
    for line in BufReader::new(f).lines().map_while(Result::ok) {
        if !line.contains("\"outputTokens\"") {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if d.get("querySource")
            .and_then(|v| v.as_str())
            .unwrap_or("main_turn")
            != "main_turn"
        {
            continue;
        }
        let Some(resp) = d.get("response") else {
            continue;
        };
        let Some(u) = resp.get("usage") else { continue };
        let out_tok = u.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
        if out_tok == 0 {
            continue;
        }
        let Some(s) = d.get("startedAt").and_then(|v| v.as_str()).and_then(iso_ts) else {
            continue;
        };
        let mut e = match d
            .get("completedAt")
            .and_then(|v| v.as_str())
            .and_then(iso_ts)
        {
            Some(v) => v,
            None => continue,
        };
        if let Some(ms) = d
            .get("durationMs")
            .and_then(|v| v.as_f64())
            .filter(|&ms| ms > 0.0)
        {
            e = s + ms / 1000.0;
        }
        let next_tools: Vec<String> = resp
            .get("toolCalls")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|tc| {
                        tc.get("toolName")
                            .or_else(|| tc.get("name"))
                            .and_then(|v| v.as_str())
                            .map(String::from)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let pt = std::mem::replace(&mut prev_tools, next_tools);

        let rz_chars = resp
            .get("reasoningText")
            .and_then(|v| v.as_str())
            .map(|s| s.len() as u64)
            .unwrap_or(0);
        let tx_chars = resp
            .get("text")
            .and_then(|v| v.as_str())
            .map(|s| s.len() as u64)
            .unwrap_or(0);
        out.push(RequestRecord {
            provider: ProviderId::ZCode,
            start: s,
            end: e,
            first_block: None,
            output_tokens: out_tok,
            input_tokens: u.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0),
            cache_read_tokens: u
                .get("cacheReadTokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            cache_write_tokens: u
                .get("cacheWriteTokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            thinking_tokens: rz_chars / 4,
            text_chars: tx_chars,
            model: d
                .pointer("/model/modelId")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string(),
            session_id: norm_sid(d.get("sessionId").and_then(|v| v.as_str()).unwrap_or("")),
            project: "zcode".to_string(),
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
    fn parses_anonymized_zcode_rollout_fixture() {
        let tmp =
            std::env::temp_dir().join(format!("model-io-sess_test_{}.jsonl", std::process::id()));
        let sample = r#"{"sessionId":"sess_abc123456789","startedAt":"2026-12-17T10:00:00.000Z","completedAt":"2026-12-17T10:00:05.000Z","durationMs":4000,"model":{"modelId":"GLM-5.4"},"response":{"text":"Hello world from ZCode","reasoning":"thinking...","usage":{"outputTokens":200,"inputTokens":5000,"cacheReadTokens":3000}}}"#;
        std::fs::write(&tmp, format!("{sample}\n")).unwrap();
        let recs = parse_rollout(&tmp);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.provider, ProviderId::ZCode);
        assert_eq!(r.model, "GLM-5.4");
        assert!((r.dur() - 4.0).abs() < 1e-6);
        assert!((r.tps().unwrap() - 50.0).abs() < 1e-6);
    }
}
