use super::{
    file_modified_since, filter_recent_records, for_each_lossy_line, for_each_lossy_zstd_line,
    iso_ts, now_unix_secs, ProviderAdapter,
};
use crate::engine::TOOL_GAP_MAX_SEC;
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

/// Dedicated DeepSeek adapter covering:
/// 1. DeepSeek Harness CLI (`dsh`) zstd-compressed / plain session logs (`~/.dsh/sessions/`),
///    strictly filtered to `deepseek*` / `deepseek-official` turns.
/// 2. Standalone DeepSeek CLI / harness JSONL logs (`~/.deepseek/`).
///
/// In addition, `providers::collect_all_since` automatically routes any `deepseek*` model logged
/// through Claude Code, OpenCode, ZCode, Codex, etc. into `ProviderId::DeepSeek`.
pub struct DeepSeekAdapter;

impl DeepSeekAdapter {
    fn dsh_root() -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".dsh").join("sessions"))
    }

    fn legacy_root() -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".deepseek"))
    }
}

fn is_dsh_session_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    name.starts_with("session")
        && (name.ends_with(".jsonl.zstd")
            || name.ends_with(".jsonl.zst")
            || name.ends_with(".jsonl"))
}

impl ProviderAdapter for DeepSeekAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::DeepSeek
    }

    fn default_root(&self) -> Option<PathBuf> {
        if let Some(dsh) = Self::dsh_root().filter(|p| p.is_dir()) {
            return Some(dsh);
        }
        Self::legacy_root()
    }

    fn collect_since(&self, min_mtime: Option<SystemTime>) -> Vec<RequestRecord> {
        let use_cache = min_mtime.is_some();
        let mut out = Vec::new();

        if let Some(dsh_root) = Self::dsh_root().filter(|p| p.is_dir()) {
            let files: Vec<PathBuf> = WalkDir::new(&dsh_root)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_type().is_file()
                        && is_dsh_session_file(e.path())
                        && file_modified_since(e.path(), min_mtime)
                })
                .map(|e| e.into_path())
                .collect();
            out.par_extend(files.par_iter().flat_map(|p| {
                let recs = super::cached_parse_file(p, use_cache, parse_dsh_session);
                filter_recent_records(recs, min_mtime)
            }));
        }

        if let Some(legacy_root) = Self::legacy_root().filter(|p| p.is_dir()) {
            let files: Vec<PathBuf> = WalkDir::new(&legacy_root)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_type().is_file()
                        && e.path().extension().and_then(|s| s.to_str()) == Some("jsonl")
                        && file_modified_since(e.path(), min_mtime)
                })
                .map(|e| e.into_path())
                .collect();
            out.par_extend(files.par_iter().flat_map(|p| {
                let recs = super::cached_parse_file(p, use_cache, parse_jsonl);
                filter_recent_records(recs, min_mtime)
            }));
        }

        out
    }
}

#[derive(Default)]
struct DshContentSummary {
    reasoning_chars: u64,
    text_chars: u64,
    tool_names: Vec<String>,
}

struct CharCount(u64);

impl<'de> Deserialize<'de> for CharCount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = CharCount;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("string or ignored value")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(CharCount(v.chars().count() as u64))
            }
            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(CharCount(v.chars().count() as u64))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(CharCount(0))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(CharCount(0))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CharCount(0))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CharCount(0))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CharCount(0))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(CharCount(0))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(CharCount(0))
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct DshBlockSummary {
    kind: Option<String>,
    text_chars: u64,
    name: Option<String>,
}

impl<'de> Deserialize<'de> for DshBlockSummary {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = DshBlockSummary;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("dsh content block object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut kind = None;
                let mut text_chars = 0;
                let mut name = None;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    match key.as_ref() {
                        "type" => kind = map.next_value::<Option<String>>()?,
                        "text" => text_chars = map.next_value::<CharCount>()?.0,
                        "name" => name = map.next_value::<Option<String>>()?,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(DshBlockSummary {
                    kind,
                    text_chars,
                    name,
                })
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(DshBlockSummary {
                    kind: None,
                    text_chars: 0,
                    name: None,
                })
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(DshBlockSummary {
                    kind: None,
                    text_chars: 0,
                    name: None,
                })
            }
        }
        deserializer.deserialize_any(V)
    }
}

