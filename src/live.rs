use crate::config::{BarFormat, TokPulseConfig};
use crate::db::{self, BlockOverview};
use crate::engine::{
    diagnose_window, percentile, rolling_7d_baselines, slowest_tools, wall_effective,
};
use crate::model::{Diagnosis, ProviderId, RequestRecord};
use crate::providers::{collect_all_recent, collect_all_since};
use jiff::{tz::TimeZone, Timestamp, ZonedDateTime};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const ACTIVE_WINDOW_SECS: f64 = 300.0; // 5 minutes
pub const BURN_WINDOW_SECS: f64 = 1800.0; // 30 minutes
pub const LIVE_HTTP_PORT: u16 = 47621;
const WIDGET_ACTIVE_TTL_SECS: u64 = 15;

static LIVE_JSON_CACHE: OnceLock<RwLock<String>> = OnceLock::new();
static LIVE_SETTINGS_URL: OnceLock<RwLock<Option<String>>> = OnceLock::new();
static LAST_WIDGET_POLL_SECS: AtomicU64 = AtomicU64::new(0);

/// Returns `true` if a local desktop widget (e.g. KDE Plasma 6 Plasmoid) polled
/// `http://127.0.0.1:47621/live.json` within the last 15 seconds.
pub fn is_widget_active() -> bool {
    let last = LAST_WIDGET_POLL_SECS.load(Ordering::Relaxed);
    if last == 0 {
        return false;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    now.saturating_sub(last) <= WIDGET_ACTIVE_TTL_SECS
}

fn live_json_cache() -> &'static RwLock<String> {
    LIVE_JSON_CACHE.get_or_init(|| RwLock::new(String::new()))
}

fn live_settings_url_cell() -> &'static RwLock<Option<String>> {
    LIVE_SETTINGS_URL.get_or_init(|| RwLock::new(None))
}

/// Registers the daemon's loopback Settings URL in memory for `GET /live.json`
/// (never written to `~/.tokpulse/live.json` on disk).
pub fn set_live_settings_url(url: Option<String>) {
    if let Ok(mut guard) = live_settings_url_cell().write() {
        *guard = url;
    }
}

