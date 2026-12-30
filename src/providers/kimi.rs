use super::{file_modified_since, filter_recent_records, for_each_lossy_line, ProviderAdapter};
use crate::engine::TOOL_GAP_MAX_SEC;
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

pub struct KimiAdapter;

impl ProviderAdapter for KimiAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::Kimi
    }

    fn default_root(&self) -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".kimi-code").join("sessions"))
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
                    && e.file_name() == "wire.jsonl"
                    && file_modified_since(e.path(), min_mtime)
            })
            .map(|e| e.into_path())
            .collect();

        let use_cache = min_mtime.is_some();
        files
            .par_iter()
            .flat_map(|p| {
                let recs = super::cached_parse_file(p, use_cache, |fp| parse_wire(&root, fp));
                filter_recent_records(recs, min_mtime)
            })
            .collect()
    }
}

fn parse_wire(root: &Path, path: &Path) -> Vec<RequestRecord> {
    let path_str = path.to_string_lossy();
    let is_sub = !path_str.contains("/agents/main/") && !path_str.contains("\\agents\\main\\");
    let proj = path
        .strip_prefix(root)
        .ok()
        .and_then(|p| p.components().next())
        .and_then(|c| c.as_os_str().to_str())
        .map(|wd| {
            let b = wd.strip_prefix("wd_").unwrap_or(wd);
            b.rsplit_once('_')
                .map(|(head, _)| head)
                .unwrap_or(b)
                .to_string()
        })
        .unwrap_or_else(|| "?".to_string());
    let base_sid = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .find_map(|s| s.strip_prefix("session_"))
        .unwrap_or("?")
        .to_string();
    // Differentiate subagent wire timelines from parent session
    let agent_name = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("main");
    let sid = if is_sub {
        format!("{base_sid}:{agent_name}")
    } else {
        base_sid
    };

    let mut out: Vec<RequestRecord> = Vec::new();
    let mut step_start: Option<f64> = None;
    let mut step_think_tokens: u64 = 0;
    let mut step_text_chars: u64 = 0;
    let mut last_tool_res: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut cur_model = "?".to_string();
    let mut last_tools: Vec<String> = Vec::new();

    for_each_lossy_line(path, |line| {
        if !line.contains("\"time\"") {
            return;
        }
        let Ok(d) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(t_ms) = d.get("time").and_then(|v| v.as_f64()) else {
            return;
        };
        let ts = t_ms / 1000.0;
        match d.get("type").and_then(|v| v.as_str()) {
            Some("profile.bind") => {
                if let Some(m) = d.get("modelAlias").and_then(|v| v.as_str()) {
                    cur_model = m.to_string();
                }
            }
            Some("context.append_loop_event") => {
                let Some(ev) = d.get("event") else { return };
                match ev.get("type").and_then(|v| v.as_str()) {
                    Some("step.begin") => {
                        step_start = Some(ts);
                        step_think_tokens = 0;
                        step_text_chars = 0;
                    }
                    Some("tool.result") => last_tool_res = Some(ts),
                    Some("tool.call") => {
                        if let Some(n) = ev
                            .get("name")
                            .and_then(|v| v.as_str())
                            .or_else(|| ev.pointer("/call/name").and_then(|v| v.as_str()))
                        {
                            last_tools.push(n.to_string());
                        }
                    }
                    Some("content.part") => {
                        if let Some(part) = ev.get("part") {
                            match part.get("type").and_then(|v| v.as_str()) {
                                Some("think") => {
                                    let len = part
                                        .get("think")
                                        .or_else(|| part.get("text"))
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.chars().count() as u64)
                                        .unwrap_or(0);
                                    if step_start.is_some() {
                                        step_think_tokens += len / 4;
                                    } else if let Some(last) = out.last_mut() {
                                        last.thinking_tokens += len / 4;
                                    }
                                }
                                Some("text") => {
                                    let len = part
                                        .get("text")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.chars().count() as u64)
                                        .unwrap_or(0);
                                    if step_start.is_some() {
                                        step_text_chars += len;
                                    } else if let Some(last) = out.last_mut() {
                                        last.text_chars += len;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("usage.record") => {
                let s = step_start.take();
                let think_tok = std::mem::take(&mut step_think_tokens);
                let txt_ch = std::mem::take(&mut step_text_chars);
                let Some(s) = s.filter(|&s| ts > s) else {
                    return;
                };
                let Some(u) = d.get("usage") else { return };
                let out_tok = u.get("output").and_then(|v| v.as_u64()).unwrap_or(0);
                if out_tok == 0 {
                    return;
                }
                let pt = std::mem::take(&mut last_tools);
                let tr_opt = last_tool_res.take();
                let (mut tool_exec, mut harness) = (0.0, 0.0);
                if let Some(pe) = prev_end {
                    let gap = s - pe;
                    if (!pt.is_empty() || tr_opt.is_some()) && gap > 0.0 && gap <= TOOL_GAP_MAX_SEC
                    {
                        if let Some(tr) = tr_opt.filter(|&tr| tr >= pe && tr <= s) {
                            tool_exec = tr - pe;
                            harness = s - tr;
                        } else {
                            tool_exec = gap;
                        }
                    }
                }
                prev_end = Some(prev_end.map(|pe| pe.max(ts)).unwrap_or(ts));
                out.push(RequestRecord {
                    provider: ProviderId::Kimi,
                    start: s,
                    end: ts,
                    first_block: None,
                    output_tokens: out_tok,
                    input_tokens: u.get("inputOther").and_then(|v| v.as_u64()).unwrap_or(0),
                    cache_read_tokens: u
                        .get("inputCacheRead")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    cache_write_tokens: u
                        .get("inputCacheCreation")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    thinking_tokens: think_tok,
                    text_chars: txt_ch,
                    model: d
                        .get("model")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&cur_model)
                        .to_string(),
                    session_id: sid.clone(),
                    request_id: format!("kimi:{:.3}", s),
                    project: proj.clone(),
                    is_subagent: is_sub,
                    tool_exec_sec: tool_exec,
                    harness_sec: harness,
                    prev_tools: pt,
                });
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
    fn kimi_attaches_content_part_to_current_step_not_previous() {
        let dir = std::env::temp_dir().join(format!("tokpulse-km-{}", std::process::id()));
        let wdir = dir
            .join("wd_demo_1234")
            .join("session_abc999")
            .join("agents")
            .join("main");
        let _ = std::fs::create_dir_all(&wdir);
        let f = wdir.join("wire.jsonl");
        let lines = [
            r#"{"time":1797501600000,"type":"profile.bind","modelAlias":"kimi-code/k3.1-pro"}"#,
            r#"{"time":1797501601000,"type":"context.append_loop_event","event":{"type":"step.begin"}}"#,
            r#"{"time":1797501602000,"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"think","think":"deep reasoning here!"}}}"#,
            r#"{"time":1797501603000,"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"text","text":"Final answer"}}}"#,
            r#"{"time":1797501605000,"type":"usage.record","usage":{"output":200,"inputOther":1000,"inputCacheRead":500}}"#,
        ]
        .join("\n");
        std::fs::write(&f, format!("{lines}\n")).unwrap();
        let recs = parse_wire(&dir, &f);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].text_chars, 12);
        assert!(recs[0].thinking_tokens > 0);
        assert_eq!(recs[0].session_id, "abc999");
    }
}