fn deser_dsh_content<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<DshContentSummary, D::Error> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = DshContentSummary;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("dsh content array")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut summary = DshContentSummary::default();
            while let Some(blk) = seq.next_element::<DshBlockSummary>()? {
                match blk.kind.as_deref() {
                    Some("reasoning") => summary.reasoning_chars += blk.text_chars,
                    Some("text") => summary.text_chars += blk.text_chars,
                    Some("tool-call") => {
                        if let Some(n) = blk.name {
                            summary.tool_names.push(n);
                        }
                    }
                    _ => {}
                }
            }
            Ok(summary)
        }
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok(DshContentSummary::default())
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(DshContentSummary::default())
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(DshContentSummary::default())
        }
    }
    deserializer.deserialize_any(V)
}

fn deser_dsh_first_stream_ts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    struct StreamEntryTs(Option<f64>);
    impl<'de> Deserialize<'de> for StreamEntryTs {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct EntryV;
            impl<'de> Visitor<'de> for EntryV {
                type Value = StreamEntryTs;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("stream chunk object")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    let mut ts = None;
                    while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                        match key.as_ref() {
                            "time" | "time0" => {
                                if let Some(v) = map.next_value::<Option<f64>>()? {
                                    if ts.is_none() {
                                        ts = Some(v);
                                    }
                                }
                            }
                            _ => {
                                let _ = map.next_value::<IgnoredAny>()?;
                            }
                        }
                    }
                    Ok(StreamEntryTs(ts))
                }
                fn visit_unit<E>(self) -> Result<Self::Value, E> {
                    Ok(StreamEntryTs(None))
                }
            }
            deserializer.deserialize_any(EntryV)
        }
    }

    struct SeqV;
    impl<'de> Visitor<'de> for SeqV {
        type Value = Option<f64>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("stream array")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut first = None;
            while let Some(entry) = seq.next_element::<StreamEntryTs>()? {
                if first.is_none() {
                    first = entry.0;
                }
            }
            Ok(first)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
    }
    deserializer.deserialize_any(SeqV)
}

