use crate::live::{
    collect_live_snapshot, compute_all_baselines, fmt_tokens, LiveSnapshot, ProviderLiveState,
};
use crate::model::ProviderId;
use crate::providers::collect_provider;
use crate::report;
use serde::{Deserialize, Serialize};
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
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

#[derive(Debug)]
enum UserEvent {
    Snapshot(LiveSnapshot),
    MenuAction(String),
}

const ID_OPEN_COMPARE: &str = "open_compare";
const ID_REFRESH_ALL: &str = "refresh_all";
const ID_TOGGLE_COLOR: &str = "toggle_color";
const ID_QUIT: &str = "quit";

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrayConfig {
    #[serde(default = "default_true")]
    colorful_icon: bool,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self {
            colorful_icon: true,
        }
    }
}

fn config_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tokpulse")
        .join("config.json")
}

fn load_config() -> TrayConfig {
    let p = config_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config(cfg: &TrayConfig) {
    let p = config_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(&p, json);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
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

/// Render a crisp 32x32 RGBA brand icon for a provider (or idle pulse).
/// Supports both vibrant colorful brand icons and native monochrome template icons.
fn render_icon(provider: Option<ProviderId>, colorful: bool) -> Icon {
    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];

    for y in 0..N {
        for x in 0..N {
            // Normalized coords in [-1, 1]
            let nx = (x as f32 + 0.5) / (N as f32) * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / (N as f32) * 2.0 - 1.0;
            let t = ((nx + ny) * 0.25 + 0.5).clamp(0.0, 1.0);

            let (r, g, b): (u8, u8, u8) = if !colorful {
                if cfg!(target_os = "macos") {
                    (0, 0, 0) // Pure black template; macOS auto-tints for light/dark bar
                } else {
                    (230, 234, 240)
                }
            } else {
                match provider {
                    Some(ProviderId::Claude) => (224, 118, 82), // Warm Anthropic terracotta
                    Some(ProviderId::Gemini) => (
                        lerp_u8(66, 168, t), // Google blue -> vivid purple sparkle
                        lerp_u8(133, 85, t),
                        lerp_u8(244, 247, t),
                    ),
                    Some(ProviderId::Codex) => (16, 185, 129), // Emerald green
                    Some(ProviderId::Kimi) => (
                        lerp_u8(37, 56, t), // Cobalt -> cyan blue
                        lerp_u8(99, 189, t),
                        lerp_u8(235, 248, t),
                    ),
                    Some(ProviderId::ZCode) => (
                        lerp_u8(99, 168, t), // Indigo -> violet
                        lerp_u8(102, 85, t),
                        lerp_u8(241, 247, t),
                    ),
                    None => (
                        lerp_u8(34, 16, t), // Cyan -> emerald pulse
                        lerp_u8(211, 185, t),
                        lerp_u8(238, 129, t),
                    ),
                }
            };

            let alpha = match provider {
                Some(ProviderId::Gemini) => {
                    // 4-point sparkle star: |x|^0.55 + |y|^0.55 <= 0.88^0.55
                    let d = nx.abs().powf(0.55) + ny.abs().powf(0.55);
                    smoothstep(0.96, 0.84, d)
                }
                Some(ProviderId::Claude) => {
                    // 8-ray starburst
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
                    // Hexagon ring
                    let ax = nx.abs();
                    let ay = ny.abs();
                    let hex = (ax * 0.866025 + ay * 0.5).max(ay);
                    let outer = smoothstep(0.88, 0.78, hex);
                    let inner = smoothstep(0.42, 0.52, hex);
                    outer * inner
                }
                Some(ProviderId::Kimi) => {
                    // Bold geometric K
                    let vert = box_alpha(nx, ny, -0.58, -0.28, -0.78, 0.78);
                    let upper = seg_alpha(nx, ny, -0.32, 0.02, 0.56, -0.74, 0.15);
                    let lower = seg_alpha(nx, ny, -0.22, -0.06, 0.58, 0.76, 0.15);
                    vert.max(upper).max(lower)
                }
                Some(ProviderId::ZCode) => {
                    // Bold geometric Z
                    let top = box_alpha(nx, ny, -0.62, 0.62, -0.76, -0.48);
                    let bot = box_alpha(nx, ny, -0.62, 0.62, 0.48, 0.76);
                    let diag = seg_alpha(nx, ny, 0.54, -0.58, -0.54, 0.58, 0.15);
                    top.max(bot).max(diag)
                }
                None => {
                    // Heartbeat / pulse wave
                    let s1 = seg_alpha(nx, ny, -0.82, 0.08, -0.38, 0.08, 0.11);
                    let s2 = seg_alpha(nx, ny, -0.38, 0.08, -0.14, -0.66, 0.11);
                    let s3 = seg_alpha(nx, ny, -0.14, -0.66, 0.16, 0.66, 0.11);
                    let s4 = seg_alpha(nx, ny, 0.16, 0.66, 0.40, 0.08, 0.11);
                    let s5 = seg_alpha(nx, ny, 0.40, 0.08, 0.82, 0.08, 0.11);
                    s1.max(s2).max(s3).max(s4).max(s5)
                }
            };

            let idx = (y * N + x) * 4;
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }

    Icon::from_rgba(rgba, N as u32, N as u32).expect("valid 32x32 RGBA icon")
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

fn provider_row_label(p: &ProviderLiveState, is_primary: bool) -> String {
    let mark = if is_primary { "● " } else { "  " };
    if p.active {
        let spd = p
            .last_tps
            .or(p.win5_tps)
            .map(|v| format!("{v:.0}"))
            .unwrap_or_else(|| "–".into());
        let eff = p
            .win5_eff
            .map(|v| format!("{v:.0} eff"))
            .unwrap_or_else(|| "– eff".into());
        let pr = p
            .prompt_tps_med
            .map(|v| format!(" · {:.0}k/s", v / 1e3))
            .unwrap_or_default();
        format!(
            "{mark}{} {} — {spd} · {eff}{pr}",
            p.id.glyph(),
            p.id.display_name()
        )
    } else if let Some(b) = p.base_7d {
        format!(
            "{mark}{} {} — idle ({b:.0} 7d base)",
            p.id.glyph(),
            p.id.display_name()
        )
    } else {
        format!("{mark}{} {} — idle", p.id.glyph(), p.id.display_name())
    }
}

fn build_menu(snap: &LiveSnapshot, refreshing: bool, colorful: bool) -> Menu {
    let menu = Menu::new();

    // 1. Top Bottleneck Diagnosis verdict
    if let Some(st) = snap.active_state() {
        if let Some(diag) = &st.diagnosis {
            let h = MenuItem::new(format!("{} {}", diag.badge, diag.headline), false, None);
            let d = MenuItem::new(format!("    {}", diag.detail), false, None);
            let _ = menu.append(&h);
            let _ = menu.append(&d);
        } else {
            let h = MenuItem::new(
                format!("{} {} active", st.id.glyph(), st.id.display_name()),
                false,
                None,
            );
            let _ = menu.append(&h);
        }
    } else {
        let h = MenuItem::new("⚡ All agents idle (last 5m)", false, None);
        let _ = menu.append(&h);
    }

    let _ = menu.append(&PredefinedMenuItem::separator());

    // 2. Grouped Provider Submenus
    for p in &snap.providers {
        let is_primary = snap.active_provider == Some(p.id);
        let sub = Submenu::new(provider_row_label(p, is_primary), true);

        if let Some(diag) = &p.diagnosis {
            let _ = sub.append(&MenuItem::new(
                format!("{} {}", diag.badge, diag.headline),
                false,
                None,
            ));
        }

        // 5-min TTFT / Cache / Context line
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
        if !meta.is_empty() {
            let _ = sub.append(&MenuItem::new(meta.join(" · "), false, None));
        }

        // 30-min Burn
        if p.burn30_tokens > 0 {
            let _ = sub.append(&MenuItem::new(
                format!(
                    "30m burn: {} tok (~${:.2})",
                    fmt_tokens(p.burn30_tokens),
                    p.burn30_usd
                ),
                false,
                None,
            ));
        }

        // Slowest tools (5m)
        if !p.slowest_tools.is_empty() {
            let tools_str: Vec<String> = p
                .slowest_tools
                .iter()
                .map(|(n, s)| format!("{n} {s:.1}s"))
                .collect();
            let _ = sub.append(&MenuItem::new(
                format!("Slowest tools (5m): {}", tools_str.join(" · ")),
                false,
                None,
            ));
        }

        // Last 5 requests
        if !p.last_reqs.is_empty() {
            let _ = sub.append(&PredefinedMenuItem::separator());
            let _ = sub.append(&MenuItem::new("Recent requests:", false, None));
            for r in &p.last_reqs {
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
                let _ = sub.append(&MenuItem::new(
                    format!(
                        "{}  {}  {}  {} tok{}{}",
                        r.time_str, r.model_short, spd, r.output_tokens, tt, gap
                    ),
                    false,
                    None,
                ));
            }
        }

        let _ = sub.append(&PredefinedMenuItem::separator());
        let open_id = MenuId::new(format!("open_report:{}", p.id.slug()));
        let _ = sub.append(&MenuItem::with_id(
            open_id,
            format!("Open {} HTML Report…", p.id.display_name()),
            true,
            None,
        ));

        let _ = menu.append(&sub);
    }

    // 3. Total 30-min Burn
    let _ = menu.append(&PredefinedMenuItem::separator());
    let burn_line = if snap.total_burn30_tokens > 0 {
        format!(
            "30m total burn: {} tok (~${:.2})",
            fmt_tokens(snap.total_burn30_tokens),
            snap.total_burn30_usd
        )
    } else {
        "30m total burn: 0 tok".to_string()
    };
    let _ = menu.append(&MenuItem::new(burn_line, false, None));

    // 4. Actions
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id(
        MenuId::new(ID_OPEN_COMPARE),
        "Open All-Providers Comparison…",
        true,
        None,
    ));
    let refresh_label = if refreshing {
        "Refreshing Reports & 7d Baselines…"
    } else {
        "Refresh Reports & 7d Baselines"
    };
    let _ = menu.append(&MenuItem::with_id(
        MenuId::new(ID_REFRESH_ALL),
        refresh_label,
        !refreshing,
        None,
    ));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&CheckMenuItem::with_id(
        MenuId::new(ID_TOGGLE_COLOR),
        "Colorful Menu Bar Icon",
        true,
        colorful,
        None,
    ));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id(
        MenuId::new(ID_QUIT),
        "Quit TokPulse",
        true,
        None,
    ));

    menu
}

