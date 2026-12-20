use super::{file_modified_since, iso_ts, read_lossy_lines, ProviderAdapter};
use crate::engine::TOOL_GAP_MAX_SEC;
use crate::model::{ProviderId, RequestRecord};
use rayon::prelude::*;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

pub struct ClaudeAdapter;

impl ProviderAdapter for ClaudeAdapter {
    fn id(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn default_root(&self) -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".claude").join("projects"))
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

        files
            .par_iter()
            .flat_map(|p| super::cached_parse_file(p, |fp| parse_file(&root, fp)))
            .collect()
    }
}

fn project_of(root: &Path, path: &Path) -> String {
    let rel = path
        .strip_prefix(root)
        .ok()
        .and_then(|p| p.components().next())
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("?");
    let mut s = rel.to_string();
    for pfx in ["-Users-", "-home-"] {
        if let Some(rest) = s.strip_prefix(pfx) {
            if let Some((_, tail)) = rest.split_once('-') {
                s = tail.to_string();
            }
        }
    }
    // Windows Claude Code encodes `C:\Users\alice\Work\repo` as `C--Users-alice-Work-repo`
    if let Some(idx) = s.find("--Users-") {
        if idx == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
            let rest = &s[idx + "--Users-".len()..];
            if let Some((_, tail)) = rest.split_once('-') {
                s = tail.to_string();
            }
        }
    }
    let clean = s
        .replace("--claude-worktrees-", " ⎇ ")
        .trim_matches('-')
        .to_string();
    // Keep only the last path-like segment if worktree marker isn't present
    if let Some((_, last)) = clean.rsplit_once('-') {
        if !clean.contains(" ⎇ ") && last.len() >= 3 {
            return last.to_string();
        }
    }
    clean
}