#[derive(Deserialize)]
struct DshSource {
    provider: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
struct DshUsage {
    #[serde(rename = "inputTokens")]
    input_tokens: Option<u64>,
    #[serde(rename = "outputTokens")]
    output_tokens: Option<u64>,
    #[serde(rename = "cacheReadTokens")]
    cache_read_tokens: Option<u64>,
    #[serde(rename = "cacheWriteTokens")]
    cache_write_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct DshMessage {
    id: Option<String>,
    source: Option<DshSource>,
    #[serde(default, deserialize_with = "deser_dsh_content")]
    content: DshContentSummary,
}

#[derive(Deserialize)]
struct DshData {
    name: Option<String>,
    message: Option<DshMessage>,
    usage: Option<DshUsage>,
    #[serde(default, deserialize_with = "deser_dsh_first_stream_ts")]
    stream: Option<f64>,
}

#[derive(Deserialize)]
struct DshEvent {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    cwd: Option<String>,
    time: Option<f64>,
    data: Option<DshData>,
}

fn dsh_project_from_cwd(cwd: &str) -> String {
    let base = Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cwd);
    if base.starts_with("dsh-review.") {
        "dsh-review".to_string()
    } else if base.is_empty() {
        "deepseek".to_string()
    } else {
        base.to_string()
    }
}

fn parse_dsh_session(path: &Path) -> Vec<RequestRecord> {
    let fallback_sid = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("dsh")
        .to_string();
    let mut sid = fallback_sid;
    let mut project = "deepseek".to_string();
    let mut step_start: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut last_tools: Vec<String> = Vec::new();
    let mut last_tool_res: Option<f64> = None;
    let mut out = Vec::new();

    let is_zstd = matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("zstd" | "zst")
    );
    let mut handle_line = |line: &str| {
        // Fast pre-filter skips 400k+ streaming chunk events in v1 sessions
        if !line.contains("\"assistant/message\"")
            && !line.contains("\"step/start\"")
            && !line.contains("\"tool/call\"")
            && !line.contains("\"tool/result\"")
            && !line.contains("\"type\":\"session\"")
            && !line.contains("\"type\": \"session\"")
        {
            return;
        }
        let Ok(ev) = serde_json::from_str::<DshEvent>(line) else {
            return;
        };
        let Some(kind) = ev.kind.as_deref() else {
            return;
        };
        let ts = ev.time.map(|ms| ms / 1000.0);

        match kind {
            "session" => {
                if let Some(id) = ev.id.filter(|s| !s.is_empty()) {
                    sid = id;
                }
                if let Some(cwd) = ev.cwd.filter(|s| !s.is_empty()) {
                    project = dsh_project_from_cwd(&cwd);
                }
            }
            "step/start" => {
                if let Some(t) = ts {
                    step_start = Some(t);
                }
            }
            "tool/call" => {
                if let Some(name) = ev.data.and_then(|d| d.name).filter(|s| !s.is_empty()) {
                    if !last_tools.contains(&name) {
                        last_tools.push(name);
                    }
                }
            }
            "tool/result" => {
                if let Some(t) = ts {
                    last_tool_res = Some(t);
                }
            }
            "assistant/message" => {
                let Some(end) = ts else {
                    return;
                };
                let start = step_start.take().or(prev_end);
                let prev_tools = std::mem::take(&mut last_tools);
                let tr_opt = last_tool_res.take();

                let Some(data) = ev.data else {
                    prev_end = Some(prev_end.map(|pe| pe.max(end)).unwrap_or(end));
                    return;
                };
                let msg = data.message;
                let (prov, model_str) = match msg.as_ref().and_then(|m| m.source.as_ref()) {
                    Some(src) => (
                        src.provider.as_deref().unwrap_or(""),
                        src.model.as_deref().unwrap_or("deepseek-chat"),
                    ),
                    None => ("", ""),
                };
                let is_deepseek = prov.to_lowercase().contains("deepseek")
                    || model_str.to_lowercase().contains("deepseek");
                let model = model_str.to_string();

                // Save next turn's tool calls before filtering so non-DeepSeek turns reset cleanly
                let next_tools = msg
                    .as_ref()
                    .map(|m| m.content.tool_names.clone())
                    .unwrap_or_default();

                if !is_deepseek {
                    prev_end = Some(prev_end.map(|pe| pe.max(end)).unwrap_or(end));
                    return;
                }

                let Some(u) = data.usage else {
                    prev_end = Some(prev_end.map(|pe| pe.max(end)).unwrap_or(end));
                    last_tools = next_tools;
                    return;
                };
                let out_tok = u.output_tokens.unwrap_or(0);
                if out_tok == 0 {
                    prev_end = Some(prev_end.map(|pe| pe.max(end)).unwrap_or(end));
                    last_tools = next_tools;
                    return;
                }
                let Some(start) = start.filter(|&s| s < end && (end - s) <= 900.0) else {
                    prev_end = Some(prev_end.map(|pe| pe.max(end)).unwrap_or(end));
                    last_tools = next_tools;
                    return;
                };

                let (mut tool_exec, mut harness) = (0.0, 0.0);
                if let Some(pe) = prev_end {
                    let gap = start - pe;
                    if (!prev_tools.is_empty() || tr_opt.is_some())
                        && gap > 0.0
                        && gap <= TOOL_GAP_MAX_SEC
                    {
                        if let Some(tr) = tr_opt.filter(|&tr| tr >= pe && tr <= start) {
                            tool_exec = tr - pe;
                            harness = start - tr;
                        } else {
                            tool_exec = gap;
                        }
                    }
                }

                let first_block = data
                    .stream
                    .map(|ms| ms / 1000.0)
                    .filter(|&fb| fb > start && fb <= end);
                let (reasoning_chars, text_chars, req_id) = match msg {
                    Some(m) => (
                        m.content.reasoning_chars,
                        m.content.text_chars,
                        m.id.filter(|s| !s.is_empty())
                            .unwrap_or_else(|| format!("dsh:{:.3}", start)),
                    ),
                    None => (0, 0, format!("dsh:{:.3}", start)),
                };

                out.push(RequestRecord {
                    provider: ProviderId::DeepSeek,
                    start,
                    end,
                    first_block,
                    output_tokens: out_tok,
                    // Note: in dsh logs, inputTokens is already uncached input tokens.
                    input_tokens: u.input_tokens.unwrap_or(0),
                    cache_read_tokens: u.cache_read_tokens.unwrap_or(0),
                    cache_write_tokens: u.cache_write_tokens.unwrap_or(0),
                    thinking_tokens: reasoning_chars / 4,
                    text_chars,
                    model,
                    session_id: sid.clone(),
                    request_id: req_id,
                    project: project.clone(),
                    is_subagent: false,
                    tool_exec_sec: tool_exec,
                    harness_sec: harness,
                    prev_tools,
                });
                last_tools = next_tools;
                prev_end = Some(prev_end.map(|pe| pe.max(end)).unwrap_or(end));
            }
            _ => {}
        }
    };

