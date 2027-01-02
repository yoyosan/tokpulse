use rayon::prelude::*;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Warn when a single agent's raw local log directory exceeds 5 GiB.
pub const LOG_BLOAT_WARN_BYTES: u64 = 5 * 1024 * 1024 * 1024;

const MCP_WARN_THRESHOLD: usize = 6;
const HOOK_HANDLER_WARN_THRESHOLD: usize = 8;
const HOT_TOOL_HOOK_WARN_THRESHOLD: usize = 4;
const PLUGIN_WARN_THRESHOLD: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warn,
}

impl CheckStatus {
    fn label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "[ok]  ",
            CheckStatus::Warn => "[warn]",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HygieneFinding {
    pub agent: &'static str,
    pub status: CheckStatus,
    pub summary: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LogSizeEntry {
    pub agent: &'static str,
    pub path_label: &'static str,
    pub bytes: u64,
    pub files: u64,
    pub bloated: bool,
}

#[derive(Debug, Clone)]
pub struct HygieneReport {
    pub telemetry: Vec<HygieneFinding>,
    pub overhead: Vec<HygieneFinding>,
    pub log_sizes: Vec<LogSizeEntry>,
    pub total_log_bytes: u64,
}

/// Run the read-only telemetry opt-out, harness overhead, and log-bloat audit
/// against the current user's home directory and process environment.
pub fn run_audit() -> HygieneReport {
    let Some(home) = dirs::home_dir() else {
        return HygieneReport {
            telemetry: Vec::new(),
            overhead: Vec::new(),
            log_sizes: Vec::new(),
            total_log_bytes: 0,
        };
    };
    let data_local = dirs::data_local_dir();
    run_audit_with(
        &home,
        data_local.as_deref(),
        &|k| std::env::var(k).ok(),
        LOG_BLOAT_WARN_BYTES,
    )
}

/// Pure, testable entrypoint accepting explicit home directory, optional local
/// data directory, environment lookup closure, and log-bloat warning threshold.
pub fn run_audit_with(
    home: &Path,
    data_local: Option<&Path>,
    env_get: &dyn Fn(&str) -> Option<String>,
    log_warn_bytes: u64,
) -> HygieneReport {
    let mut telemetry = Vec::new();
    if let Some(f) = audit_claude_telemetry(home, env_get) {
        telemetry.push(f);
    }
    if let Some(f) = audit_codex_telemetry(home) {
        telemetry.push(f);
    }
    if let Some(f) = audit_kimi_telemetry(home) {
        telemetry.push(f);
    }

    let mut overhead = Vec::new();
    if let Some(f) = audit_claude_overhead(home) {
        overhead.push(f);
    }
    if let Some(f) = audit_codex_overhead(home) {
        overhead.push(f);
    }
    if let Some(f) = audit_opencode_overhead(home) {
        overhead.push(f);
    }

    let log_sizes = measure_log_sizes(home, data_local, log_warn_bytes);
    let total_log_bytes = log_sizes.iter().map(|e| e.bytes).sum();

    HygieneReport {
        telemetry,
        overhead,
        log_sizes,
        total_log_bytes,
    }
}

/// Print the hygiene audit report in compact, ASCII-safe format matching `tokpulse doctor`.
pub fn print_report(report: &HygieneReport) {
    println!("Telemetry Opt-Out Audit (read-only, offline)");
    if report.telemetry.is_empty() {
        println!("  (no supported agent configs found)");
    } else {
        for f in &report.telemetry {
            println!("  {} {:22} {}", f.status.label(), f.agent, f.summary);
            if let Some(hint) = &f.hint {
                println!("         -> {hint}");
            }
        }
    }

    println!("\nHarness Overhead (read-only, offline)");
    if report.overhead.is_empty() {
        println!("  (no supported agent configs found)");
    } else {
        for f in &report.overhead {
            println!("  {} {:22} {}", f.status.label(), f.agent, f.summary);
            if let Some(hint) = &f.hint {
                println!("         -> {hint}");
            }
        }
    }

    println!(
        "\nLocal Agent Log Storage (total: {})",
        fmt_bytes(report.total_log_bytes)
    );
    if report.log_sizes.is_empty() {
        println!("  (no local agent log directories found)");
    } else {
        let mut any_bloated = false;
        for entry in &report.log_sizes {
            let status = if entry.bloated {
                any_bloated = true;
                CheckStatus::Warn
            } else {
                CheckStatus::Ok
            };
            println!(
                "  {} {:22} {:>10}  ({:>6} files)  {}",
                status.label(),
                entry.agent,
                fmt_bytes(entry.bytes),
                entry.files,
                entry.path_label
            );
        }
        if any_bloated {
            println!(
                "         -> Logs above 5.0 GiB slow down agent startups & full scans. TokPulse keeps historical metrics in ~/.tokpulse/history.db, so archiving/pruning old raw logs is safe."
            );
        }
    }
}

/// Format byte counts using unambiguous binary units (`GiB`, `MiB`, `KiB`, `B`).
pub fn fmt_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn is_truthy_env(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn check_flag(
    env_obj: Option<&Map<String, Value>>,
    env_get: &dyn Fn(&str) -> Option<String>,
    key: &str,
) -> bool {
    if let Some(val) = env_get(key) {
        if is_truthy_env(&val) {
            return true;
        }
    }
    if let Some(v) = env_obj.and_then(|o| o.get(key)) {
        return match v {
            Value::String(s) => is_truthy_env(s),
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_u64() == Some(1),
            _ => false,
        };
    }
    false
}

fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    let raw = std::fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    match val {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn audit_claude_telemetry(
    home: &Path,
    env_get: &dyn Fn(&str) -> Option<String>,
) -> Option<HygieneFinding> {
    if !home.join(".claude").exists() && !home.join(".claude.json").exists() {
        return None;
    }
    let settings = read_json_object(&home.join(".claude").join("settings.json"));
    let env_obj = settings.as_ref().and_then(|s| s.get("env")?.as_object());

    let no_nonessential = check_flag(env_obj, env_get, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC");
    let no_telemetry = check_flag(env_obj, env_get, "DISABLE_TELEMETRY");
    let no_errors = check_flag(env_obj, env_get, "DISABLE_ERROR_REPORTING");

    let (status, summary, hint) = if no_nonessential {
        (
            CheckStatus::Ok,
            "telemetry & non-essential traffic disabled (CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC)"
                .to_string(),
            None,
        )
    } else if no_telemetry && no_errors {
        (
            CheckStatus::Ok,
            "telemetry & error reporting disabled (DISABLE_TELEMETRY, DISABLE_ERROR_REPORTING)"
                .to_string(),
            None,
        )
    } else if no_telemetry {
        (
            CheckStatus::Ok,
            "telemetry disabled (DISABLE_TELEMETRY); error reporting still default".to_string(),
            Some(
                "Optional: also set DISABLE_ERROR_REPORTING=1 or CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 in ~/.claude/settings.json \"env\""
                    .to_string(),
            ),
        )
    } else {
        (
            CheckStatus::Warn,
            "telemetry enabled by default".to_string(),
            Some(
                "Add \"DISABLE_TELEMETRY\": \"1\" (or \"CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC\": \"1\") to ~/.claude/settings.json \"env\""
                    .to_string(),
            ),
        )
    };

    Some(HygieneFinding {
        agent: "Claude Code",
        status,
        summary,
        hint,
    })
}

fn audit_codex_telemetry(home: &Path) -> Option<HygieneFinding> {
    if !home.join(".codex").exists() {
        return None;
    }
    let src = std::fs::read_to_string(home.join(".codex").join("config.toml")).unwrap_or_default();
    let (status, summary, hint) = match parse_codex_analytics_enabled(&src) {
        Some(false) => (
            CheckStatus::Ok,
            "analytics disabled ([analytics] enabled = false)".to_string(),
            None,
        ),
        Some(true) => (
            CheckStatus::Warn,
            "analytics explicitly enabled ([analytics] enabled = true)".to_string(),
            Some("Set [analytics] enabled = false in ~/.codex/config.toml".to_string()),
        ),
        None => (
            CheckStatus::Warn,
            "analytics enabled by default ([analytics] unset)".to_string(),
            Some("Add [analytics] with enabled = false to ~/.codex/config.toml".to_string()),
        ),
    };
    Some(HygieneFinding {
        agent: "Codex / ChatGPT",
        status,
        summary,
        hint,
    })
}

fn audit_kimi_telemetry(home: &Path) -> Option<HygieneFinding> {
    if !home.join(".kimi-code").exists() {
        return None;
    }
    let src =
        std::fs::read_to_string(home.join(".kimi-code").join("config.toml")).unwrap_or_default();
    let (status, summary, hint) = match parse_kimi_telemetry_enabled(&src) {
        Some(false) => (
            CheckStatus::Ok,
            "telemetry disabled (telemetry = false)".to_string(),
            None,
        ),
        Some(true) => (
            CheckStatus::Warn,
            "telemetry enabled (telemetry = true)".to_string(),
            Some("Set telemetry = false at top-level of ~/.kimi-code/config.toml".to_string()),
        ),
        None => (
            CheckStatus::Warn,
            "telemetry not explicitly disabled".to_string(),
            Some("Add telemetry = false at top-level of ~/.kimi-code/config.toml".to_string()),
        ),
    };
    Some(HygieneFinding {
        agent: "Kimi Code",
        status,
        summary,
        hint,
    })
}

fn is_mcp_entry_enabled(val: &Value) -> bool {
    match val {
        Value::Object(obj) => {
            if obj.get("disabled").and_then(|v| v.as_bool()) == Some(true) {
                return false;
            }
            if obj.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                return false;
            }
            true
        }
        _ => true,
    }
}

fn collect_enabled_mcp_names(obj: Option<&Map<String, Value>>, out: &mut HashSet<String>) {
    let Some(map) = obj else {
        return;
    };
    for (name, val) in map {
        if is_mcp_entry_enabled(val) {
            out.insert(name.clone());
        }
    }
}

fn audit_claude_overhead(home: &Path) -> Option<HygieneFinding> {
    let settings_path = home.join(".claude").join("settings.json");
    let state_path = home.join(".claude.json");
    if !settings_path.is_file() && !state_path.is_file() {
        return None;
    }

    let settings = read_json_object(&settings_path);
    let state = read_json_object(&state_path);

    let mut global_mcps = HashSet::new();
    if let Some(s) = &settings {
        collect_enabled_mcp_names(
            s.get("mcpServers").and_then(|v| v.as_object()),
            &mut global_mcps,
        );
    }
    if let Some(st) = &state {
        collect_enabled_mcp_names(
            st.get("mcpServers").and_then(|v| v.as_object()),
            &mut global_mcps,
        );
    }

    let mut project_mcps = 0usize;
    if let Some(projects) = state
        .as_ref()
        .and_then(|st| st.get("projects")?.as_object())
    {
        for pval in projects.values() {
            if let Some(pmcps) = pval.get("mcpServers").and_then(|v| v.as_object()) {
                project_mcps += pmcps.values().filter(|v| is_mcp_entry_enabled(v)).count();
            }
        }
    }

    let mut event_count = 0usize;
    let mut total_handlers = 0usize;
    let mut hot_tool_handlers = 0usize;
    if let Some(hooks) = settings.as_ref().and_then(|s| s.get("hooks")?.as_object()) {
        event_count = hooks.len();
        for (event_name, val) in hooks {
            let mut ev_handlers = 0usize;
            if let Some(arr) = val.as_array() {
                for item in arr {
                    if let Some(inner) = item.get("hooks").and_then(|h| h.as_array()) {
                        ev_handlers += inner.len();
                    } else {
                        ev_handlers += 1;
                    }
                }
            }
            total_handlers += ev_handlers;
            if matches!(event_name.as_str(), "PreToolUse" | "PostToolUse") {
                hot_tool_handlers += ev_handlers;
            }
        }
    }

    let enabled_plugins = settings
        .as_ref()
        .and_then(|s| s.get("enabledPlugins")?.as_object())
        .map(|m| m.values().filter(|v| v.as_bool() == Some(true)).count())
        .unwrap_or(0);

    let global_mcp_count = global_mcps.len();
    let warn = global_mcp_count >= MCP_WARN_THRESHOLD
        || total_handlers >= HOOK_HANDLER_WARN_THRESHOLD
        || hot_tool_handlers >= HOT_TOOL_HOOK_WARN_THRESHOLD
        || enabled_plugins >= PLUGIN_WARN_THRESHOLD;

    let mcp_part = if project_mcps > 0 {
        format!("{global_mcp_count} global MCP (+{project_mcps} project)")
    } else {
        format!("{global_mcp_count} global MCP")
    };
    let hook_part = if hot_tool_handlers > 0 {
        format!(
            "{total_handlers} hooks ({event_count} events; {hot_tool_handlers} Pre/PostToolUse)"
        )
    } else {
        format!("{total_handlers} hooks ({event_count} events)")
    };
    let summary = format!("{mcp_part} · {hook_part} · {enabled_plugins} plugins");

    let (status, hint) = if warn {
        (
            CheckStatus::Warn,
            Some(
                "Extra MCP schemas inflate prompt/TTFT; Pre/PostToolUse hooks add latency to every tool call. Prune unused entries in ~/.claude/settings.json or ~/.claude.json"
                    .to_string(),
            ),
        )
    } else {
        (CheckStatus::Ok, None)
    };

    Some(HygieneFinding {
        agent: "Claude Code",
        status,
        summary,
        hint,
    })
}

fn audit_codex_overhead(home: &Path) -> Option<HygieneFinding> {
    let cfg_path = home.join(".codex").join("config.toml");
    if !cfg_path.is_file() {
        return None;
    }
    let src = std::fs::read_to_string(&cfg_path).unwrap_or_default();
    let (active_mcps, enabled_plugins) = parse_codex_overhead(&src);
    let warn = active_mcps >= MCP_WARN_THRESHOLD || enabled_plugins >= PLUGIN_WARN_THRESHOLD;
    let (status, hint) = if warn {
        (
            CheckStatus::Warn,
            Some(
                "High plugin/MCP counts inflate system prompt size & tool startup overhead. Disable unused entries in ~/.codex/config.toml"
                    .to_string(),
            ),
        )
    } else {
        (CheckStatus::Ok, None)
    };
    Some(HygieneFinding {
        agent: "Codex / ChatGPT",
        status,
        summary: format!("{active_mcps} active MCP · {enabled_plugins} enabled plugins"),
        hint,
    })
}

fn audit_opencode_overhead(home: &Path) -> Option<HygieneFinding> {
    let dir = home.join(".config").join("opencode");
    let cfg_path = dir.join("opencode.json");
    let mcp_path = dir.join("mcp.json");
    if !cfg_path.is_file() && !mcp_path.is_file() {
        return None;
    }

    let cfg = read_json_object(&cfg_path);
    let mcp_file = read_json_object(&mcp_path);

    let mut mcps = HashSet::new();
    for src in [cfg.as_ref(), mcp_file.as_ref()].into_iter().flatten() {
        collect_enabled_mcp_names(src.get("mcp").and_then(|v| v.as_object()), &mut mcps);
        collect_enabled_mcp_names(src.get("mcpServers").and_then(|v| v.as_object()), &mut mcps);
    }

    let plugins = cfg
        .as_ref()
        .and_then(|o| o.get("plugin")?.as_array())
        .map(|a| a.len())
        .unwrap_or(0);

    let active_mcps = mcps.len();
    let warn = active_mcps >= MCP_WARN_THRESHOLD || plugins >= PLUGIN_WARN_THRESHOLD;
    let (status, hint) = if warn {
        (
            CheckStatus::Warn,
            Some(
                "Disable unused MCP servers or plugins in ~/.config/opencode/opencode.json to reduce prompt/TTFT overhead"
                    .to_string(),
            ),
        )
    } else {
        (CheckStatus::Ok, None)
    };

    Some(HygieneFinding {
        agent: "OpenCode",
        status,
        summary: format!("{active_mcps} active MCP · {plugins} plugins"),
        hint,
    })
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn parse_toml_section_header(trimmed: &str) -> Option<&str> {
    if trimmed.starts_with("[[") || !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return None;
    }
    Some(trimmed[1..trimmed.len() - 1].trim())
}

fn parse_toml_bool(val: &str) -> Option<bool> {
    match val.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn split_toml_key_value(trimmed: &str) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in trimmed.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '=' => return Some((trimmed[..idx].trim(), trimmed[idx + 1..].trim())),
                _ => {}
            }
        }
    }
    None
}

fn split_toml_table_segment(rest: &str) -> Option<(String, bool)> {
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if let Some(after_open) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut escaped = false;
        for (idx, ch) in after_open.char_indices() {
            if escaped {
                out.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                let tail = after_open[idx + 1..].trim();
                return Some((out, tail.starts_with('.')));
            } else {
                out.push(ch);
            }
        }
        None
    } else if let Some(after_open) = rest.strip_prefix('\'') {
        let close = after_open.find('\'')?;
        let name = after_open[..close].to_string();
        let tail = after_open[close + 1..].trim();
        Some((name, tail.starts_with('.')))
    } else if let Some((head, _)) = rest.split_once('.') {
        Some((head.trim().to_string(), true))
    } else {
        Some((rest.to_string(), false))
    }
}

