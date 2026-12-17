use super::{file_modified_since, ProviderAdapter};
use crate::engine::IDLE_GAP_SEC;
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};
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

        files
            .par_iter()
            .flat_map(|p| parse_wire(&root, p))
            .collect()
    }
}

fn parse_wire(root: &Path, path: &Path) -> Vec<RequestRecord> {
    let Ok(f) = File::open(path) else {
        return vec![];
    };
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
    let sid = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .find_map(|s| s.strip_prefix("session_"))
        .map(|s| s.chars().take(8).collect::<String>())
        .unwrap_or_else(|| "?".to_string());

    let mut out: Vec<RequestRecord> = Vec::new();
    let mut step_start: Option<f64> = None;
    let mut last_tool_res: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut cur_model = "?".to_string();
    let mut last_tools: Vec<String> = Vec::new();

    for line in BufReader::new(f).lines().map_while(Result::ok) {
        if !line.contains("\"time\"") {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(t_ms) = d.get("time").and_then(|v| v.as_f64()) else {
            continue;
        };
        let ts = t_ms / 1000.0;
        match d.get("type").and_then(|v| v.as_str()) {
            Some("profile.bind") => {
                if let Some(m) = d.get("modelAlias").and_then(|v| v.as_str()) {
                    cur_model = m.to_string();
                }
            }
            Some("context.append_loop_event") => {
                let Some(ev) = d.get("event") else { continue };
                match ev.get("type").and_then(|v| v.as_str()) {
                    Some("step.begin") => step_start = Some(ts),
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
                        if let Some(last) = out.last_mut() {
                            if let Some(part) = ev.get("part") {
                                match part.get("type").and_then(|v| v.as_str()) {
                                    Some("think") => {
                                        let len = part
                                            .get("think")
                                            .or_else(|| part.get("text"))
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.len() as u64)
                                            .unwrap_or(0);
                                        last.thinking_tokens += len / 4;
                                    }
                                    Some("text") => {
                                        last.text_chars += part
                                            .get("text")
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.len() as u64)
                                            .unwrap_or(0);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("usage.record") => {
                let s = step_start.take();
                let Some(s) = s.filter(|&s| ts > s) else {
                    continue;
                };
                let Some(u) = d.get("usage") else { continue };
                let out_tok = u.get("output").and_then(|v| v.as_u64()).unwrap_or(0);
                if out_tok == 0 {
                    continue;
                }
                let (mut tool_exec, mut harness) = (0.0, 0.0);
                if let Some(pe) = prev_end {
                    let gap = s - pe;
                    if gap > 0.0 && gap <= IDLE_GAP_SEC {
                        if let Some(tr) = last_tool_res.filter(|&tr| tr >= pe && tr <= s) {
                            tool_exec = tr - pe;
                            harness = s - tr;
                        } else {
                            tool_exec = gap;
                        }
                    }
                }
                prev_end = Some(prev_end.map(|pe| pe.max(ts)).unwrap_or(ts));
                let pt = std::mem::take(&mut last_tools);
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
                    thinking_tokens: 0,
                    text_chars: 0,
                    model: d
                        .get("model")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&cur_model)
                        .to_string(),
                    session_id: sid.clone(),
                    project: proj.clone(),
                    is_subagent: is_sub,
                    tool_exec_sec: tool_exec,
                    harness_sec: harness,
                    prev_tools: pt,
                });
            }
            _ => {}
        }
    }
    out
}
