use crate::config::{load_config, TokPulseConfig};
use crate::live::{
    collect_live_snapshot, compute_all_baselines, fmt_tokens, LiveSnapshot, ProviderLiveState,
};
use crate::model::ProviderId;
use crate::providers::collect_provider;
use crate::report;
use crate::settings::spawn_settings_server;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
#[cfg(target_os = "macos")]
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{
    Icon as MenuIcon, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon as TrayIconImg, TrayIcon, TrayIconBuilder};

#[derive(Debug)]
enum UserEvent {
    Snapshot(LiveSnapshot),
    ConfigChanged(TokPulseConfig),
    MenuAction(String),
}

const ID_OPEN_COMPARE: &str = "open_compare";
const ID_REFRESH_ALL: &str = "refresh_all";
const ID_OPEN_SETTINGS: &str = "open_settings";
const ID_QUIT: &str = "quit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HealthLevel {
    Healthy,
    Tools,
    Queue,
    Slow,
    Thinking,
}

fn health_of(p: &ProviderLiveState) -> Option<HealthLevel> {
    if !p.active {
        return None;
    }
    let cat = p
        .diagnosis
        .as_ref()
        .map(|d| d.category)
        .unwrap_or("healthy");
    Some(match cat {
        "model_slow" => HealthLevel::Slow,
        "tools_harness" => HealthLevel::Tools,
        "cache_miss_prefill" | "provider_queue" | "compaction_soon" => HealthLevel::Queue,
        "thinking_heavy" => HealthLevel::Thinking,
        _ => HealthLevel::Healthy,
    })
}

fn health_rgb(level: HealthLevel) -> (u8, u8, u8) {
    match level {
        HealthLevel::Healthy => (34, 197, 94),   // Emerald green
        HealthLevel::Tools => (234, 179, 8),     // Amber yellow
        HealthLevel::Queue => (249, 115, 22),    // Vivid orange
        HealthLevel::Slow => (239, 68, 68),      // Alert red
        HealthLevel::Thinking => (168, 85, 247), // Purple
    }
}

fn report_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tokpulse")
        .join("reports")
}

fn regenerate_reports() -> PathBuf {
    let dir = report_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut payloads = Vec::new();
    for id in ProviderId::ALL {
        let recs = collect_provider(id);
        if recs.is_empty() {
            continue;
        }
        let payload = report::build_provider_payload(id, &recs);
        let html_path = dir.join(format!("{}.html", id.slug()));
        let _ = report::write_provider_html(&payload, &html_path);
        payloads.push(payload);
    }
    let cmp = dir.join("compare.html");
    let _ = report::write_compare_html(&payloads, &cmp);
    dir
}