fn is_allowed_live_http_headers(headers: &str) -> bool {
    for line in headers.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let kl = k.trim().to_ascii_lowercase();
        let val = v.trim();
        match kl.as_str() {
            "host" => {
                let ok = val.eq_ignore_ascii_case(&format!("127.0.0.1:{LIVE_HTTP_PORT}"))
                    || val.eq_ignore_ascii_case(&format!("localhost:{LIVE_HTTP_PORT}"));
                if !ok {
                    return false;
                }
            }
            "origin" => return false,
            "sec-fetch-site" => {
                if !val.eq_ignore_ascii_case("none") {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// Spawns a tiny read-only, loopback-only HTTP server on `127.0.0.1:47621`
/// serving `GET /live.json` for external desktop widgets (e.g., KDE Plasma 6
/// Plasmoid, where Qt6 QML blocks `file://` XHR by default).
pub fn spawn_live_server() {
    std::thread::spawn(|| {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", LIVE_HTTP_PORT)) else {
            return;
        };
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
            handle_live_http(stream);
        }
    });
}

fn handle_live_http(mut stream: std::net::TcpStream) {
    let mut buf = [0u8; 2048];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let is_live_get = first_line.starts_with("GET /live.json ")
        || first_line.starts_with("GET /live.json?")
        || first_line.starts_with("GET / ");

    if !is_live_get {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }

    if !is_allowed_live_http_headers(&req) {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }

    let body = live_json_cache()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    if body.is_empty() {
        let _ = stream.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    LAST_WIDGET_POLL_SECS.store(now, Ordering::Relaxed);

    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

#[derive(Debug, Clone)]
pub struct RecentRequestRow {
    pub time_str: String,
    pub model_short: String,
    pub tps: Option<f64>,
    pub output_tokens: u64,
    pub ttft: Option<f64>,
    pub tool_sec: f64,
    pub harness_sec: f64,
}

#[derive(Debug, Clone)]
pub struct ProviderLiveState {
    pub id: ProviderId,
    pub active: bool,
    pub latest_end: f64,
    pub last_tps: Option<f64>,
    pub win5_tps: Option<f64>,
    pub win5_eff: Option<f64>,
    pub active_sessions: usize,
    pub base_7d: Option<f64>,
    pub ttft_med: Option<f64>,
    pub prompt_tps_med: Option<f64>,
    pub cache_hit_pct: Option<f64>,
    pub latest_ctx_tokens: u64,
    pub latest_ctx_limit: u64,
    pub burn30_tokens: u64,
    pub burn30_usd: f64,
    pub slowest_tools: Vec<(String, f64)>,
    pub last_reqs: Vec<RecentRequestRow>,
    pub diagnosis: Option<Diagnosis>,
}

#[derive(Debug, Clone)]
pub struct LiveSnapshot {
    pub providers: Vec<ProviderLiveState>,
    pub active_provider: Option<ProviderId>,
    pub total_burn30_tokens: u64,
    pub total_burn30_usd: f64,
    pub block_overview: BlockOverview,
}

impl LiveSnapshot {
    /// Writes a compact, atomic `~/.tokpulse/live.json` snapshot for external widgets
    /// (such as the native KDE Plasma 6 panel widget) with zero extra polling cost.
    pub fn write_live_json(&self, cfg: &TokPulseConfig) {
        let filtered = self.filtered_for(cfg);
        let active = filtered.active_providers();
        let health_color = |p: &ProviderLiveState| -> &'static str {
            if !p.active {
                return "";
            }
            match p
                .diagnosis
                .as_ref()
                .map(|d| d.category)
                .unwrap_or("healthy")
            {
                "model_slow" => "#ef4444",
                "tools_harness" => "#eab308",
                "cache_miss_prefill" | "provider_queue" => "#f97316",
                "thinking_heavy" => "#a855f7",
                _ => "#22c55e",
            }
        };
        let reports_dir = db::state_dir().join("reports");
        let to_json = |p: &ProviderLiveState| {
            let tps = p.win5_tps.or(p.last_tps).map(|v| v.round() as u64);
            let mut meta_parts = Vec::new();
            if let Some(tt) = p.ttft_med {
                meta_parts.push(format!("TTFT {tt:.1}s"));
            }
            if let Some(ch) = p.cache_hit_pct {
                meta_parts.push(format!("cache {ch:.0}%"));
            }
            if p.latest_ctx_tokens > 0 {
                let pct = (p.latest_ctx_tokens as f64 / p.latest_ctx_limit.max(1) as f64) * 100.0;
                meta_parts.push(format!(
                    "ctx {}/{} ({:.0}%)",
                    fmt_tokens(p.latest_ctx_tokens),
                    fmt_tokens(p.latest_ctx_limit),
                    pct
                ));
            }
            if p.active_sessions > 1 {
                meta_parts.push(format!("{} sessions", p.active_sessions));
            }
            if let Some((tool, secs)) = p.slowest_tools.first() {
                meta_parts.push(format!("{tool} {secs:.1}s"));
            }
            let report_path = reports_dir.join(format!("{}.html", p.id.slug()));
            serde_json::json!({
                "slug": p.id.slug(),
                "name": p.id.display_name(),
                "glyph": p.id.glyph(),
                "accent": p.id.accent(),
                "active": p.active,
                "tps": tps,
                "eff": p.win5_eff.map(|v| v.round() as u64),
                "base_7d": p.base_7d.map(|v| v.round() as u64),
                "prompt_kps": p.prompt_tps_med.map(|v| (v / 1e3).round() as u64),
                "meta_line": meta_parts.join(" · "),
                "report_url": path_to_file_url(&report_path),
                "health_color": health_color(p),
                "badge": p.diagnosis.as_ref().map(|d| d.badge).unwrap_or(""),
                "headline": p.diagnosis.as_ref().map(|d| d.headline.as_str()).unwrap_or(""),
                "detail": p.diagnosis.as_ref().map(|d| d.detail.as_str()).unwrap_or(""),
            })
        };

        let verdict = active
            .iter()
            .find(|p| p.diagnosis.as_ref().map(|d| d.category) == Some("model_slow"))
            .or_else(|| {
                active.iter().find(|p| {
                    matches!(
                        p.diagnosis.as_ref().map(|d| d.category),
                        Some("cache_miss_prefill" | "provider_queue" | "tools_harness")
                    )
                })
            })
            .or_else(|| active.first())
            .and_then(|p| p.diagnosis.as_ref());

        let ov = &self.block_overview;
        let block_line = if !cfg.show_5h_block {
            String::new()
        } else if ov.total_tokens == 0 {
            "5h block: no recent activity".to_string()
        } else {
            let reset = ov
                .min_resets_in_secs
                .map(|s| {
                    let m = (s / 60.0).round() as u64;
                    if m >= 60 {
                        format!(" · resets {}h {:02}m", m / 60, m % 60)
                    } else {
                        format!(" · resets {m}m")
                    }
                })
                .unwrap_or_default();
            format!(
                "5h block: {} tok · ${:.2} (saved ${:.2} cache){}",
                fmt_tokens(ov.total_tokens),
                ov.total_cost_usd,
                ov.total_cache_saved_usd,
                reset
            )
        };

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let compare_path = db::state_dir().join("reports").join("compare.html");

        let payload = serde_json::json!({
            "updated_at": now,
            "multi_model_bar": cfg.multi_model_bar,
            "colorful_icons": cfg.colorful_icons,
            "show_health_badge": cfg.show_health_badge,
            "bar_title": filtered.bar_title_for(cfg),
            "verdict_badge": verdict.map(|d| d.badge).unwrap_or("⚡"),
            "verdict_headline": verdict.map(|d| d.headline.as_str()).unwrap_or("All agents idle (last 5 min)"),
            "verdict_detail": verdict.map(|d| d.detail.as_str()).unwrap_or(""),
            "burn30_line": format!("30m burn: {} tok (~${:.2})", fmt_tokens(filtered.total_burn30_tokens), filtered.total_burn30_usd),
            "block_line": block_line,
            "compare_url": path_to_file_url(&compare_path),
            "active": active.iter().map(|p| to_json(p)).collect::<Vec<_>>(),
            "providers": filtered.providers.iter().map(to_json).collect::<Vec<_>>(),
        });

        let out = db::state_dir().join("live.json");
        let tmp = out.with_extension(format!("json.tmp.{}", std::process::id()));
        if let Ok(disk_json) = serde_json::to_string(&payload) {
            // Keep settings_url strictly in memory (HTTP response only, never written to disk).
            let http_json = live_settings_url_cell()
                .read()
                .ok()
                .and_then(|g| g.clone())
                .and_then(|url| {
                    let mut http_payload = payload.clone();
                    if let Some(obj) = http_payload.as_object_mut() {
                        obj.insert("settings_url".to_string(), serde_json::Value::String(url));
                    }
                    serde_json::to_string(&http_payload).ok()
                })
                .unwrap_or_else(|| disk_json.clone());
            if let Ok(mut guard) = live_json_cache().write() {
                *guard = http_json;
            }
            if std::fs::write(&tmp, disk_json).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(&tmp, &out);
            }
        }
    }

    pub fn active_state(&self) -> Option<&ProviderLiveState> {
        let id = self.active_provider?;
        self.providers.iter().find(|p| p.id == id)
    }

    /// Returns a view of this snapshot restricted to the providers enabled in `cfg`.
    pub fn filtered_for(&self, cfg: &TokPulseConfig) -> LiveSnapshot {
        let providers: Vec<ProviderLiveState> = self
            .providers
            .iter()
            .filter(|p| cfg.is_provider_enabled(p.id))
            .cloned()
            .collect();
        let active_provider = providers
            .iter()
            .filter(|p| p.active)
            .max_by(|a, b| {
                a.latest_end
                    .partial_cmp(&b.latest_end)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|p| p.id);
        let total_burn30_tokens = providers
            .iter()
            .fold(0u64, |acc, p| acc.saturating_add(p.burn30_tokens));
        let total_burn30_usd = providers.iter().map(|p| p.burn30_usd).sum();
        LiveSnapshot {
            providers,
            active_provider,
            total_burn30_tokens,
            total_burn30_usd,
            block_overview: self.block_overview.clone(),
        }
    }

    /// All currently active providers (last 5m), ordered most recently active first.
    pub fn active_providers(&self) -> Vec<&ProviderLiveState> {
        let mut active: Vec<&ProviderLiveState> =
            self.providers.iter().filter(|p| p.active).collect();
        active.sort_by(|a, b| {
            b.latest_end
                .partial_cmp(&a.latest_end)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        active
    }

    pub fn bar_title(&self) -> String {
        self.bar_title_for(&TokPulseConfig::default())
    }

    pub fn bar_title_for(&self, cfg: &TokPulseConfig) -> String {
        let active = self.active_providers();
        if active.is_empty() {
            return "idle".to_string();
        }
        if cfg.multi_model_bar && active.len() >= 2 {
            let s1 = active[0]
                .win5_tps
                .or(active[0].last_tps)
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "–".to_string());
            let s2 = active[1]
                .win5_tps
                .or(active[1].last_tps)
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "–".to_string());
            if active.len() > 2 {
                return format!("{s1} | {s2} +{}", active.len() - 2);
            }
            return format!("{s1} | {s2}");
        }

        let st = active[0];
        let speed = st
            .win5_tps
            .or(st.last_tps)
            .map(|v| format!("{v:.0}"))
            .unwrap_or_else(|| "–".to_string());
        match cfg.bar_format {
            BarFormat::CleanTps => format!("{speed} t/s"),
            BarFormat::OutPrompt => {
                if let Some(p) = st.prompt_tps_med {
                    format!("{speed} · {:.0}k/s", p / 1e3)
                } else {
                    format!("{speed} t/s")
                }
            }
            BarFormat::OutEff => {
                let eff = st
                    .win5_eff
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "–".to_string());
                format!("{speed} out · {eff} eff")
            }
        }
    }

    pub fn tooltip(&self) -> String {
        self.tooltip_for(&TokPulseConfig::default())
    }

    /// System tray hover tooltip: on Windows, `NOTIFYICONDATAW.szTip` is capped at
    /// 127 UTF-16 code units, so we emit a concise 2–3 line summary instead of clipping
    /// mid-sentence. macOS and Linux keep the full multi-line tooltip.
    pub fn tray_tooltip_for(&self, cfg: &TokPulseConfig) -> String {
        #[cfg(target_os = "windows")]
        {
            self.windows_tooltip_for(cfg)
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.tooltip_for(cfg)
        }
    }

    #[cfg(any(target_os = "windows", test))]
    fn windows_tooltip_for(&self, cfg: &TokPulseConfig) -> String {
        const WIN_TIP_MAX_UTF16: usize = 127;
        let mut lines = Vec::new();
        if let Some(st) = self.active_state() {
            lines.push(format!(
                "TokPulse — {} ({})",
                st.id.display_name(),
                self.bar_title_for(cfg)
            ));
            if let Some(diag) = &st.diagnosis {
                lines.push(format!("{} {}", diag.badge, diag.headline));
            }
            let active = self.active_providers();
            if active.len() > 1 {
                let peers: Vec<String> = active
                    .iter()
                    .map(|p| {
                        let s = p
                            .win5_tps
                            .or(p.last_tps)
                            .map(|v| format!("{v:.0}"))
                            .unwrap_or_else(|| "–".into());
                        format!("{} {s}", p.id.glyph())
                    })
                    .collect();
                lines.push(peers.join(" · "));
            }
        } else {
            lines.push("TokPulse — Idle (last 5m)".to_string());
            let names: Vec<&str> = self.providers.iter().map(|p| p.id.display_name()).collect();
            if !names.is_empty() {
                lines.push(names.join(" · "));
            }
        }
        truncate_utf16(&lines.join("\n"), WIN_TIP_MAX_UTF16)
    }

    pub fn tooltip_for(&self, cfg: &TokPulseConfig) -> String {
        let mut lines = Vec::new();
        if let Some(st) = self.active_state() {
            lines.push(format!(
                "TokPulse — {} ({})",
                st.id.display_name(),
                self.bar_title_for(cfg)
            ));
            if let Some(diag) = &st.diagnosis {
                lines.push(format!("{} {}", diag.badge, diag.headline));
                lines.push(diag.detail.clone());
            }
        } else {
            lines.push("TokPulse — Idle (no active coding agent in last 5m)".to_string());
        }
        lines.push(String::new());
        for p in &self.providers {
            let status = if p.active {
                let s = p
                    .last_tps
                    .or(p.win5_tps)
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "–".into());
                let e = p
                    .win5_eff
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "–".into());
                format!("{s} · {e} eff")
            } else if let Some(b) = p.base_7d {
                format!("idle ({b:.0} 7d)")
            } else {
                "idle".to_string()
            };
            lines.push(format!(
                "{} {}: {}",
                p.id.glyph(),
                p.id.display_name(),
                status
            ));
        }
        lines.join("\n")
    }
}