/// Returns `Some(false)` when explicitly disabled, `Some(true)` when explicitly
/// enabled, or `None` when `[analytics] enabled` is unset.
fn parse_codex_analytics_enabled(toml_src: &str) -> Option<bool> {
    let mut section = "";
    let mut result = None;
    for raw_line in toml_src.lines() {
        let trimmed = strip_toml_comment(raw_line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(hdr) = parse_toml_section_header(trimmed) {
            section = hdr;
            continue;
        }
        let Some((key, val)) = split_toml_key_value(trimmed) else {
            continue;
        };
        if (section == "analytics" && key == "enabled")
            || (section.is_empty() && key == "analytics.enabled")
        {
            if let Some(b) = parse_toml_bool(val) {
                result = Some(b);
            }
        }
    }
    result
}

/// Returns `Some(false)` when top-level `telemetry = false`, `Some(true)` when
/// `telemetry = true`, or `None` when unset.
fn parse_kimi_telemetry_enabled(toml_src: &str) -> Option<bool> {
    let mut section = "";
    let mut result = None;
    for raw_line in toml_src.lines() {
        let trimmed = strip_toml_comment(raw_line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(hdr) = parse_toml_section_header(trimmed) {
            section = hdr;
            continue;
        }
        if !section.is_empty() {
            continue;
        }
        if let Some((key, val)) = split_toml_key_value(trimmed) {
            if key == "telemetry" {
                if let Some(b) = parse_toml_bool(val) {
                    result = Some(b);
                }
            }
        }
    }
    result
}

/// Counts `(active_mcp_servers, enabled_plugins)` in `~/.codex/config.toml`,
/// deduplicating MCP subtables (`.env`, `.tools.*`) and excluding `enabled = false`.
fn parse_codex_overhead(toml_src: &str) -> (usize, usize) {
    let mut section = "";
    let mut mcps: HashMap<String, bool> = HashMap::new();
    let mut plugins: HashMap<String, bool> = HashMap::new();

    for raw_line in toml_src.lines() {
        let trimmed = strip_toml_comment(raw_line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(hdr) = parse_toml_section_header(trimmed) {
            section = hdr;
            if let Some(rest) = hdr.strip_prefix("mcp_servers.") {
                if let Some((name, _)) = split_toml_table_segment(rest) {
                    mcps.entry(name).or_insert(true);
                }
            } else if let Some(rest) = hdr.strip_prefix("plugins.") {
                if let Some((name, has_sub)) = split_toml_table_segment(rest) {
                    if !has_sub {
                        plugins.entry(name).or_insert(false);
                    }
                }
            }
            continue;
        }
        let Some((key, val)) = split_toml_key_value(trimmed) else {
            continue;
        };
        if key != "enabled" {
            continue;
        }
        let Some(b) = parse_toml_bool(val) else {
            continue;
        };
        if let Some(rest) = section.strip_prefix("mcp_servers.") {
            if let Some((name, has_sub)) = split_toml_table_segment(rest) {
                if !has_sub {
                    mcps.insert(name, b);
                }
            }
        } else if let Some(rest) = section.strip_prefix("plugins.") {
            if let Some((name, has_sub)) = split_toml_table_segment(rest) {
                if !has_sub {
                    plugins.insert(name, b);
                }
            }
        }
    }

    let active_mcps = mcps.values().filter(|&&e| e).count();
    let enabled_plugins = plugins.values().filter(|&&e| e).count();
    (active_mcps, enabled_plugins)
}

fn dir_size_bytes(roots: &[PathBuf]) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    for root in roots {
        if !root.exists() {
            continue;
        }
        if root.is_file() {
            bytes += std::fs::metadata(root).map(|m| m.len()).unwrap_or(0);
            files += 1;
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some("node_modules" | ".git" | "venv" | ".venv")
                )
            })
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                files += 1;
            }
        }
    }
    (bytes, files)
}

