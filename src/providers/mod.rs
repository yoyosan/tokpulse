pub mod claude;
pub mod codex;
pub mod gemini;
pub mod kimi;
pub mod zcode;

use crate::engine::fill_session_gaps;
use crate::model::{ProviderId, RequestRecord};
use chrono::DateTime;
use std::path::PathBuf;

pub trait ProviderAdapter: Send + Sync {
    fn id(&self) -> ProviderId;
    fn default_root(&self) -> Option<PathBuf>;
    fn collect(&self) -> Vec<RequestRecord>;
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
