pub mod claude;
pub mod codex;
pub mod gemini;
pub mod kimi;
pub mod zcode;

use crate::engine::fill_session_gaps;
use crate::model::{ProviderId, RequestRecord};
use chrono::DateTime;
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
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 / 1e9)
}

pub fn all_adapters() -> Vec<Box<dyn ProviderAdapter>> {
    vec![
        Box::new(claude::ClaudeAdapter),
        Box::new(gemini::GeminiAdapter),
        Box::new(codex::CodexAdapter),
        Box::new(kimi::KimiAdapter),
        Box::new(zcode::ZCodeAdapter),
    ]
}

pub fn collect_provider(id: ProviderId) -> Vec<RequestRecord> {
    let adapter = all_adapters().into_iter().find(|a| a.id() == id);
    let mut recs = adapter.map(|a| a.collect()).unwrap_or_default();
    fill_session_gaps(&mut recs);
    recs
}

pub fn collect_provider_recent(id: ProviderId, lookback_secs: u64) -> Vec<RequestRecord> {
    let cutoff = SystemTime::now().checked_sub(Duration::from_secs(lookback_secs + 60));
    let adapter = all_adapters().into_iter().find(|a| a.id() == id);
    let mut recs = adapter.map(|a| a.collect_since(cutoff)).unwrap_or_default();
    fill_session_gaps(&mut recs);
    recs
}