fn parse_file(root: &Path, path: &Path) -> Vec<RequestRecord> {
    let lines = read_lossy_lines(path);
    if lines.is_empty() {
        return vec![];
    }
    let is_sub = path.to_string_lossy().contains("subagents");
    let sid = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("?")
        .to_string();
    let proj = project_of(root, path);

    let mut reqs: HashMap<String, RequestRecord> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut start_api: Option<f64> = None;
    let mut start_user: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut last_tools: Vec<String> = Vec::new();

    for line in lines {
        if !line.contains("\"timestamp\"") {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(kind) = d.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(t) = d.get("timestamp").and_then(|v| v.as_str()).and_then(iso_ts) else {
            continue;
        };

        if kind != "assistant" {
            if d.get("isMeta").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            if kind == "api-request" {
                start_api = Some(t);
            } else if kind == "user" {
                start_user = Some(match start_user {
                    Some(prev) => prev.max(t),
                    None => t,
                });
            }
            continue;
        }

        let Some(msg) = d.get("message") else {
            continue;
        };
        let model = msg.get("model").and_then(|v| v.as_str()).unwrap_or("?");
        if model == "<synthetic>" {
            continue;
        }
        let Some(u) = msg.get("usage") else { continue };
        let Some(out_tok) = u.get("output_tokens").and_then(|v| v.as_u64()) else {
            continue;
        };
        let rid = d
            .get("requestId")
            .and_then(|v| v.as_str())
            .or_else(|| msg.get("id").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        if rid.is_empty() {
            continue;
        }

        let think = u
            .pointer("/output_tokens_details/thinking_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let mut text_chars = 0u64;
        let mut tools_here = Vec::new();
        if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
            for c in arr {
                match c.get("type").and_then(|v| v.as_str()) {
                    Some("text") => {
                        text_chars += c
                            .get("text")
                            .and_then(|v| v.as_str())
                            .map(|s| s.chars().count() as u64)
                            .unwrap_or(0)
                    }
                    Some("tool_use") => {
                        if let Some(n) = c.get("name").and_then(|v| v.as_str()) {
                            tools_here.push(n.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Some(r) = reqs.get_mut(&rid) {
            let prev_r_end = r.end;
            r.end = r.end.max(t);
            // Only set first_block once a second distinct block arrives (single-block
            // responses have no separate first-token boundary).
            if r.first_block.is_none() && (t - prev_r_end).abs() > 1e-4 {
                r.first_block = Some(prev_r_end.min(t));
            } else if let Some(fb) = r.first_block {
                r.first_block = Some(fb.min(t));
            }
            r.output_tokens = r.output_tokens.max(out_tok);
            r.thinking_tokens = r.thinking_tokens.max(think);
            r.text_chars += text_chars;
            if !tools_here.is_empty() {
                last_tools.extend(tools_here);
            }
            prev_end = Some(prev_end.map(|pe| pe.max(r.end)).unwrap_or(r.end));
        } else {
            let start = match (
                start_api.filter(|&s| s <= t),
                start_user.filter(|&s| s <= t),
                prev_end.filter(|&s| s <= t),
            ) {
                (Some(sa), _, _) => sa,
                (None, Some(su), _) => su,
                (None, None, Some(pe)) => pe,
                _ => continue,
            };
            let prev_tools = std::mem::take(&mut last_tools);
            let (mut tool_exec, mut harness) = (0.0, 0.0);
            if let Some(pe) = prev_end {
                let gap = start - pe;
                // Only attribute gaps to tools/harness when previous reply actually called tools.
                if !prev_tools.is_empty() && gap > 0.0 && gap <= TOOL_GAP_MAX_SEC {
                    if let Some(su) = start_user.filter(|&u| u >= pe && u <= start) {
                        tool_exec = su - pe;
                        harness = start - su;
                    } else {
                        tool_exec = gap;
                    }
                }
            }
            last_tools = tools_here;
            start_api = None;
            start_user = None;

            let rec = RequestRecord {
                provider: ProviderId::Claude,
                start,
                end: t,
                first_block: None,
                output_tokens: out_tok,
                input_tokens: u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
                cache_read_tokens: u
                    .get("cache_read_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                cache_write_tokens: u
                    .get("cache_creation_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                thinking_tokens: think,
                text_chars,
                model: model.to_string(),
                session_id: sid.clone(),
                request_id: rid.clone(),
                project: proj.clone(),
                is_subagent: is_sub,
                tool_exec_sec: tool_exec,
                harness_sec: harness,
                prev_tools,
            };
            prev_end = Some(prev_end.map(|pe| pe.max(rec.end)).unwrap_or(rec.end));
            reqs.insert(rid.clone(), rec);
            order.push(rid);
        }
    }

    order
        .into_iter()
        .filter_map(|id| reqs.remove(&id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_single_block_has_no_ttft_and_multi_block_preserves_request_id() {
        let dir = std::env::temp_dir().join(format!("tokpulse-cl-{}", std::process::id()));
        let proj = dir.join("-Users-alice-myrepo");
        let _ = std::fs::create_dir_all(&proj);
        let f = proj.join("session-full-uuid-1234.jsonl");
        let lines = [
            r#"{"type":"api-request","timestamp":"2026-12-17T10:00:00.000Z"}"#,
            r#"{"type":"assistant","requestId":"req_single","timestamp":"2026-12-17T10:00:05.000Z","message":{"model":"claude-opus-5-5","usage":{"output_tokens":300,"input_tokens":1000},"content":[{"type":"text","text":"hello 世界"}]}}"#,
            r#"{"type":"api-request","timestamp":"2026-12-17T10:00:10.000Z"}"#,
            r#"{"type":"assistant","requestId":"req_multi","timestamp":"2026-12-17T10:00:12.000Z","message":{"model":"claude-opus-5-5","usage":{"output_tokens":100,"input_tokens":1000},"content":[{"type":"text","text":"part1"}]}}"#,
            r#"{"type":"assistant","requestId":"req_multi","timestamp":"2026-12-17T10:00:16.000Z","message":{"model":"claude-opus-5-5","usage":{"output_tokens":500,"input_tokens":1000},"content":[{"type":"text","text":"part2"}]}}"#,
        ]
        .join("\n");
        std::fs::write(&f, format!("{lines}\n")).unwrap();
        let recs = parse_file(&dir, &f);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].request_id, "req_single");
        assert_eq!(recs[0].session_id, "session-full-uuid-1234");
        assert!(
            recs[0].first_block.is_none(),
            "single-block must not set TTFT=dur"
        );
        assert_eq!(recs[0].text_chars, 8, "UTF-8 chars not bytes");
        assert_eq!(recs[1].request_id, "req_multi");
        assert_eq!(recs[1].output_tokens, 500);
        assert!(recs[1].first_block.is_some());
    }

    #[test]
    fn claude_project_of_strips_unix_and_windows_user_prefixes() {
        let root = Path::new("/tmp/projects");
        assert_eq!(
            project_of(
                root,
                &root.join("C--Users-alice-Work-tokpulse").join("s.jsonl")
            ),
            "tokpulse"
        );
        assert_eq!(
            project_of(
                root,
                &root
                    .join("C--Users-alice-Work-tokpulse--claude-worktrees-win10")
                    .join("s.jsonl")
            ),
            "Work-tokpulse ⎇ win10"
        );
    }
}