/// Rasterize a single brand glyph (+ optional bottom-right health dot) into an RGBA buffer
/// at pixel offset `(ox, oy)` within a canvas of width `canvas_w` and height `canvas_h`.
#[allow(clippy::too_many_arguments)]
fn draw_brand_glyph(
    rgba: &mut [u8],
    canvas_w: usize,
    ox: usize,
    oy: usize,
    size: usize,
    provider: Option<ProviderId>,
    health: Option<HealthLevel>,
    colorful: bool,
    show_health: bool,
) {
    for ly in 0..size {
        for lx in 0..size {
            let nx = (lx as f32 + 0.5) / (size as f32) * 2.0 - 1.0;
            let ny = (ly as f32 + 0.5) / (size as f32) * 2.0 - 1.0;
            let t = ((nx + ny) * 0.25 + 0.5).clamp(0.0, 1.0);

            let (mut r, mut g, mut b): (u8, u8, u8) = if !colorful {
                if cfg!(target_os = "macos") {
                    (0, 0, 0)
                } else {
                    (230, 234, 240)
                }
            } else {
                match provider {
                    Some(ProviderId::Claude) => (212, 102, 62), // High-contrast Anthropic terracotta
                    Some(ProviderId::Gemini) => (
                        lerp_u8(52, 160, t), // Vibrant blue -> purple sparkle
                        lerp_u8(120, 82, t),
                        lerp_u8(242, 244, t),
                    ),
                    Some(ProviderId::Codex) => (12, 166, 114), // Crisp emerald
                    Some(ProviderId::Kimi) => (
                        lerp_u8(37, 56, t), // Cobalt -> sky
                        lerp_u8(99, 178, t),
                        lerp_u8(235, 246, t),
                    ),
                    Some(ProviderId::ZCode) => (
                        lerp_u8(88, 152, t), // Indigo -> violet
                        lerp_u8(92, 82, t),
                        lerp_u8(236, 244, t),
                    ),
                    None => (
                        lerp_u8(14, 16, t), // Deep sky -> emerald pulse
                        lerp_u8(165, 185, t),
                        lerp_u8(233, 129, t),
                    ),
                }
            };

            let mut alpha = match provider {
                Some(ProviderId::Gemini) => {
                    let d = nx.abs().powf(0.55) + ny.abs().powf(0.55);
                    smoothstep(0.96, 0.84, d)
                }
                Some(ProviderId::Claude) => {
                    let rad = (nx * nx + ny * ny).sqrt();
                    let ang = ny.atan2(nx);
                    let rays = (ang * 4.0).cos().abs();
                    let outer = if rad < 0.88 && rad > 0.16 {
                        smoothstep(0.32, 0.12, (1.0 - rays) * rad)
                    } else if rad <= 0.22 {
                        1.0
                    } else {
                        0.0
                    };
                    outer * smoothstep(0.92, 0.82, rad)
                }
                Some(ProviderId::Codex) => {
                    let ax = nx.abs();
                    let ay = ny.abs();
                    let hex = (ax * 0.866_025 + ay * 0.5).max(ay);
                    smoothstep(0.88, 0.78, hex) * smoothstep(0.42, 0.52, hex)
                }
                Some(ProviderId::Kimi) => {
                    let vert = box_alpha(nx, ny, -0.58, -0.28, -0.78, 0.78);
                    let upper = seg_alpha(nx, ny, -0.32, 0.02, 0.56, -0.74, 0.15);
                    let lower = seg_alpha(nx, ny, -0.22, -0.06, 0.58, 0.76, 0.15);
                    vert.max(upper).max(lower)
                }
                Some(ProviderId::ZCode) => {
                    let top = box_alpha(nx, ny, -0.62, 0.62, -0.76, -0.48);
                    let bot = box_alpha(nx, ny, -0.62, 0.62, 0.48, 0.76);
                    let diag = seg_alpha(nx, ny, 0.54, -0.58, -0.54, 0.58, 0.15);
                    top.max(bot).max(diag)
                }
                None => {
                    let s1 = seg_alpha(nx, ny, -0.82, 0.08, -0.38, 0.08, 0.11);
                    let s2 = seg_alpha(nx, ny, -0.38, 0.08, -0.14, -0.66, 0.11);
                    let s3 = seg_alpha(nx, ny, -0.14, -0.66, 0.16, 0.66, 0.11);
                    let s4 = seg_alpha(nx, ny, 0.16, 0.66, 0.40, 0.08, 0.11);
                    let s5 = seg_alpha(nx, ny, 0.40, 0.08, 0.82, 0.08, 0.11);
                    s1.max(s2).max(s3).max(s4).max(s5)
                }
            };

            // Composite crisp health status badge in bottom-right corner
            if show_health {
                if let Some(hl) = health {
                    let dx = nx - 0.60;
                    let dy = ny - 0.60;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let dot_r = 0.27;
                    let halo_r = 0.40;
                    if dist < halo_r {
                        if dist <= dot_r + 0.04 {
                            let dot_a = smoothstep(dot_r + 0.05, dot_r - 0.04, dist);
                            let (hr, hg, hb) = health_rgb(hl);
                            r = hr;
                            g = hg;
                            b = hb;
                            alpha = dot_a;
                        } else {
                            // Clear halo ring so badge separates cleanly from brand glyph
                            let cut = smoothstep(halo_r - 0.06, halo_r, dist);
                            alpha *= cut;
                        }
                    }
                }
            }

            let px = ox + lx;
            let py = oy + ly;
            let idx = (py * canvas_w + px) * 4;
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
}

fn render_menu_icon(
    provider: ProviderId,
    health: Option<HealthLevel>,
    cfg: &TokPulseConfig,
) -> MenuIcon {
    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];
    draw_brand_glyph(
        &mut rgba,
        N,
        0,
        0,
        N,
        Some(provider),
        health,
        cfg.colorful_icons,
        cfg.show_health_badge,
    );
    MenuIcon::from_rgba(rgba, N as u32, N as u32).expect("valid 32x32 menu icon")
}

/// Renders the menu bar icon — either a single 32×32 brand icon (with health badge),
/// or a crisp 68×32 side-by-side dual icon when 2+ models are active concurrently.
fn render_tray_icon(snap: &LiveSnapshot, cfg: &TokPulseConfig) -> TrayIconImg {
    let active = snap.active_providers();
    if cfg.multi_model_bar && active.len() >= 2 {
        const H: usize = 32;
        const W: usize = 68; // 32 + 4px gap + 32
        let mut rgba = vec![0u8; W * H * 4];
        draw_brand_glyph(
            &mut rgba,
            W,
            0,
            0,
            H,
            Some(active[0].id),
            health_of(active[0]),
            cfg.colorful_icons,
            cfg.show_health_badge,
        );
        draw_brand_glyph(
            &mut rgba,
            W,
            36,
            0,
            H,
            Some(active[1].id),
            health_of(active[1]),
            cfg.colorful_icons,
            cfg.show_health_badge,
        );
        return TrayIconImg::from_rgba(rgba, W as u32, H as u32).expect("valid 68x32 dual icon");
    }

    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];
    let (prov, hl) = if let Some(st) = active.first() {
        (Some(st.id), health_of(st))
    } else {
        (None, None)
    };
    draw_brand_glyph(
        &mut rgba,
        N,
        0,
        0,
        N,
        prov,
        hl,
        cfg.colorful_icons,
        cfg.show_health_badge,
    );
    TrayIconImg::from_rgba(rgba, N as u32, N as u32).expect("valid 32x32 tray icon")
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn box_alpha(x: f32, y: f32, x0: f32, x1: f32, y0: f32, y1: f32) -> f32 {
    let dx = (x0 - x).max(x - x1).max(0.0);
    let dy = (y0 - y).max(y - y1).max(0.0);
    let d = (dx * dx + dy * dy).sqrt();
    smoothstep(0.08, 0.0, d)
}

fn seg_alpha(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, radius: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 0.0 {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = ax + t * vx;
    let cy = ay + t * vy;
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    smoothstep(radius + 0.06, radius - 0.04, d)
}

/// Clean, pixel-aligned provider label (icon is attached natively via `Submenu::set_icon`).
fn provider_row_label(p: &ProviderLiveState) -> String {
    if p.active {
        let spd = p
            .win5_tps
            .or(p.last_tps)
            .map(|v| format!("{v:.0} t/s"))
            .unwrap_or_else(|| "–".into());
        let eff = p
            .win5_eff
            .map(|v| format!("{v:.0} eff"))
            .unwrap_or_else(|| "– eff".into());
        let pr = p
            .prompt_tps_med
            .map(|v| format!(" · {:.0}k/s", v / 1e3))
            .unwrap_or_default();
        format!("{}  —  {spd} · {eff}{pr}", p.id.display_name())
    } else if let Some(b) = p.base_7d {
        format!("{}  —  idle ({b:.0} 7d)", p.id.display_name())
    } else {
        format!("{}  —  idle", p.id.display_name())
    }
}

struct ProviderMenuHandles {
    id: ProviderId,
    submenu: Submenu,
    diag: MenuItem,
    meta: MenuItem,
    burn: MenuItem,
    tools: MenuItem,
    reqs: [MenuItem; 5],
}

struct MenuHandles {
    verdict_headline: MenuItem,
    verdict_detail: MenuItem,
    providers: Vec<ProviderMenuHandles>,
    total_burn: MenuItem,
    refresh_item: MenuItem,
}

impl MenuHandles {
    fn build(snap: &LiveSnapshot, cfg: &TokPulseConfig) -> (Menu, Self) {
        let menu = Menu::new();

        let verdict_headline = MenuItem::new("All agents idle (last 5m)", false, None);
        let verdict_detail = MenuItem::new("     Waiting for activity…", false, None);
        let _ = menu.append(&verdict_headline);
        let _ = menu.append(&verdict_detail);
        let _ = menu.append(&PredefinedMenuItem::separator());

        let mut providers = Vec::with_capacity(ProviderId::ALL.len());
        for p in &snap.providers {
            let submenu = Submenu::new(provider_row_label(p), true);
            submenu.set_icon(Some(render_menu_icon(p.id, health_of(p), cfg)));

            let diag = MenuItem::new("Idle", false, None);
            let meta = MenuItem::new("5m: —", false, None);
            let burn = MenuItem::new("30m burn: 0 tok", false, None);
            let tools = MenuItem::new("Slowest tools (5m): none", false, None);
            let _ = submenu.append(&diag);
            let _ = submenu.append(&meta);
            let _ = submenu.append(&burn);
            let _ = submenu.append(&tools);

            let _ = submenu.append(&PredefinedMenuItem::separator());
            let _ = submenu.append(&MenuItem::new("Recent requests:", false, None));
            let reqs = std::array::from_fn(|_| {
                let item = MenuItem::new("—", false, None);
                let _ = submenu.append(&item);
                item
            });

            let _ = submenu.append(&PredefinedMenuItem::separator());
            let open_id = MenuId::new(format!("open_report:{}", p.id.slug()));
            let _ = submenu.append(&MenuItem::with_id(
                open_id,
                format!("Open {} HTML Report…", p.id.display_name()),
                true,
                None,
            ));

            let _ = menu.append(&submenu);
            providers.push(ProviderMenuHandles {
                id: p.id,
                submenu,
                diag,
                meta,
                burn,
                tools,
                reqs,
            });
        }

        let _ = menu.append(&PredefinedMenuItem::separator());
        let total_burn = MenuItem::new("30m total burn: 0 tok", false, None);
        let _ = menu.append(&total_burn);

        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id(
            MenuId::new(ID_OPEN_COMPARE),
            "Open All-Providers Comparison…",
            true,
            None,
        ));
        let refresh_item = MenuItem::with_id(
            MenuId::new(ID_REFRESH_ALL),
            "Refresh Reports && 7d Baselines",
            true,
            None,
        );
        let _ = menu.append(&refresh_item);

        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id(
            MenuId::new(ID_OPEN_SETTINGS),
            "Settings…",
            true,
            None,
        ));
        let _ = menu.append(&MenuItem::with_id(
            MenuId::new(ID_QUIT),
            "Quit TokPulse",
            true,
            None,
        ));

        let handles = Self {
            verdict_headline,
            verdict_detail,
            providers,
            total_burn,
            refresh_item,
        };
        handles.update(snap, cfg, false);
        (menu, handles)
    }

    /// Mutates every menu item & icon in place so an open menu NEVER gets dismissed on refresh.
    fn update(&self, snap: &LiveSnapshot, cfg: &TokPulseConfig, refreshing: bool) {
        let active = snap.active_providers();
        if let Some(st) = active
            .iter()
            .find(|p| matches!(health_of(p), Some(HealthLevel::Slow)))
            .or_else(|| {
                active
                    .iter()
                    .find(|p| matches!(health_of(p), Some(HealthLevel::Queue | HealthLevel::Tools)))
            })
            .or_else(|| active.first())
        {
            if let Some(diag) = &st.diagnosis {
                self.verdict_headline
                    .set_text(format!("{} {}", diag.badge, diag.headline));
                self.verdict_detail
                    .set_text(format!("     {}", diag.detail));
            } else {
                self.verdict_headline
                    .set_text(format!("{} active", st.id.display_name()));
                self.verdict_detail.set_text("     Collecting metrics…");
            }
        } else {
            self.verdict_headline.set_text("All agents idle (last 5m)");
            self.verdict_detail
                .set_text("     No requests in the last 5 minutes");
        }

        for h in &self.providers {
            let Some(p) = snap.providers.iter().find(|x| x.id == h.id) else {
                continue;
            };
            h.submenu.set_text(provider_row_label(p));
            h.submenu
                .set_icon(Some(render_menu_icon(p.id, health_of(p), cfg)));

            if let Some(diag) = &p.diagnosis {
                h.diag.set_text(format!("{} {}", diag.badge, diag.headline));
            } else if let Some(b) = p.base_7d {
                h.diag
                    .set_text(format!("Idle · 7-day baseline: {b:.0} tok/s"));
            } else {
                h.diag.set_text("Idle · no recent activity");
            }

            let mut meta = Vec::new();
            if let Some(tt) = p.ttft_med {
                meta.push(format!("TTFT {tt:.2}s"));
            }
            if let Some(ch) = p.cache_hit_pct {
                meta.push(format!("cache {ch:.0}%"));
            }
            if p.latest_ctx_tokens > 0 {
                let pct = (p.latest_ctx_tokens as f64 / p.latest_ctx_limit.max(1) as f64) * 100.0;
                meta.push(format!(
                    "ctx {} / {} ({:.0}%)",
                    fmt_tokens(p.latest_ctx_tokens),
                    fmt_tokens(p.latest_ctx_limit),
                    pct
                ));
            }
            if p.active_sessions > 1 {
                meta.push(format!("{} sessions", p.active_sessions));
            }
            h.meta.set_text(if meta.is_empty() {
                "5m: —".to_string()
            } else {
                meta.join(" · ")
            });

            h.burn.set_text(if p.burn30_tokens > 0 {
                format!(
                    "30m burn: {} tok (~${:.2})",
                    fmt_tokens(p.burn30_tokens),
                    p.burn30_usd
                )
            } else {
                "30m burn: 0 tok".to_string()
            });

            h.tools.set_text(if p.slowest_tools.is_empty() {
                "Slowest tools (5m): none".to_string()
            } else {
                let tools_str: Vec<String> = p
                    .slowest_tools
                    .iter()
                    .map(|(n, s)| format!("{n} {s:.1}s"))
                    .collect();
                format!("Slowest tools (5m): {}", tools_str.join(" · "))
            });

            for (idx, item) in h.reqs.iter().enumerate() {
                if let Some(r) = p.last_reqs.get(idx) {
                    let spd = r
                        .tps
                        .map(|v| format!("{v:.0} t/s"))
                        .unwrap_or_else(|| "–".into());
                    let tt = r
                        .ttft
                        .map(|v| format!(" · ttft {v:.1}s"))
                        .unwrap_or_default();
                    let gap = if r.tool_sec + r.harness_sec >= 0.5 {
                        format!(" · +{:.1}s tool", r.tool_sec + r.harness_sec)
                    } else {
                        String::new()
                    };
                    item.set_text(format!(
                        "{}  {}  {}  {} tok{}{}",
                        r.time_str, r.model_short, spd, r.output_tokens, tt, gap
                    ));
                } else {
                    item.set_text("—");
                }
            }
        }

        self.total_burn.set_text(if snap.total_burn30_tokens > 0 {
            format!(
                "30m total burn: {} tok (~${:.2})",
                fmt_tokens(snap.total_burn30_tokens),
                snap.total_burn30_usd
            )
        } else {
            "30m total burn: 0 tok".to_string()
        });

        self.refresh_item.set_text(if refreshing {
            "Refreshing Reports && 7d Baselines…"
        } else {
            "Refresh Reports && 7d Baselines"
        });
        self.refresh_item.set_enabled(!refreshing);
    }
}

