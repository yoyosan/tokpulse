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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_CACHE_ENTRIES: usize = 64;
const EVICT_TO_ENTRIES: usize = 32;
const READER_BUF_CAP: usize = 64 * 1024;
const MAX_LINE_BUF_CAP: usize = 256 * 1024;

struct ParseCacheEntry {
    byte_len: u64,
    mtime_nanos: u128,
    last_used_tick: AtomicU64,
    recs: Arc<Vec<RequestRecord>>,
}

static CACHE_TICK: AtomicU64 = AtomicU64::new(1);
static FILE_PARSE_CACHE: OnceLock<RwLock<HashMap<PathBuf, ParseCacheEntry>>> = OnceLock::new();

/// Memoize parsed records per file keyed by `(byte_len, mtime_nanos)` so unchanged
/// active-window logs are never re-opened or re-parsed on 3-second tray polls.
/// When `use_cache` is `false` (full-history scans), parses directly without reading
/// or polluting the bounded live cache.
pub fn cached_parse_file<F>(path: &Path, use_cache: bool, parse_fn: F) -> Arc<Vec<RequestRecord>>
where
    F: FnOnce(&Path) -> Vec<RequestRecord>,
{
    if !use_cache {
        return Arc::new(parse_fn(path));
    }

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
            if let Some(entry) = r.get(path) {
                if entry.byte_len == len && entry.mtime_nanos == mt {
                    let tick = CACHE_TICK.fetch_add(1, Ordering::Relaxed);
                    entry.last_used_tick.store(tick, Ordering::Relaxed);
                    return Arc::clone(&entry.recs);
                }
            }
        }
    }
    let recs = Arc::new(parse_fn(path));
    if let Some((len, mt)) = key {
        if let Ok(mut w) = cache.write() {
            if !w.contains_key(path) && w.len() >= MAX_CACHE_ENTRIES {
                let mut by_age: Vec<(PathBuf, u64)> = w
                    .iter()
                    .map(|(k, v)| (k.clone(), v.last_used_tick.load(Ordering::Relaxed)))
                    .collect();
                by_age.sort_by_key(|(_, tick)| *tick);
                let to_remove = w.len().saturating_sub(EVICT_TO_ENTRIES);
                for (old_k, _) in by_age.into_iter().take(to_remove) {
                    w.remove(&old_k);
                }
            }
            let tick = CACHE_TICK.fetch_add(1, Ordering::Relaxed);
            w.insert(
                path.to_path_buf(),
                ParseCacheEntry {
                    byte_len: len,
                    mtime_nanos: mt,
                    last_used_tick: AtomicU64::new(tick),
                    recs: Arc::clone(&recs),
                },
            );
        }
    }
    recs
}

/// Flatten an `Arc<Vec<RequestRecord>>`, moving zero-copy on full scans (`None`)
/// or cloning only records near/after `min_mtime` (with 1h slack for gap/block context).
pub fn filter_recent_records(
    recs: Arc<Vec<RequestRecord>>,
    min_mtime: Option<SystemTime>,
) -> Vec<RequestRecord> {
    let Some(mt) = min_mtime else {
        return Arc::try_unwrap(recs).unwrap_or_else(|a| (*a).clone());
    };
    let cutoff = mt
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
        - 3600.0;
    recs.iter().filter(|r| r.end >= cutoff).cloned().collect()
}

/// Stream lines from any `BufRead` source without aborting on invalid UTF-8 bytes or
/// buffering the whole stream. Shrinks the reused line buffer after oversized lines.
fn for_each_lossy_line_reader<R, F>(reader: &mut R, mut f: F)
where
    R: BufRead,
    F: FnMut(&str),
{
    let mut buf = Vec::with_capacity(8 * 1024);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n' | b'\r')) {
                    buf.pop();
                }
                let s = String::from_utf8_lossy(&buf);
                f(&s);
                if buf.capacity() > MAX_LINE_BUF_CAP {
                    buf.clear();
                    buf.shrink_to(READER_BUF_CAP);
                }
            }
            Err(_) => break,
        }
    }
}

/// Stream lines from a plain file without aborting on invalid UTF-8 bytes or buffering the whole file.
pub fn for_each_lossy_line<F>(path: &Path, f: F)
where
    F: FnMut(&str),
{
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut reader = BufReader::with_capacity(READER_BUF_CAP, file);
    for_each_lossy_line_reader(&mut reader, f);
}

/// Stream lines from a zstd-compressed file (supporting concatenated multi-frame streams
/// such as DeepSeek Harness `session.v4.jsonl.zstd`) using pure-Rust `ruzstd`.
pub fn for_each_lossy_zstd_line<F>(path: &Path, mut f: F)
where
    F: FnMut(&str),
{
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut raw_reader = BufReader::with_capacity(READER_BUF_CAP, file);
    loop {
        match raw_reader.fill_buf() {
            Ok(buf) if !buf.is_empty() => {}
            _ => break,
        }
        let Ok(decoder) = ruzstd::decoding::StreamingDecoder::new(&mut raw_reader) else {
            break;
        };
        let mut dec_reader = BufReader::with_capacity(READER_BUF_CAP, decoder);
        for_each_lossy_line_reader(&mut dec_reader, &mut f);
    }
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

/// Syncs all providers into SQLite one adapter at a time (dropping each adapter's
/// records before moving to the next) to minimize peak memory on full-history scans.
pub fn sync_all_to_db(min_mtime: Option<SystemTime>) {
    for adapter in all_adapters() {
        let mut recs = adapter.collect_since(min_mtime);
        if recs.is_empty() {
            continue;
        }
        normalize_provider_routing(&mut recs);
        fill_session_gaps(&mut recs);
        crate::db::upsert_records(&recs);
    }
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

    #[test]
    fn for_each_lossy_line_handles_crlf_lf_and_invalid_utf8() {
        let tmp = std::env::temp_dir().join(format!("tokpulse-lossy-{}.log", std::process::id()));
        std::fs::write(&tmp, b"first\r\nsecond\nhello \xff world\n").unwrap();
        let mut lines = Vec::new();
        for_each_lossy_line(&tmp, |l| lines.push(l.to_string()));
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(lines, vec!["first", "second", "hello \u{FFFD} world"]);
    }

    #[test]
    fn cached_parse_file_skips_cache_when_disabled() {
        let tmp = std::env::temp_dir().join(format!("tokpulse-nocache-{}.log", std::process::id()));
        std::fs::write(&tmp, "x").unwrap();
        let mut calls = 0;
        let _ = cached_parse_file(&tmp, false, |_| {
            calls += 1;
            vec![]
        });
        let _ = cached_parse_file(&tmp, false, |_| {
            calls += 1;
            vec![]
        });
        assert_eq!(calls, 2);
        let in_cache = FILE_PARSE_CACHE
            .get()
            .and_then(|c| c.read().ok())
            .map(|r| r.contains_key(&tmp))
            .unwrap_or(false);
        assert!(!in_cache, "use_cache=false must not insert into cache");
        let _ = std::fs::remove_file(&tmp);
    }
}