pub fn run_tray(poll_secs: u64) {
    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    #[cfg(target_os = "macos")]
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    let proxy = event_loop.create_proxy();

    // Forward menu clicks to the event loop
    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        let _ = menu_proxy.send_event(UserEvent::MenuAction(ev.id.0));
    }));

    let baselines: Arc<RwLock<HashMap<ProviderId, HashMap<String, f64>>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let refreshing = Arc::new(AtomicBool::new(false));

    let mut cfg = load_config();

    // Initial fast snapshot so tray appears immediately
    let initial_snap = {
        let b = baselines.read().unwrap();
        collect_live_snapshot(&b)
    };

    let initial_menu = build_menu(&initial_snap, false, cfg.colorful_icon);
    let icon = render_icon(initial_snap.active_provider, cfg.colorful_icon);

    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(initial_menu))
        .with_tooltip(initial_snap.tooltip())
        .with_icon(icon);

    #[cfg(target_os = "macos")]
    {
        builder = builder
            .with_icon_as_template(!cfg.colorful_icon)
            .with_title(initial_snap.bar_title());
    }

    let tray_icon: TrayIcon = builder.build().expect("failed to create system tray icon");

    // Background polling thread: fast recent poll every `poll_secs`, full 7d baseline every 15 min
    let bg_baselines = Arc::clone(&baselines);
    let bg_proxy = proxy.clone();
    std::thread::spawn(move || {
        // Compute initial 7d baselines right away in background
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
            std::thread::sleep(Duration::from_secs(poll_secs.max(1)));
        }
    });

    let mut last_provider = initial_snap.active_provider;
    let mut latest_snap = initial_snap;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(UserEvent::Snapshot(snap)) => {
                if snap.active_provider != last_provider {
                    let _ = tray_icon
                        .set_icon(Some(render_icon(snap.active_provider, cfg.colorful_icon)));
                    #[cfg(target_os = "macos")]
                    tray_icon.set_icon_as_template(!cfg.colorful_icon);
                    last_provider = snap.active_provider;
                }
                #[cfg(target_os = "macos")]
                tray_icon.set_title(Some(snap.bar_title()));
                let _ = tray_icon.set_tooltip(Some(snap.tooltip()));
                let menu = build_menu(&snap, refreshing.load(Ordering::Relaxed), cfg.colorful_icon);
                tray_icon.set_menu(Some(Box::new(menu)));
                latest_snap = snap;
            }
            Event::UserEvent(UserEvent::MenuAction(id)) => {
                if id == ID_QUIT {
                    *control_flow = ControlFlow::Exit;
                } else if id == ID_TOGGLE_COLOR {
                    cfg.colorful_icon = !cfg.colorful_icon;
                    save_config(&cfg);
                    let _ = tray_icon.set_icon(Some(render_icon(
                        latest_snap.active_provider,
                        cfg.colorful_icon,
                    )));
                    #[cfg(target_os = "macos")]
                    tray_icon.set_icon_as_template(!cfg.colorful_icon);
                    let menu = build_menu(
                        &latest_snap,
                        refreshing.load(Ordering::Relaxed),
                        cfg.colorful_icon,
                    );
                    tray_icon.set_menu(Some(Box::new(menu)));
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
                    let menu = build_menu(&latest_snap, true, cfg.colorful_icon);
                    tray_icon.set_menu(Some(Box::new(menu)));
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