pub fn compute_all_baselines() -> HashMap<ProviderId, HashMap<String, f64>> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    // Fast path: use persistent SQLite warehouse if already populated.
    let from_db = db::baselines_from_db(now);
    if !from_db.is_empty() {
        return from_db;
    }

    // Cold start: sync last 7 days of local agent logs into SQLite warehouse once.
    let cutoff = SystemTime::now().checked_sub(Duration::from_secs(7 * 86_400));
    let recent_all = collect_all_since(cutoff);
    db::upsert_records(&recent_all);

    let mut from_db = db::baselines_from_db(now);
    for id in ProviderId::ALL {
        if let std::collections::hash_map::Entry::Vacant(e) = from_db.entry(id) {
            let p_recs: Vec<RequestRecord> = recent_all
                .iter()
                .filter(|r| r.provider == id)
                .cloned()
                .collect();
            if !p_recs.is_empty() {
                e.insert(rolling_7d_baselines(&p_recs));
            }
        }
    }
    from_db
}

pub fn collect_live_snapshot(
    baselines: &HashMap<ProviderId, HashMap<String, f64>>,
) -> LiveSnapshot {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let cut5 = now - ACTIVE_WINDOW_SECS;
    let cut30 = now - BURN_WINDOW_SECS;

    let recent_all = collect_all_recent(BURN_WINDOW_SECS as u64 + 120);
    db::upsert_records(&recent_all);

    let mut by_provider: HashMap<ProviderId, Vec<RequestRecord>> = HashMap::new();
    for r in recent_all {
        by_provider.entry(r.provider).or_default().push(r);
    }

    let mut providers: Vec<ProviderLiveState> = ProviderId::ALL
        .iter()
        .map(|&id| {
            let mut recs = by_provider.remove(&id).unwrap_or_default();
            recs.sort_by(|a, b| {
                a.end
                    .partial_cmp(&b.end)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

            let empty_base = HashMap::new();
            let base_map = baselines.get(&id).unwrap_or(&empty_base);

            let win5: Vec<&RequestRecord> = recs.iter().filter(|r| r.end >= cut5).collect();
            let win30: Vec<&RequestRecord> = recs.iter().filter(|r| r.end >= cut30).collect();

            let latest_end = recs.last().map(|r| r.end).unwrap_or(0.0);
            let active = !win5.is_empty();

            let last_tps = win5.iter().rev().find_map(|r| r.tps());
            let clean5: Vec<&RequestRecord> = win5
                .iter()
                .copied()
                .filter(|r| r.is_clean_speed())
                .collect();
            let win5_tps = if !clean5.is_empty() {
                let tok: u64 = clean5.iter().map(|r| r.output_tokens).sum();
                let sec: f64 = clean5.iter().map(|r| r.dur()).sum();
                if sec > 0.0 {
                    Some(tok as f64 / sec)
                } else {
                    None
                }
            } else {
                None
            };

            let (win5_eff, active_sessions) = wall_effective(&win5);
            let ttfts: Vec<f64> = win5.iter().filter_map(|r| r.ttft()).collect();
            let ttft_med = percentile(&ttfts, 0.5);
            let ptps: Vec<f64> = win5
                .iter()
                .filter_map(|r| r.prompt_tps().or_else(|| r.prompt_rate()))
                .collect();
            let prompt_tps_med = percentile(&ptps, 0.5);

            let prompt_tot: u64 = win5.iter().map(|r| r.prompt_tokens()).sum();
            let cache_tot: u64 = win5.iter().map(|r| r.cache_read_tokens).sum();
            let cache_hit_pct = if prompt_tot >= 100 {
                Some(cache_tot as f64 / prompt_tot as f64 * 100.0)
            } else {
                None
            };

            let (latest_ctx_tokens, latest_ctx_limit) = if let Some(last) = recs.last() {
                (
                    last.prompt_tokens(),
                    id.effective_context_window(&last.model, last.prompt_tokens()),
                )
            } else {
                (0, id.context_window(""))
            };

            let burn30_tokens: u64 = win30
                .iter()
                .map(|r| {
                    r.output_tokens + r.input_tokens + r.cache_write_tokens + r.cache_read_tokens
                })
                .sum();
            let burn30_usd: f64 = win30.iter().map(|r| r.cost_usd()).sum();

            let slowest = slowest_tools(&win5).into_iter().take(4).collect();
            let diagnosis = diagnose_window(id, &win5, base_map);

            let last_reqs: Vec<RecentRequestRow> = recs
                .iter()
                .rev()
                .take(5)
                .map(|r| {
                    let dt = Timestamp::from_second(r.end as i64)
                        .map(|ts| ts.to_zoned_datetime(TimeZone::system()))
                        .unwrap_or_else(|_| ZonedDateTime::now());
                    RecentRequestRow {
                        time_str: dt.strftime("%H:%M:%S").to_string(),
                        model_short: id.short_model(&r.model),
                        tps: r.tps(),
                        output_tokens: r.output_tokens,
                        ttft: r.ttft(),
                        tool_sec: r.tool_exec_sec,
                        harness_sec: r.harness_sec,
                    }
                })
                .collect();

            ProviderLiveState {
                id,
                active,
                latest_end,
                last_tps,
                win5_tps,
                win5_eff,
                active_sessions,
                base_7d: base_map.get("__default__").copied(),
                ttft_med,
                prompt_tps_med,
                cache_hit_pct,
                latest_ctx_tokens,
                latest_ctx_limit,
                burn30_tokens,
                burn30_usd,
                slowest_tools: slowest,
                last_reqs,
                diagnosis,
            }
        })
        .collect();

    // Keep deterministic order (ProviderId::ALL)
    providers.sort_by_key(|p| match p.id {
        ProviderId::Claude => 0,
        ProviderId::Gemini => 1,
        ProviderId::Codex => 2,
        ProviderId::DeepSeek => 3,
        ProviderId::Kimi => 4,
        ProviderId::ZCode => 5,
        ProviderId::OpenCode => 6,
    });

    let active_provider = providers
        .iter()
        .filter(|p| p.active)
        .max_by(|a, b| {
            a.latest_end
                .partial_cmp(&b.latest_end)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|p| p.id);

    let total_burn30_tokens = providers.iter().map(|p| p.burn30_tokens).sum();
    let total_burn30_usd = providers.iter().map(|p| p.burn30_usd).sum();
    let block_overview = db::five_hour_block_overview(now);

    LiveSnapshot {
        providers,
        active_provider,
        total_burn30_tokens,
        total_burn30_usd,
        block_overview,
    }
}

pub fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        format!("{n}")
    }
}

fn path_to_file_url(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

#[cfg(any(target_os = "windows", test))]
fn truncate_utf16(s: &str, max_units: usize) -> String {
    if s.encode_utf16().count() <= max_units {
        return s.to_string();
    }
    let budget = max_units.saturating_sub(1); // reserve 1 UTF-16 unit for '…'
    let mut used = 0usize;
    let mut end_byte = 0usize;
    for (idx, ch) in s.char_indices() {
        let len = ch.len_utf16();
        if used + len > budget {
            break;
        }
        used += len;
        end_byte = idx + ch.len_utf8();
    }
    let mut out = s[..end_byte].trim_end().to_string();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_provider_state(
        id: ProviderId,
        active: bool,
        tps: f64,
        eff: f64,
        end: f64,
    ) -> ProviderLiveState {
        ProviderLiveState {
            id,
            active,
            latest_end: end,
            last_tps: Some(tps),
            win5_tps: Some(tps),
            win5_eff: Some(eff),
            active_sessions: 1,
            base_7d: Some(80.0),
            ttft_med: Some(2.5),
            prompt_tps_med: Some(42_000.0),
            cache_hit_pct: Some(95.0),
            latest_ctx_tokens: 50_000,
            latest_ctx_limit: 200_000,
            burn30_tokens: 100_000,
            burn30_usd: 0.50,
            slowest_tools: vec![],
            last_reqs: vec![],
            diagnosis: None,
        }
    }

    fn mk_snap(providers: Vec<ProviderLiveState>) -> LiveSnapshot {
        let active_provider = providers
            .iter()
            .filter(|p| p.active)
            .max_by(|a, b| a.latest_end.partial_cmp(&b.latest_end).unwrap())
            .map(|p| p.id);
        LiveSnapshot {
            providers,
            active_provider,
            total_burn30_tokens: 0,
            total_burn30_usd: 0.0,
            block_overview: BlockOverview {
                total_tokens: 0,
                total_cost_usd: 0.0,
                total_cache_saved_usd: 0.0,
                min_resets_in_secs: None,
                providers: vec![],
            },
        }
    }

    #[test]
    fn formats_bar_title_across_formats_and_multi_model() {
        let idle = mk_snap(vec![mk_provider_state(
            ProviderId::Claude,
            false,
            0.0,
            0.0,
            0.0,
        )]);
        assert_eq!(idle.bar_title_for(&TokPulseConfig::default()), "idle");

        let one = mk_snap(vec![mk_provider_state(
            ProviderId::Gemini,
            true,
            94.0,
            80.0,
            100.0,
        )]);
        assert_eq!(one.bar_title_for(&TokPulseConfig::default()), "94 t/s");
        assert_eq!(
            one.bar_title_for(&TokPulseConfig {
                bar_format: BarFormat::OutPrompt,
                ..TokPulseConfig::default()
            }),
            "94 · 42k/s"
        );
        assert_eq!(
            one.bar_title_for(&TokPulseConfig {
                bar_format: BarFormat::OutEff,
                ..TokPulseConfig::default()
            }),
            "94 out · 80 eff"
        );

        let three = mk_snap(vec![
            mk_provider_state(ProviderId::Claude, true, 120.0, 90.0, 300.0),
            mk_provider_state(ProviderId::Gemini, true, 94.0, 80.0, 200.0),
            mk_provider_state(ProviderId::Codex, true, 52.0, 48.0, 100.0),
        ]);
        assert_eq!(
            three.bar_title_for(&TokPulseConfig::default()),
            "120 | 94 +1"
        );
    }

    #[test]
    fn formats_token_magnitudes() {
        assert_eq!(fmt_tokens(420), "420");
        assert_eq!(fmt_tokens(12_500), "12.5k");
        assert_eq!(fmt_tokens(3_400_000), "3.4M");
        assert_eq!(fmt_tokens(2_500_000_000), "2.50B");
    }

    #[test]
    fn live_http_headers_block_cross_origin_and_dns_rebinding() {
        assert!(is_allowed_live_http_headers(
            "GET /live.json HTTP/1.1\r\nHost: 127.0.0.1:47621\r\nUser-Agent: Qt/6.8\r\n\r\n"
        ));
        assert!(is_allowed_live_http_headers(
            "GET /live.json HTTP/1.1\r\nHost: localhost:47621\r\nSec-Fetch-Site: none\r\n\r\n"
        ));
        assert!(!is_allowed_live_http_headers(
            "GET /live.json HTTP/1.1\r\nHost: evil.example:47621\r\n\r\n"
        ));
        assert!(!is_allowed_live_http_headers(
            "GET /live.json HTTP/1.1\r\nHost: 127.0.0.1:47621\r\nOrigin: https://evil.example\r\n\r\n"
        ));
        assert!(!is_allowed_live_http_headers(
            "GET /live.json HTTP/1.1\r\nHost: 127.0.0.1:47621\r\nSec-Fetch-Site: cross-site\r\n\r\n"
        ));
    }

    #[test]
    fn formats_file_urls_for_unix_and_windows() {
        assert_eq!(
            path_to_file_url(std::path::Path::new(
                "/home/alice/.tokpulse/reports/compare.html"
            )),
            "file:///home/alice/.tokpulse/reports/compare.html"
        );
        assert_eq!(
            path_to_file_url(std::path::Path::new(
                r"C:\Users\alice\.tokpulse\reports\compare.html"
            )),
            "file:///C:/Users/alice/.tokpulse/reports/compare.html"
        );
    }

    #[test]
    fn truncates_windows_tooltip_within_utf16_limit() {
        // Emoji '🟢' takes 2 UTF-16 code units; ensure we never exceed limit or split surrogates.
        let long = format!("TokPulse — Gemini (88 t/s)\n🟢 {}", "a".repeat(200));
        let clipped = truncate_utf16(&long, 127);
        assert!(clipped.encode_utf16().count() <= 127);
        assert!(clipped.ends_with('…'));

        let snap = mk_snap(vec![
            mk_provider_state(ProviderId::Claude, true, 120.0, 90.0, 300.0),
            mk_provider_state(ProviderId::Gemini, true, 94.0, 80.0, 200.0),
        ]);
        let tip = snap.windows_tooltip_for(&TokPulseConfig::default());
        assert!(tip.encode_utf16().count() <= 127);
        assert!(tip.contains("TokPulse"));
    }
}