    if is_zstd {
        for_each_lossy_zstd_line(path, &mut handle_line);
    } else {
        for_each_lossy_line(path, &mut handle_line);
    }
    out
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

    #[test]
    fn parses_dsh_v4_session_filters_non_deepseek_and_preserves_ttft() {
        let dir =
            std::env::temp_dir().join(format!("tokpulse-dsh-{}-session-abc", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("session.v4.jsonl");
        let lines = [
            r#"{"type":"session","version":4,"id":"session-abc","cwd":"/tmp/dsh-review.XYZ123"}"#,
            r#"{"type":"step/start","time":1798713902000,"data":{"turn":1,"step":1}}"#,
            r#"{"type":"assistant/message","time":1798713907000,"data":{"message":{"id":"m1","source":{"provider":"deepseek-official","model":"deepseek-flash"},"content":[{"type":"reasoning","text":"12345678"},{"type":"tool-call","name":"bash"}]},"usage":{"inputTokens":9000,"outputTokens":500,"cacheReadTokens":4000,"cacheWriteTokens":0},"stream":[{"type":"chunk","time":1798713903000}]}}"#,
            r#"{"type":"tool/call","time":1798713907001,"data":{"name":"bash"}}"#,
            r#"{"type":"tool/result","time":1798713909000,"data":{}}"#,
            r#"{"type":"step/start","time":1798713909500,"data":{"turn":1,"step":2}}"#,
            r#"{"type":"assistant/message","time":1798713914500,"data":{"message":{"id":"m2","source":{"provider":"omlx","model":"Qwen3.8-27B"},"content":[{"type":"text","text":"local"}]},"usage":{"inputTokens":1000,"outputTokens":200,"cacheReadTokens":0}}}"#,
            r#"{"type":"step/start","time":1798713915000,"data":{"turn":1,"step":3}}"#,
            r#"{"type":"assistant/message","time":1798713920000,"data":{"message":{"id":"m3","source":{"provider":"deepseek-official","model":"deepseek-flash"},"content":[{"type":"text","text":"approved"}]},"usage":{"inputTokens":300,"outputTokens":400,"cacheReadTokens":12000,"cacheWriteTokens":0},"stream":[{"type":"reasoning-chunks","time0":1798713916200}]}}"#,
        ]
        .join("\n");
        std::fs::write(&f, format!("{lines}\n")).unwrap();
        let recs = parse_dsh_session(&f);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(recs.len(), 2, "omlx turn must be filtered out");
        assert_eq!(recs[0].request_id, "m1");
        assert_eq!(recs[0].project, "dsh-review");
        assert_eq!(recs[0].input_tokens, 9000, "dsh inputTokens is uncached");
        assert_eq!(recs[0].cache_read_tokens, 4000);
        assert_eq!(recs[0].output_tokens, 500);
        assert_eq!(recs[0].thinking_tokens, 2);
        assert!((recs[0].ttft().unwrap() - 1.0).abs() < 1e-6);
        assert!((recs[0].tps().unwrap() - 100.0).abs() < 1e-6);

        assert_eq!(recs[1].request_id, "m3");
        assert!((recs[1].ttft().unwrap() - 1.2).abs() < 1e-6);
        assert_eq!(recs[1].text_chars, 8);
    }
}
