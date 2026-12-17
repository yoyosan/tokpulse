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
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub trait ProviderAdapter: Send + Sync {
    fn id(&self) -> ProviderId;
    fn default_root(&self) -> Option<PathBuf>;
    fn collect_since(&self, min_mtime: Option<SystemTime>) -> Vec<RequestRecord>;
    fn collect(&self) -> Vec<RequestRecord> {
        self.collect_since(None)
    }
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

pub fn collect_provider(id: ProviderId) -> Vec<RequestRecord> {
    if id == ProviderId::DeepSeek {
        return collect_all_since(None)
            .into_iter()
            .filter(|r| r.provider == ProviderId::DeepSeek)
            .collect();
    }
    let adapter = all_adapters().into_iter().find(|a| a.id() == id);
    let mut recs = adapter.map(|a| a.collect()).unwrap_or_default();
    normalize_provider_routing(&mut recs);
    recs.retain(|r| r.provider == id);
    fill_session_gaps(&mut recs);
    recs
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
    all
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