fn measure_log_sizes(home: &Path, data_local: Option<&Path>, warn_bytes: u64) -> Vec<LogSizeEntry> {
    let gemini_brain = home.join(".gemini").join("antigravity").join("brain");
    let gemini_convs = home
        .join(".gemini")
        .join("antigravity")
        .join("conversations");
    let (gemini_label, gemini_roots) = match (gemini_brain.exists(), gemini_convs.exists()) {
        (true, true) => (
            "~/.gemini/antigravity/{brain,conversations}",
            vec![gemini_brain, gemini_convs],
        ),
        (true, false) => ("~/.gemini/antigravity/brain", vec![gemini_brain]),
        (false, true) => ("~/.gemini/antigravity/conversations", vec![gemini_convs]),
        (false, false) => ("~/.gemini/antigravity/{brain,conversations}", vec![]),
    };

    let dsh_sessions = home.join(".dsh").join("sessions");
    let deepseek_legacy = home.join(".deepseek");
    let (deepseek_label, deepseek_roots) = match (dsh_sessions.exists(), deepseek_legacy.exists()) {
        (true, true) => (
            "~/.dsh/sessions, ~/.deepseek",
            vec![dsh_sessions, deepseek_legacy],
        ),
        (true, false) => ("~/.dsh/sessions", vec![dsh_sessions]),
        (false, true) => ("~/.deepseek", vec![deepseek_legacy]),
        (false, false) => ("~/.dsh/sessions", vec![]),
    };

    let opencode_xdg = home.join(".local").join("share").join("opencode");
    let opencode_roots = if opencode_xdg.exists() {
        vec![opencode_xdg]
    } else if let Some(alt) = data_local
        .map(|d| d.join("opencode"))
        .filter(|p| p != &opencode_xdg && p.exists())
    {
        vec![alt]
    } else {
        vec![]
    };

    let targets: Vec<(&'static str, &'static str, Vec<PathBuf>)> = vec![
        (
            "Claude Code",
            "~/.claude/projects",
            vec![home.join(".claude").join("projects")],
        ),
        ("Gemini (Antigravity)", gemini_label, gemini_roots),
        (
            "Codex / ChatGPT",
            "~/.codex/sessions",
            vec![home.join(".codex").join("sessions")],
        ),
        ("DeepSeek", deepseek_label, deepseek_roots),
        (
            "Kimi Code",
            "~/.kimi-code/sessions",
            vec![home.join(".kimi-code").join("sessions")],
        ),
        (
            "ZCode / GLM",
            "~/.zcode/cli/rollout",
            vec![home.join(".zcode").join("cli").join("rollout")],
        ),
        ("OpenCode", "~/.local/share/opencode", opencode_roots),
    ];

    let mut entries: Vec<LogSizeEntry> = targets
        .into_par_iter()
        .filter_map(|(agent, label, roots)| {
            let existing: Vec<PathBuf> = roots.into_iter().filter(|p| p.exists()).collect();
            if existing.is_empty() {
                return None;
            }
            let (bytes, files) = dir_size_bytes(&existing);
            Some(LogSizeEntry {
                agent,
                path_label: label,
                bytes,
                files,
                bloated: bytes >= warn_bytes,
            })
        })
        .collect();

    entries.sort_by_key(|a| std::cmp::Reverse(a.bytes));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempHome(PathBuf);

    impl TempHome {
        fn new(prefix: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let dir = std::env::temp_dir().join(format!("tokpulse_hygiene_{prefix}_{pid}_{id}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, contents: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, contents).unwrap();
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn claude_telemetry_default_warns_and_settings_or_env_opts_out() {
        let h = TempHome::new("claude_tel");
        h.write(".claude/settings.json", "{}");
        let empty_env = |_: &str| None;

        // Default unset -> Warn
        let f = audit_claude_telemetry(&h.0, &empty_env).unwrap();
        assert_eq!(f.status, CheckStatus::Warn);

        // Explicitly disabled in settings as "0" -> still Warn
        h.write(
            ".claude/settings.json",
            r#"{"env":{"DISABLE_TELEMETRY":"0"}}"#,
        );
        let f = audit_claude_telemetry(&h.0, &empty_env).unwrap();
        assert_eq!(f.status, CheckStatus::Warn);

        // DISABLE_TELEMETRY=1 in settings -> Ok (with optional hint)
        h.write(
            ".claude/settings.json",
            r#"{"env":{"DISABLE_TELEMETRY":"1"}}"#,
        );
        let f = audit_claude_telemetry(&h.0, &empty_env).unwrap();
        assert_eq!(f.status, CheckStatus::Ok);
        assert!(f.hint.is_some());

        // DISABLE_TELEMETRY + DISABLE_ERROR_REPORTING -> Ok (no hint)
        h.write(
            ".claude/settings.json",
            r#"{"env":{"DISABLE_TELEMETRY":"1","DISABLE_ERROR_REPORTING":"true"}}"#,
        );
        let f = audit_claude_telemetry(&h.0, &empty_env).unwrap();
        assert_eq!(f.status, CheckStatus::Ok);
        assert!(f.hint.is_none());

        // CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC in process env -> Ok (no hint)
        h.write(".claude/settings.json", "{}");
        let proc_env = |k: &str| {
            if k == "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC" {
                Some("1".to_string())
            } else {
                None
            }
        };
        let f = audit_claude_telemetry(&h.0, &proc_env).unwrap();
        assert_eq!(f.status, CheckStatus::Ok);
        assert!(f.hint.is_none());
    }

    #[test]
    fn codex_toml_analytics_parsing_ignores_other_sections_and_comments() {
        assert_eq!(
            parse_codex_analytics_enabled("[analytics]\nenabled = false\n"),
            Some(false)
        );
        assert_eq!(
            parse_codex_analytics_enabled("analytics.enabled = false\n"),
            Some(false)
        );
        assert_eq!(
            parse_codex_analytics_enabled("[analytics]\nenabled = true # on\n"),
            Some(true)
        );
        assert_eq!(
            parse_codex_analytics_enabled(
                "[mcp_servers.x]\nenabled = false\n# [analytics]\n# enabled = false\n"
            ),
            None
        );
    }

    #[test]
    fn kimi_toml_telemetry_parsing_top_level_only() {
        assert_eq!(
            parse_kimi_telemetry_enabled("telemetry = false\n"),
            Some(false)
        );
        assert_eq!(
            parse_kimi_telemetry_enabled("telemetry = true\n"),
            Some(true)
        );
        assert_eq!(
            parse_kimi_telemetry_enabled("[other]\ntelemetry = false\n"),
            None
        );
    }

    #[test]
    fn claude_overhead_counts_mcps_hooks_and_plugins() {
        let h = TempHome::new("claude_ov");
        h.write(
            ".claude/settings.json",
            r#"{
              "mcpServers": {
                "shared": {"command": "x"},
                "off": {"command": "y", "disabled": true}
              },
              "hooks": {
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command"}, {"type": "command"}]}],
                "PostToolUse": [{"matcher": "Edit", "hooks": [{"type": "command"}, {"type": "command"}]}],
                "Stop": [{"hooks": [{"type": "command"}]}]
              },
              "enabledPlugins": {
                "a@official": true,
                "b@official": false
              }
            }"#,
        );
        h.write(
            ".claude.json",
            r#"{
              "mcpServers": {
                "shared": {"command": "x"},
                "playwright": {"command": "npx"}
              },
              "projects": {
                "/repo/a": {"mcpServers": {"proj1": {}, "proj2": {"enabled": false}}},
                "/repo/b": {"mcpServers": {"proj3": {}}}
              }
            }"#,
        );

        let f = audit_claude_overhead(&h.0).unwrap();
        assert_eq!(f.status, CheckStatus::Warn); // 4 Pre/PostToolUse handlers
        assert!(f.summary.contains("2 global MCP (+2 project)"));
        assert!(f.summary.contains("5 hooks (3 events; 4 Pre/PostToolUse)"));
        assert!(f.summary.contains("1 plugins"));
    }

    #[test]
    fn codex_overhead_dedups_mcp_subtables_and_respects_enabled_false() {
        let src = r#"
[mcp_servers.node_repl]
command = "/bin/node_repl"
[mcp_servers.node_repl.env]
enabled = false
FOO = "bar"

[mcp_servers.computer-use]
command = "./cu"
enabled = false

[mcp_servers."my.mcp"]
command = "npx"
[mcp_servers."my.mcp".tools.browser_tabs]
approval_mode = "approve"

[plugins."alpha@official"]
enabled = true
[plugins."beta@official"]
enabled = false
[plugins."gamma@official"]
enabled = true
"#;
        let (mcps, plugins) = parse_codex_overhead(src);
        assert_eq!(mcps, 2); // node_repl + my.mcp (computer-use disabled; .env enabled=false ignored)
        assert_eq!(plugins, 2); // alpha + gamma
    }

    #[test]
    fn opencode_overhead_counts_enabled_mcp_and_plugins() {
        let h = TempHome::new("opencode_ov");
        h.write(
            ".config/opencode/opencode.json",
            r#"{
              "mcp": {
                "ctx": {"type": "local"},
                "disabled_one": {"enabled": false}
              },
              "plugin": ["p1", "p2"]
            }"#,
        );
        h.write(
            ".config/opencode/mcp.json",
            r#"{
              "mcpServers": {
                "ctx": {"command": "ctx"},
                "extra": {"command": "extra"}
              }
            }"#,
        );
        let f = audit_opencode_overhead(&h.0).unwrap();
        assert_eq!(f.status, CheckStatus::Ok);
        assert_eq!(f.summary, "2 active MCP · 2 plugins");
    }

    #[test]
    fn log_bloat_measures_sizes_skips_node_modules_and_warns_above_threshold() {
        let h = TempHome::new("log_bloat");
        h.write(".claude/projects/p1/session.jsonl", &"a".repeat(200));
        h.write(
            ".claude/projects/p1/node_modules/pkg/big.js",
            &"x".repeat(5000),
        );
        h.write(".dsh/sessions/s1/session.jsonl.zstd", &"b".repeat(50));

        let entries = measure_log_sizes(&h.0, None, 150);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].agent, "Claude Code");
        assert_eq!(entries[0].bytes, 200);
        assert_eq!(entries[0].files, 1);
        assert!(entries[0].bloated);
        assert_eq!(entries[1].agent, "DeepSeek");
        assert_eq!(entries[1].bytes, 50);
        assert!(!entries[1].bloated);
    }

    #[test]
    fn fmt_bytes_uses_binary_units() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2 KiB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024 * 1024), "5.00 GiB");
    }
}
