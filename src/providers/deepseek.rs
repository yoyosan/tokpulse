use super::{
    file_modified_since, filter_recent_records, for_each_lossy_line, iso_ts, now_unix_secs,
    ProviderAdapter,
};
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

/// Dedicated DeepSeek adapter for standalone DeepSeek CLI / harness JSONL logs (`~/.deepseek/`).
/// In addition, `providers::collect_all_since` automatically routes any `deepseek*` model logged
/// through Claude Code, OpenCode, ZCode, Codex, etc. into `ProviderId::DeepSeek`.
pub struct DeepSeekAdapter;

impl ProviderAdapter for DeepSeekAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::DeepSeek
    }

    fn default_root(&self) -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".deepseek"))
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
                    && e.path().extension().and_then(|s| s.to_str()) == Some("jsonl")
                    && file_modified_since(e.path(), min_mtime)
            })
            .map(|e| e.into_path())
            .collect();

        let use_cache = min_mtime.is_some();
        files
            .par_iter()
            .flat_map(|p| {
                let recs = super::cached_parse_file(p, use_cache, parse_jsonl);
                filter_recent_records(recs, min_mtime)
            })
            .collect()
    }
}

fn parse_jsonl(path: &Path) -> Vec<RequestRecord> {
    let sid = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("deepseek")
        .to_string();
    let max_ts = now_unix_secs() + 300.0;
    let mut out = Vec::new();
    for_each_lossy_line(path, |line| {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(usage) = v.get("usage") else {
            return;
        };
        let out_t = usage
            .get("completion_tokens")
            .or_else(|| usage.get("output_tokens"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        if out_t == 0 {
            return;
        }
        let inp_t = usage
            .get("prompt_tokens")
            .or_else(|| usage.get("input_tokens"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let cr = usage
            .get("prompt_cache_hit_tokens")
            .or_else(|| usage.get("cache_read_input_tokens"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let reas = usage
            .get("completion_tokens_details")
            .and_then(|d| d.get("reasoning_tokens"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let dur = v
            .get("duration_ms")
            .or_else(|| v.get("durationMs"))
            .and_then(|x| x.as_f64())
            .map(|ms| ms / 1000.0)
            .unwrap_or(0.0);
        let raw_end = v
            .get("timestamp")
            .and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(iso_ts)))
            .unwrap_or(0.0);
        // Normalize millisecond timestamps to seconds and reject implausible future dates.
        let end = if raw_end > 1e11 {
            raw_end / 1000.0
        } else {
            raw_end
        };
        if !dur.is_finite() || !end.is_finite() || dur <= 0.0 || end <= 0.0 || end > max_ts {
            return;
        }
        let model = v
            .get("model")
            .and_then(|x| x.as_str())
            .unwrap_or("deepseek-chat")
            .to_string();
        let req_id = v
            .get("id")
            .and_then(|x| x.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("ds:{:.3}", end - dur));
        out.push(RequestRecord {
            provider: ProviderId::DeepSeek,
            start: end - dur,
            end,
            first_block: None,
            output_tokens: out_t,
            input_tokens: inp_t.saturating_sub(cr),
            cache_read_tokens: cr,
            cache_write_tokens: 0,
            thinking_tokens: reas,
            text_chars: 0,
            model,
            session_id: sid.clone(),
            request_id: req_id,
            project: "deepseek".to_string(),
            is_subagent: false,
            tool_exec_sec: 0.0,
            harness_sec: 0.0,
            prev_tools: Vec::new(),
        });
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_anonymized_deepseek_jsonl_fixture() {
        let tmp = std::env::temp_dir().join(format!("tokpulse-ds-{}.jsonl", std::process::id()));
        let sample = r#"{"model":"deepseek-reasoner","timestamp":1797501610.0,"duration_ms":8000,"usage":{"prompt_tokens":10000,"prompt_cache_hit_tokens":8000,"completion_tokens":640,"completion_tokens_details":{"reasoning_tokens":240}}}"#;
        std::fs::write(&tmp, format!("{sample}\n")).unwrap();
        let recs = parse_jsonl(&tmp);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.provider, ProviderId::DeepSeek);
        assert_eq!(r.output_tokens, 640);
        assert_eq!(r.input_tokens, 2000);
        assert_eq!(r.cache_read_tokens, 8000);
        assert_eq!(r.thinking_tokens, 240);
        assert!((r.tps().unwrap() - 80.0).abs() < 1e-6);
    }
}
