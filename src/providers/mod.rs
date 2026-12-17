pub mod claude;
pub mod codex;
pub mod deepseek;
pub mod gemini;
pub mod kimi;
pub mod opencode;
pub mod zcode;

use crate::engine::fill_session_gaps;
use crate::model::{ProviderId, RequestRecord};
use jiff::Timestamp;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type ParseCacheEntry = (u64, u128, Vec<RequestRecord>);
static FILE_PARSE_CACHE: OnceLock<RwLock<HashMap<PathBuf, ParseCacheEntry>>> = OnceLock::new();

/// Memoize parsed records per file keyed by `(byte_len, mtime_nanos)` so unchanged
/// active-window logs are never re-opened or re-parsed on 3-second tray polls.
pub fn cached_parse_file<F>(path: &Path, parse_fn: F) -> Vec<RequestRecord>
where
    F: FnOnce(&Path) -> Vec<RequestRecord>,
{
    let meta = std::fs::metadata(path).ok();
    let key = meta.and_then(|m| {
        let len = m.len();
        let mt = m
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some((len, mt))
    });
    let cache = FILE_PARSE_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some((len, mt)) = key {
        if let Ok(r) = cache.read() {
            if let Some((clen, cmt, recs)) = r.get(path) {
                if *clen == len && *cmt == mt {
                    return recs.clone();
                }
            }
        }
    }
    let recs = parse_fn(path);
    if let Some((len, mt)) = key {
        if let Ok(mut w) = cache.write() {
            if w.len() > 256 {
                w.clear();
            }
            w.insert(path.to_path_buf(), (len, mt, recs.clone()));
        }
    }
    recs
}

/// Read lines from a file without aborting on a single invalid UTF-8 byte sequence.
pub fn read_lossy_lines(path: &Path) -> Vec<String> {
    let Ok(f) = File::open(path) else {
        return vec![];
    };
    let mut reader = BufReader::new(f);
    let mut out = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let s = String::from_utf8_lossy(&buf);
                out.push(s.trim_end_matches(['\r', '\n']).to_string());
            }
            Err(_) => break,
        }
    }
    out
}

pub fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub trait ProviderAdapter: Send + Sync {
    fn id(&self) -> ProviderId;
    fn default_root(&self) -> Option<PathBuf>;
    fn collect_since(&self, min_mtime: Option<SystemTime>) -> Vec<RequestRecord>;
}

pub fn file_modified_since(path: &Path, min_mtime: Option<SystemTime>) -> bool {
    let Some(cutoff) = min_mtime else {
        return true;
    };
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|mt| mt >= cutoff)
        .unwrap_or(false)
}

pub fn iso_ts(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    s.parse::<Timestamp>()
        .ok()
        .map(|ts| ts.as_second() as f64 + ts.subsec_nanosecond() as f64 / 1e9)
}

pub fn all_adapters() -> Vec<Box<dyn ProviderAdapter>> {
    vec![
        Box::new(claude::ClaudeAdapter),
        Box::new(gemini::GeminiAdapter),
        Box::new(codex::CodexAdapter),
        Box::new(deepseek::DeepSeekAdapter),
        Box::new(kimi::KimiAdapter),
        Box::new(zcode::ZCodeAdapter),
        Box::new(opencode::OpenCodeAdapter),
    ]
}

/// Automatically re-attribute any `deepseek*` model logged via another harness
/// (Claude Code, OpenCode, ZCode, Codex, etc.) into `ProviderId::DeepSeek`.
fn normalize_provider_routing(recs: &mut [RequestRecord]) {
    for r in recs.iter_mut() {
        if r.model.to_lowercase().contains("deepseek") {
            r.provider = ProviderId::DeepSeek;
        }
    }
}

pub fn collect_all_since(min_mtime: Option<SystemTime>) -> Vec<RequestRecord> {
    use rayon::prelude::*;
    let adapters = all_adapters();
    let mut all: Vec<RequestRecord> = adapters
        .par_iter()
        .flat_map(|a| a.collect_since(min_mtime))
        .collect();
    normalize_provider_routing(&mut all);
    fill_session_gaps(&mut all);
    all.sort_by(|a, b| {
        a.end
            .partial_cmp(&b.end)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    all
}

/// Single-pass collection across all adapters, grouped by attributed `ProviderId`
/// (avoids rescanning every provider twice when DeepSeek is included).
pub fn collect_all_grouped(
    min_mtime: Option<SystemTime>,
) -> HashMap<ProviderId, Vec<RequestRecord>> {
    let mut grouped: HashMap<ProviderId, Vec<RequestRecord>> = HashMap::new();
    for r in collect_all_since(min_mtime) {
        grouped.entry(r.provider).or_default().push(r);
    }
    grouped
}

pub fn collect_all_recent(lookback_secs: u64) -> Vec<RequestRecord> {
    let cutoff = SystemTime::now().checked_sub(Duration::from_secs(lookback_secs + 60));
    collect_all_since(cutoff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_timestamps() {
        let ts = iso_ts("2026-12-17T10:00:00.500Z").unwrap();
        assert!((ts - 1_797_501_600.5).abs() < 1e-3);
        assert!(iso_ts("").is_none());
        assert!(iso_ts("not-a-date").is_none());
    }

    #[test]
    fn routes_deepseek_models_from_any_harness() {
        let mut recs = vec![
            RequestRecord {
                provider: ProviderId::Claude,
                start: 10.0,
                end: 20.0,
                first_block: None,
                output_tokens: 500,
                input_tokens: 1000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                thinking_tokens: 0,
                text_chars: 0,
                model: "deepseek-reasoner".to_string(),
                session_id: "s1".to_string(),
                request_id: "r1".to_string(),
                project: "p".to_string(),
                is_subagent: false,
                tool_exec_sec: 0.0,
                harness_sec: 0.0,
                prev_tools: vec![],
            },
            RequestRecord {
                provider: ProviderId::Claude,
                start: 30.0,
                end: 40.0,
                first_block: None,
                output_tokens: 500,
                input_tokens: 1000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                thinking_tokens: 0,
                text_chars: 0,
                model: "claude-opus-5-5".to_string(),
                session_id: "s1".to_string(),
                request_id: "r2".to_string(),
                project: "p".to_string(),
                is_subagent: false,
                tool_exec_sec: 0.0,
                harness_sec: 0.0,
                prev_tools: vec![],
            },
        ];
        normalize_provider_routing(&mut recs);
        assert_eq!(recs[0].provider, ProviderId::DeepSeek);
        assert_eq!(recs[1].provider, ProviderId::Claude);
    }
}