fn apply_tray_state(
    tray_icon: &TrayIcon,
    handles: &MenuHandles,
    snap: &LiveSnapshot,
    cfg: &TokPulseConfig,
    refreshing: bool,
) {
    let icon = render_tray_icon(snap, cfg);
    let _ = tray_icon.set_icon(Some(icon));
    #[cfg(target_os = "macos")]
    {
        // Only use monochrome template tinting when colorful icons AND health badge are off
        let use_template =
            !cfg.colorful_icons && !(cfg.show_health_badge && snap.active_provider.is_some());
        tray_icon.set_icon_as_template(use_template);
        tray_icon.set_title(Some(snap.bar_title_for(cfg)));
    }
    let _ = tray_icon.set_tooltip(Some(snap.tooltip()));
    handles.update(snap, cfg, refreshing);
}

pub fn run_tray(poll_secs_override: Option<u64>) {
    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    #[cfg(target_os = "macos")]
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    let proxy = event_loop.create_proxy();

    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        let _ = menu_proxy.send_event(UserEvent::MenuAction(ev.id.0));
    }));

    let mut initial_cfg = load_config();
    if let Some(p) = poll_secs_override {
        initial_cfg.poll_secs = p.clamp(1, 30);
    }
    let cfg_shared = Arc::new(RwLock::new(initial_cfg.clone()));

    let baselines: Arc<RwLock<HashMap<ProviderId, HashMap<String, f64>>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let refreshing = Arc::new(AtomicBool::new(false));

    // Loopback-only Settings server (started lazily on first Settings… click)
    let settings_url: Arc<RwLock<Option<String>>> = Arc::new(RwLock::new(None));

    let initial_snap = {
        let b = baselines.read().unwrap();
        collect_live_snapshot(&b)
    };

    let (initial_menu, menu_handles) = MenuHandles::build(&initial_snap, &initial_cfg);
    let icon = render_tray_icon(&initial_snap, &initial_cfg);

    #[allow(unused_mut)]
    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(initial_menu))
        .with_tooltip(initial_snap.tooltip())
        .with_icon(icon);

    #[cfg(target_os = "macos")]
    {
        let use_template = !initial_cfg.colorful_icons
            && !(initial_cfg.show_health_badge && initial_snap.active_provider.is_some());
        builder = builder
            .with_icon_as_template(use_template)
            .with_title(initial_snap.bar_title_for(&initial_cfg));
    }

    let tray_icon: TrayIcon = builder.build().expect("failed to create system tray icon");

    // Background polling thread
    let bg_baselines = Arc::clone(&baselines);
    let bg_cfg = Arc::clone(&cfg_shared);
    let bg_proxy = proxy.clone();
    std::thread::spawn(move || {
        let computed = compute_all_baselines();
        {
            let mut w = bg_baselines.write().unwrap();
            *w = computed;
        }
        let mut last_baseline = Instant::now();

        loop {
            if last_baseline.elapsed() >= Duration::from_secs(900) {
                let computed = compute_all_baselines();
                {
                    let mut w = bg_baselines.write().unwrap();
                    *w = computed;
                }
                last_baseline = Instant::now();
            }

            let snap = {
                let r = bg_baselines.read().unwrap();
                collect_live_snapshot(&r)
            };
            if bg_proxy.send_event(UserEvent::Snapshot(snap)).is_err() {
                break;
            }
            let sleep_s = bg_cfg.read().unwrap().poll_secs.max(1);
            std::thread::sleep(Duration::from_secs(sleep_s));
        }
    });

    let mut latest_snap = initial_snap;
    let mut cfg = initial_cfg;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(UserEvent::Snapshot(snap)) => {
                apply_tray_state(
                    &tray_icon,
                    &menu_handles,
                    &snap,
                    &cfg,
                    refreshing.load(Ordering::Relaxed),
                );
                latest_snap = snap;
            }
            Event::UserEvent(UserEvent::ConfigChanged(next_cfg)) => {
                cfg = next_cfg;
                apply_tray_state(
                    &tray_icon,
                    &menu_handles,
                    &latest_snap,
                    &cfg,
                    refreshing.load(Ordering::Relaxed),
                );
            }
            Event::UserEvent(UserEvent::MenuAction(id)) => {
                if id == ID_QUIT {
                    *control_flow = ControlFlow::Exit;
                } else if id == ID_OPEN_SETTINGS {
                    let mut url_guard = settings_url.write().unwrap();
                    if url_guard.is_none() {
                        let p_clone = proxy.clone();
                        *url_guard = spawn_settings_server(Arc::clone(&cfg_shared), move |next| {
                            let _ = p_clone.send_event(UserEvent::ConfigChanged(next));
                        });
                    }
                    if let Some(url) = url_guard.clone() {
                        std::thread::spawn(move || {
                            let _ = open::that(&url);
                        });
                    }
                } else if id == ID_OPEN_COMPARE {
                    std::thread::spawn(|| {
                        let cmp = report_dir().join("compare.html");
                        if !cmp.exists() {
                            regenerate_reports();
                        }
                        let _ = open::that(&cmp);
                    });
                } else if let Some(slug) = id.strip_prefix("open_report:") {
                    let slug = slug.to_string();
                    std::thread::spawn(move || {
                        let p = report_dir().join(format!("{slug}.html"));
                        if !p.exists() {
                            regenerate_reports();
                        }
                        let _ = open::that(&p);
                    });
                } else if id == ID_REFRESH_ALL && !refreshing.swap(true, Ordering::Relaxed) {
                    apply_tray_state(&tray_icon, &menu_handles, &latest_snap, &cfg, true);
                    let b_arc = Arc::clone(&baselines);
                    let r_arc = Arc::clone(&refreshing);
                    let p_clone = proxy.clone();
                    std::thread::spawn(move || {
                        let computed = compute_all_baselines();
                        {
                            let mut w = b_arc.write().unwrap();
                            *w = computed;
                        }
                        regenerate_reports();
                        r_arc.store(false, Ordering::Relaxed);
                        let snap = {
                            let r = b_arc.read().unwrap();
                            collect_live_snapshot(&r)
                        };
                        let _ = p_clone.send_event(UserEvent::Snapshot(snap));
                    });
                }
            }
            _ => {}
        }
    });
}
