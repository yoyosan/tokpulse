use crate::config::{load_config, ThemeMode, TokPulseConfig};
use crate::live::{
    collect_live_snapshot, compute_all_baselines, fmt_tokens, LiveSnapshot, ProviderLiveState,
};
use crate::model::ProviderId;
use crate::notify::AlertManager;
use crate::report;
use crate::settings::spawn_settings_server;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
#[cfg(not(target_os = "linux"))]
use tao::event::Event;
#[cfg(not(target_os = "linux"))]
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
#[cfg(target_os = "macos")]
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::accelerator::{Accelerator, Code, Modifiers};
#[cfg(not(target_os = "macos"))]
use tray_icon::menu::Icon as MenuIcon;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon as TrayIconImg, TrayIcon, TrayIconBuilder};

#[derive(Debug)]
enum UserEvent {
    Snapshot(LiveSnapshot),
    ConfigChanged(TokPulseConfig),
    MenuAction(String),
}

#[derive(Clone)]
struct EventSender {
    #[cfg(target_os = "linux")]
    tx: std::sync::mpsc::Sender<UserEvent>,
    #[cfg(not(target_os = "linux"))]
    proxy: EventLoopProxy<UserEvent>,
}

impl EventSender {
    fn send_event(&self, ev: UserEvent) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.tx.send(ev).is_ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.proxy.send_event(ev).is_ok()
        }
    }
}

const ID_OPEN_COMPARE: &str = "open_compare";
const ID_REFRESH_ALL: &str = "refresh_all";
const ID_OPEN_SETTINGS: &str = "open_settings";
const ID_HIDE_TRAY: &str = "hide_tray";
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
        "cache_miss_prefill" | "provider_queue" => HealthLevel::Queue,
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
    crate::db::state_dir().join("reports")
}

fn is_report_stale(p: &PathBuf) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return true;
    };
    let Ok(mt) = meta.modified() else {
        return true;
    };
    mt.elapsed()
        .map(|age| age > Duration::from_secs(300))
        .unwrap_or(true)
}

fn regenerate_reports(full_sync: bool) -> PathBuf {
    let dir = report_dir();
    let _ = report::regenerate_all_reports(&dir, full_sync);
    #[cfg(target_os = "macos")]
    crate::macos_menu::trim_heap();
    dir
}

fn max_activity_ts(snap: &LiveSnapshot) -> f64 {
    snap.providers
        .iter()
        .map(|p| p.latest_end)
        .fold(0.0_f64, f64::max)
}

fn max_activity_ts(snap: &LiveSnapshot) -> f64 {
    snap.providers
        .iter()
        .map(|p| p.latest_end)
        .fold(0.0_f64, f64::max)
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
    cfg: &TokPulseConfig,
) {
    let dark_palette = matches!(cfg.theme, ThemeMode::Dark);
    for ly in 0..size {
        for lx in 0..size {
            let nx = (lx as f32 + 0.5) / (size as f32) * 2.0 - 1.0;
            let ny = (ly as f32 + 0.5) / (size as f32) * 2.0 - 1.0;
            let t = ((nx + ny) * 0.25 + 0.5).clamp(0.0, 1.0);

            let (mut r, mut g, mut b): (u8, u8, u8) = if !cfg.colorful_icons {
                if dark_palette {
                    (235, 238, 244)
                } else {
                    (0, 0, 0)
                }
            } else if dark_palette {
                // Lifted high-contrast palette for Dark menu bars
                match provider {
                    Some(ProviderId::Claude) => (240, 140, 104),
                    Some(ProviderId::Gemini) => (
                        lerp_u8(96, 192, t),
                        lerp_u8(165, 132, t),
                        lerp_u8(250, 252, t),
                    ),
                    Some(ProviderId::Codex) => (52, 211, 153),
                    Some(ProviderId::DeepSeek) => (
                        lerp_u8(96, 129, t),
                        lerp_u8(140, 175, t),
                        lerp_u8(255, 255, t),
                    ),
                    Some(ProviderId::Kimi) => (
                        lerp_u8(96, 56, t),
                        lerp_u8(165, 189, t),
                        lerp_u8(250, 248, t),
                    ),
                    Some(ProviderId::ZCode) => (
                        lerp_u8(129, 192, t),
                        lerp_u8(140, 132, t),
                        lerp_u8(248, 252, t),
                    ),
                    Some(ProviderId::OpenCode) => (45, 212, 191),
                    None => (
                        lerp_u8(56, 52, t),
                        lerp_u8(189, 211, t),
                        lerp_u8(248, 153, t),
                    ),
                }
            } else {
                // Balanced WCAG-verified palette for Light & System menu bars
                match provider {
                    Some(ProviderId::Claude) => (208, 96, 56),
                    Some(ProviderId::Gemini) => (
                        lerp_u8(46, 152, t),
                        lerp_u8(112, 74, t),
                        lerp_u8(238, 240, t),
                    ),
                    Some(ProviderId::Codex) => (10, 158, 108),
                    Some(ProviderId::DeepSeek) => (
                        lerp_u8(62, 92, t),
                        lerp_u8(98, 134, t),
                        lerp_u8(246, 254, t),
                    ),
                    Some(ProviderId::Kimi) => (
                        lerp_u8(37, 46, t),
                        lerp_u8(99, 168, t),
                        lerp_u8(235, 242, t),
                    ),
                    Some(ProviderId::ZCode) => (
                        lerp_u8(82, 146, t),
                        lerp_u8(86, 76, t),
                        lerp_u8(232, 240, t),
                    ),
                    Some(ProviderId::OpenCode) => (13, 148, 136),
                    None => (
                        lerp_u8(12, 14, t),
                        lerp_u8(154, 174, t),
                        lerp_u8(224, 122, t),
                    ),
                }
            };

            let mut alpha = match provider {
                Some(ProviderId::Gemini) => {
                    let d = nx.abs().powf(0.60) + ny.abs().powf(0.60);
                    smoothstep(1.02, 0.90, d)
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
                Some(ProviderId::DeepSeek) => {
                    // Bold geometric D
                    let stem = box_alpha(nx, ny, -0.60, -0.32, -0.76, 0.76);
                    let top = box_alpha(nx, ny, -0.58, 0.06, -0.76, -0.50);
                    let bot = box_alpha(nx, ny, -0.58, 0.06, 0.50, 0.76);
                    let rx = (nx - 0.02).max(0.0);
                    let arc_r = (rx * rx / (0.64 * 0.64) + ny * ny / (0.76 * 0.76)).sqrt();
                    let arc = if nx >= -0.02 {
                        smoothstep(1.06, 0.94, arc_r) * smoothstep(0.56, 0.68, arc_r)
                    } else {
                        0.0
                    };
                    stem.max(top).max(bot).max(arc)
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
                Some(ProviderId::OpenCode) => {
                    // Clean terminal frame + chevron `>`
                    let outer = box_alpha(nx, ny, -0.76, 0.76, -0.76, 0.76);
                    let inner = box_alpha(nx, ny, -0.54, 0.54, -0.54, 0.54);
                    let frame = outer * (1.0 - inner);
                    let c1 = seg_alpha(nx, ny, -0.28, -0.26, 0.06, 0.0, 0.11);
                    let c2 = seg_alpha(nx, ny, 0.06, 0.0, -0.28, 0.26, 0.11);
                    let bar = box_alpha(nx, ny, 0.14, 0.42, 0.16, 0.30);
                    frame.max(c1).max(c2).max(bar)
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
            if cfg.show_health_badge {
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
            blend_px(rgba, idx, r, g, b, alpha);
        }
    }
}

#[cfg(target_os = "macos")]
fn render_menu_rgba(
    provider: ProviderId,
    health: Option<HealthLevel>,
    cfg: &TokPulseConfig,
) -> (Vec<u8>, u32, u32) {
    const N: usize = 36;
    let mut rgba = vec![0u8; N * N * 4];
    draw_brand_glyph(&mut rgba, N, 0, 0, N, Some(provider), health, cfg);
    (rgba, N as u32, N as u32)
}

#[cfg(not(target_os = "macos"))]
fn render_menu_icon(
    provider: ProviderId,
    health: Option<HealthLevel>,
    cfg: &TokPulseConfig,
) -> MenuIcon {
    const N: usize = 36;
    let mut rgba = vec![0u8; N * N * 4];
    draw_brand_glyph(&mut rgba, N, 0, 0, N, Some(provider), health, cfg);
    MenuIcon::from_rgba(rgba, N as u32, N as u32).expect("valid 36x36 menu icon")
}

/// Minimum Euclidean distance from point `(px, py)` to line segment `(ax, ay)-(bx, by)`.
#[cfg(any(not(target_os = "macos"), test))]
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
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
    let dx = px - (ax + t * vx);
    let dy = py - (ay + t * vy);
    (dx * dx + dy * dy).sqrt()
}

/// Minimum distance from `(px, py)` to a smooth polyline sampled along a cubic Bezier curve.
#[cfg(any(not(target_os = "macos"), test))]
#[allow(clippy::too_many_arguments)]
fn sd_cubic(
    px: f32,
    py: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    x3: f32,
    y3: f32,
) -> f32 {
    const STEPS: usize = 12;
    let mut best = f32::MAX;
    let mut prev_x = x0;
    let mut prev_y = y0;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        let nx = u2 * u * x0 + 3.0 * u2 * t * x1 + 3.0 * u * t2 * x2 + t2 * t * x3;
        let ny = u2 * u * y0 + 3.0 * u2 * t * y1 + 3.0 * u * t2 * y2 + t2 * t * y3;
        best = best.min(sd_segment(px, py, prev_x, prev_y, nx, ny));
        prev_x = nx;
        prev_y = ny;
    }
    best
}

/// Minimum Euclidean distance in pixel space to a smooth geometric sans-serif digit
/// inside a box of size `(w, h)` with local pixel coordinates `(px, py)` in `[0, w] x [0, h]`.
#[cfg(any(not(target_os = "macos"), test))]
fn sd_digit_px(ch: char, px: f32, py: f32, w: f32, h: f32) -> f32 {
    let seg =
        |x0: f32, y0: f32, x1: f32, y1: f32| sd_segment(px, py, x0 * w, y0 * h, x1 * w, y1 * h);
    let cub = |x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32| {
        sd_cubic(
            px,
            py,
            x0 * w,
            y0 * h,
            x1 * w,
            y1 * h,
            x2 * w,
            y2 * h,
            x3 * w,
            y3 * h,
        )
    };
    match ch {
        '0' => {
            // Smooth stadium / rounded-rect ring in exact pixel space
            let cx = 0.50 * w;
            let cy = 0.50 * h;
            let rx = 0.36 * w;
            let ry = 0.42 * h;
            let rad = (0.34 * w).min(ry);
            let qx = (px - cx).abs() - (rx - rad);
            let qy = (py - cy).abs() - (ry - rad);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            (outside + inside - rad).abs()
        }
        '1' => {
            let stem = seg(0.56, 0.08, 0.56, 0.92);
            let flag = seg(0.26, 0.24, 0.56, 0.08);
            let base = seg(0.30, 0.92, 0.80, 0.92);
            stem.min(flag).min(base)
        }
        '2' => {
            let arch = cub(0.16, 0.28, 0.16, 0.03, 0.86, 0.03, 0.84, 0.30);
            let diag = cub(0.84, 0.30, 0.82, 0.52, 0.42, 0.72, 0.15, 0.92);
            let base = seg(0.15, 0.92, 0.87, 0.92);
            arch.min(diag).min(base)
        }
        '3' => {
            let top = cub(0.18, 0.22, 0.22, 0.03, 0.86, 0.04, 0.82, 0.28);
            let mid_in = cub(0.82, 0.28, 0.80, 0.44, 0.62, 0.48, 0.40, 0.48);
            let mid_out = cub(0.40, 0.48, 0.68, 0.48, 0.88, 0.55, 0.86, 0.73);
            let bot = cub(0.86, 0.73, 0.84, 0.96, 0.22, 0.97, 0.15, 0.78);
            top.min(mid_in).min(mid_out).min(bot)
        }
        '4' => {
            let diag = seg(0.68, 0.08, 0.14, 0.66);
            let bar = seg(0.14, 0.66, 0.88, 0.66);
            let stem = seg(0.68, 0.08, 0.68, 0.92);
            diag.min(bar).min(stem)
        }
        '5' => {
            let top = seg(0.22, 0.09, 0.82, 0.09);
            let left = seg(0.22, 0.09, 0.18, 0.46);
            let bowl_top = cub(0.18, 0.46, 0.36, 0.36, 0.88, 0.38, 0.86, 0.67);
            let bowl_bot = cub(0.86, 0.67, 0.84, 0.96, 0.26, 0.97, 0.15, 0.79);
            top.min(left).min(bowl_top).min(bowl_bot)
        }
        '6' => {
            let top = cub(0.78, 0.16, 0.62, 0.02, 0.16, 0.08, 0.15, 0.56);
            let bowl_l = cub(0.15, 0.56, 0.14, 0.96, 0.86, 0.96, 0.86, 0.66);
            let bowl_r = cub(0.86, 0.66, 0.86, 0.38, 0.20, 0.38, 0.15, 0.62);
            top.min(bowl_l).min(bowl_r)
        }
        '7' => {
            let top = seg(0.14, 0.09, 0.86, 0.09);
            let diag = cub(0.86, 0.09, 0.70, 0.36, 0.46, 0.64, 0.34, 0.92);
            top.min(diag)
        }
        '8' => {
            let t_l = cub(0.50, 0.07, 0.14, 0.07, 0.14, 0.46, 0.50, 0.46);
            let t_r = cub(0.50, 0.07, 0.86, 0.07, 0.86, 0.46, 0.50, 0.46);
            let b_l = cub(0.50, 0.46, 0.10, 0.46, 0.10, 0.93, 0.50, 0.93);
            let b_r = cub(0.50, 0.46, 0.90, 0.46, 0.90, 0.93, 0.50, 0.93);
            t_l.min(t_r).min(b_l).min(b_r)
        }
        '9' => {
            let bot = cub(0.22, 0.84, 0.38, 0.98, 0.84, 0.92, 0.85, 0.44);
            let bowl_r = cub(0.85, 0.44, 0.86, 0.04, 0.14, 0.04, 0.14, 0.34);
            let bowl_l = cub(0.14, 0.34, 0.14, 0.62, 0.80, 0.62, 0.85, 0.38);
            bot.min(bowl_r).min(bowl_l)
        }
        _ => f32::MAX,
    }
}

/// Alpha-blends a foreground RGBA color over the existing pixel in `rgba`.
fn blend_px(rgba: &mut [u8], idx: usize, r: u8, g: u8, b: u8, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let dst_a = rgba[idx + 3] as f32 / 255.0;
    let out_a = a + dst_a * (1.0 - a);
    if out_a <= 0.001 {
        return;
    }
    let blend = |src: u8, dst: u8| -> u8 {
        ((src as f32 * a + dst as f32 * dst_a * (1.0 - a)) / out_a)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    rgba[idx] = blend(r, rgba[idx]);
    rgba[idx + 1] = blend(g, rgba[idx + 1]);
    rgba[idx + 2] = blend(b, rgba[idx + 2]);
    rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Draws a crisp anti-aliased circular badge with a subtle clear halo cutout so it separates
/// cleanly from any underlying brand glyph.
#[cfg(any(not(target_os = "macos"), test))]
fn draw_corner_dot(
    rgba: &mut [u8],
    canvas_w: usize,
    cx: f32,
    cy: f32,
    dot_r: f32,
    halo_r: f32,
    rgb: (u8, u8, u8),
) {
    let x_min = (cx - halo_r - 1.0).floor().max(0.0) as usize;
    let x_max = (cx + halo_r + 1.0).ceil().min(canvas_w as f32) as usize;
    let y_min = (cy - halo_r - 1.0).floor().max(0.0) as usize;
    let y_max = (cy + halo_r + 1.0).ceil().min(canvas_w as f32) as usize;
    for py in y_min..y_max {
        for px in x_min..x_max {
            let dist = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
            if dist < halo_r {
                let idx = (py * canvas_w + px) * 4;
                if dist <= dot_r + 0.8 {
                    let a = smoothstep(dot_r + 0.8, dot_r - 0.6, dist);
                    blend_px(rgba, idx, rgb.0, rgb.1, rgb.2, a);
                } else {
                    let cut = smoothstep(halo_r - 1.2, halo_r, dist);
                    rgba[idx + 3] = ((rgba[idx + 3] as f32) * cut) as u8;
                }
            }
        }
    }
}

/// Renders a crisp 64×64 square tray icon for Linux & Windows system trays:
/// - When 2+ models are active and `multi_model_bar` is enabled, auto-cycles cleanly across
///   each active model on every poll tick (`cycle_idx`) so every model gets a bold, uncrowded
///   full-size glyph + its exact TPS + health dot.
/// - Default (`tray_icon_tps = false`): full-frame 64×64 brand glyph + bottom-right health dot.
/// - Optional (`tray_icon_tps = true`): large 60×60 brand glyph + top-right health dot + bottom TPS pill.
#[cfg(any(not(target_os = "macos"), test))]
fn render_square_icon_rgba(
    snap: &LiveSnapshot,
    cfg: &TokPulseConfig,
    cycle_idx: usize,
) -> (Vec<u8>, u32, u32) {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    let active = snap.active_providers();

    if active.is_empty() {
        draw_brand_glyph(&mut rgba, N, 0, 0, N, None, None, cfg);
        return (rgba, N as u32, N as u32);
    }

    let is_multi = cfg.multi_model_bar && active.len() >= 2;
    let slot = if is_multi {
        cycle_idx % active.len()
    } else {
        0
    };
    let shown = active[slot];

    if !cfg.tray_icon_tps {
        draw_brand_glyph(&mut rgba, N, 0, 0, N, Some(shown.id), health_of(shown), cfg);
        return (rgba, N as u32, N as u32);
    }

    // Full-size brand glyph (60x60) so the model icon stays bold & recognizable at 16–24px
    // taskbar sizes, with a single top-right health dot and bottom TPS pill.
    draw_brand_glyph(&mut rgba, N, 2, 0, 60, Some(shown.id), None, cfg);
    if cfg.show_health_badge {
        if let Some(hl) = health_of(shown) {
            draw_corner_dot(&mut rgba, N, 54.5, 9.5, 7.0, 9.2, health_rgb(hl));
        }
    }

    // Bottom overlay: compact anti-aliased dark pill + smooth geometric sans-serif TPS digits
    let speed = shown
        .win5_tps
        .or(shown.last_tps)
        .map(|v| format!("{}", (v.round() as u64).min(999)))
        .unwrap_or_default();

    if !speed.is_empty() {
        let pill_x0 = 2.0_f32;
        let pill_x1 = 62.0_f32;
        let pill_y0 = 38.0_f32;
        let pill_y1 = 63.5_f32;
        let rad = 6.5_f32;

        for py in 37..N {
            for px in 1..(N - 1) {
                let fx = px as f32 + 0.5;
                let fy = py as f32 + 0.5;
                let cx = fx.clamp(pill_x0 + rad, pill_x1 - rad);
                let cy = fy.clamp(pill_y0 + rad, pill_y1 - rad);
                let dist = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt() - rad;
                if dist < 1.0 {
                    let fill_a = smoothstep(0.65, -0.55, dist);
                    let idx = (py * N + px) * 4;
                    blend_px(&mut rgba, idx, 16, 19, 25, fill_a * 0.96);
                    // Crisp 1px subtle border for contrast on both light and dark panels
                    let border_a = smoothstep(0.65, -0.35, dist) * smoothstep(-1.7, -0.55, dist);
                    if border_a > 0.01 {
                        blend_px(&mut rgba, idx, 148, 163, 184, border_a * 0.40);
                    }
                }
            }
        }

        let chars: Vec<char> = speed.chars().collect();
        let (digit_w, digit_h, gap, stroke_px) = match chars.len() {
            1 => (15.5_f32, 18.5_f32, 0.0_f32, 1.95_f32),
            2 => (15.0_f32, 18.5_f32, 3.0_f32, 1.90_f32),
            _ => (13.5_f32, 17.5_f32, 2.2_f32, 1.70_f32),
        };
        let total_w = chars.len() as f32 * digit_w + (chars.len().saturating_sub(1) as f32) * gap;
        let start_x = (N as f32 - total_w) * 0.5;
        let start_y = pill_y0 + ((pill_y1 - pill_y0) - digit_h) * 0.5;

        for (ci, ch) in chars.iter().enumerate() {
            let ox = start_x + ci as f32 * (digit_w + gap);
            let x_min = (ox - 3.0).floor().max(0.0) as usize;
            let x_max = (ox + digit_w + 3.0).ceil().min(N as f32) as usize;
            let y_min = (start_y - 3.0).floor().max(0.0) as usize;
            let y_max = (start_y + digit_h + 3.0).ceil().min(N as f32) as usize;
            for py in y_min..y_max {
                for px in x_min..x_max {
                    let lx = px as f32 + 0.5 - ox;
                    let ly = py as f32 + 0.5 - start_y;
                    let d_px = sd_digit_px(*ch, lx, ly, digit_w, digit_h);
                    let a = smoothstep(stroke_px + 0.65, stroke_px - 0.55, d_px);
                    if a > 0.01 {
                        let idx = (py * N + px) * 4;
                        blend_px(&mut rgba, idx, 255, 255, 255, a);
                    }
                }
            }
        }
    }

    (rgba, N as u32, N as u32)
}

/// Renders the system tray icon:
/// - macOS: 32×32 single glyph or 68×32 dual glyph (paired with native menu bar text).
/// - Linux & Windows: clean 64×64 square brand icon + health dot (pair with `tokpulse plasma install` on KDE).
fn render_tray_icon(snap: &LiveSnapshot, cfg: &TokPulseConfig, cycle_idx: usize) -> TrayIconImg {
    #[cfg(not(target_os = "macos"))]
    {
        let (rgba, w, h) = render_square_icon_rgba(snap, cfg, cycle_idx);
        TrayIconImg::from_rgba(rgba, w, h).expect("valid 64x64 tray icon")
    }

    #[cfg(target_os = "macos")]
    {
        let _ = cycle_idx;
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
                cfg,
            );
            draw_brand_glyph(
                &mut rgba,
                W,
                36,
                0,
                H,
                Some(active[1].id),
                health_of(active[1]),
                cfg,
            );
            return TrayIconImg::from_rgba(rgba, W as u32, H as u32)
                .expect("valid 68x32 dual icon");
        }

        const N: usize = 32;
        let mut rgba = vec![0u8; N * N * 4];
        let (prov, hl) = if let Some(st) = active.first() {
            (Some(st.id), health_of(st))
        } else {
            (None, None)
        };
        draw_brand_glyph(&mut rgba, N, 0, 0, N, prov, hl, cfg);
        TrayIconImg::from_rgba(rgba, N as u32, N as u32).expect("valid 32x32 tray icon")
    }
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

/// Clean, pixel-aligned provider label (real colorful brand icon + health dot attached via `Submenu::set_icon`).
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
        format!("{}  —  idle · {b:.0} 7d", p.id.display_name())
    } else {
        format!("{}  —  idle", p.id.display_name())
    }
}

fn cmd_mod() -> Modifiers {
    #[cfg(target_os = "macos")]
    {
        Modifiers::META
    }
    #[cfg(not(target_os = "macos"))]
    {
        Modifiers::CONTROL
    }
}

fn populate_provider_submenu(sub: &Submenu, p: &ProviderLiveState) {
    while sub.remove_at(0).is_some() {}

    if p.active {
        if let Some(diag) = &p.diagnosis {
            let _ = sub.append(&MenuItem::new(
                format!("{} {}", diag.badge, diag.headline),
                false,
                None,
            ));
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
        if !meta.is_empty() {
            let _ = sub.append(&MenuItem::new(
                format!("5m: {}", meta.join(" · ")),
                false,
                None,
            ));
        }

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
    } else {
        let idle_line = if let Some(b) = p.base_7d {
            format!("Idle in last 5 min · 7-day baseline: {b:.0} tok/s")
        } else {
            "Idle in last 5 min".to_string()
        };
        let _ = sub.append(&MenuItem::new(idle_line, false, None));
    }

    let _ = sub.append(&PredefinedMenuItem::separator());
    let open_id = MenuId::new(format!("open_report:{}", p.id.slug()));
    let _ = sub.append(&MenuItem::with_id(
        open_id,
        format!("Open {} HTML Report…", p.id.display_name()),
        true,
        None,
    ));
}

struct ProviderMenuHandles {
    id: ProviderId,
    #[cfg(target_os = "macos")]
    menu_index: isize,
    submenu: Submenu,
    last_row_key: String,
    last_digest: String,
}

struct MenuHandles {
    #[cfg(target_os = "macos")]
    ns_menu_ptr: *mut std::ffi::c_void,
    visible_providers: Vec<ProviderId>,
    widget_active: bool,
    last_tray_icon_key: String,
    verdict_headline: MenuItem,
    verdict_detail: MenuItem,
    providers: Vec<ProviderMenuHandles>,
    total_burn: MenuItem,
    block_line: MenuItem,
    refresh_item: MenuItem,
}

fn apply_submenu_row(
    #[cfg(target_os = "macos")] ns_menu_ptr: *mut std::ffi::c_void,
    #[cfg(target_os = "macos")] menu_index: isize,
    sub: &Submenu,
    p: &ProviderLiveState,
    cfg: &TokPulseConfig,
) {
    let label = provider_row_label(p);
    let health = health_of(p);
    #[cfg(target_os = "macos")]
    {
        sub.set_text(&label);
        let (rgba, w, h) = render_menu_rgba(p.id, health, cfg);
        let use_template = !cfg.colorful_icons && !(cfg.show_health_badge && health.is_some());
        crate::macos_menu::set_submenu_inline_icon_title(
            ns_menu_ptr,
            menu_index,
            &rgba,
            w,
            h,
            use_template,
            &label,
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        sub.set_text(&label);
        let icon = render_menu_icon(p.id, health, cfg);
        sub.set_icon(Some(icon));
    }
}

fn enabled_provider_names(cfg: &TokPulseConfig) -> String {
    let names: Vec<&str> = ProviderId::ALL
        .iter()
        .copied()
        .filter(|id| cfg.is_provider_enabled(*id))
        .map(|id| id.display_name())
        .collect();
    if names.is_empty() {
        "No providers enabled (open Settings…)".to_string()
    } else {
        format!("Monitoring {}", names.join(" · "))
    }
}

impl MenuHandles {
    fn build(snap: &LiveSnapshot, cfg: &TokPulseConfig, widget_active: bool) -> (Menu, Self) {
        let filtered = snap.filtered_for(cfg);
        let menu = Menu::new();
        let m = cmd_mod();

        let verdict_headline = MenuItem::new("⚡ All agents idle (last 5 min)", false, None);
        let verdict_detail =
            MenuItem::new(format!("     {}", enabled_provider_names(cfg)), false, None);
        let _ = menu.append(&verdict_headline);
        let _ = menu.append(&verdict_detail);
        let _ = menu.append(&PredefinedMenuItem::separator());

        let mut visible_providers = Vec::new();
        let mut providers = Vec::with_capacity(filtered.providers.len());
        for (idx, p) in filtered.providers.iter().enumerate() {
            let _ = idx;
            visible_providers.push(p.id);
            let submenu = Submenu::new(provider_row_label(p), true);
            populate_provider_submenu(&submenu, p);
            let _ = menu.append(&submenu);
            providers.push(ProviderMenuHandles {
                id: p.id,
                #[cfg(target_os = "macos")]
                menu_index: 3 + idx as isize,
                submenu,
                last_row_key: String::new(),
                last_digest: String::new(),
            });
        }

        let _ = menu.append(&PredefinedMenuItem::separator());
        let total_burn = MenuItem::new("30m total burn: 0 tok", false, None);
        let block_line = MenuItem::new("5h block: idle", false, None);
        let _ = menu.append(&total_burn);
        let _ = menu.append(&block_line);

        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id(
            MenuId::new(ID_OPEN_COMPARE),
            "Open All-Providers Comparison…",
            true,
            Some(Accelerator::new(m, Code::KeyC)),
        ));
        let refresh_item = MenuItem::with_id(
            MenuId::new(ID_REFRESH_ALL),
            "Refresh Reports && 7d Baselines",
            true,
            Some(Accelerator::new(m, Code::KeyR)),
        );
        let _ = menu.append(&refresh_item);

        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id(
            MenuId::new(ID_OPEN_SETTINGS),
            "Settings…",
            true,
            Some(Accelerator::new(m, Code::Comma)),
        ));
        if widget_active {
            let _ = menu.append(&MenuItem::with_id(
                MenuId::new(ID_HIDE_TRAY),
                "Hide System Tray Icon",
                true,
                None,
            ));
        }
        let _ = menu.append(&MenuItem::with_id(
            MenuId::new(ID_QUIT),
            "Quit TokPulse",
            true,
            Some(Accelerator::new(m, Code::KeyQ)),
        ));
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::new(
            format!("TokPulse v{}", env!("CARGO_PKG_VERSION")),
            false,
            None,
        ));

        #[cfg(target_os = "macos")]
        let ns_menu_ptr = {
            use tray_icon::menu::ContextMenu;
            menu.ns_menu()
        };

        let mut handles = Self {
            #[cfg(target_os = "macos")]
            ns_menu_ptr,
            visible_providers,
            widget_active,
            last_tray_icon_key: String::new(),
            verdict_headline,
            verdict_detail,
            providers,
            total_burn,
            block_line,
            refresh_item,
        };
        handles.update(&filtered, cfg, false);
        (menu, handles)
    }

    /// Mutates every menu item & icon in place so an open menu NEVER gets dismissed on refresh.
    fn update(&mut self, snap: &LiveSnapshot, cfg: &TokPulseConfig, refreshing: bool) {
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
            self.verdict_headline
                .set_text("⚡ All agents idle (last 5 min)");
            self.verdict_detail
                .set_text(format!("     {}", enabled_provider_names(cfg)));
        }

        for h in &mut self.providers {
            let Some(p) = snap.providers.iter().find(|x| x.id == h.id) else {
                continue;
            };
            let row_key = format!(
                "{}|{:?}|{:?}|{}|{}",
                provider_row_label(p),
                health_of(p),
                cfg.theme,
                cfg.colorful_icons,
                cfg.show_health_badge
            );
            if row_key != h.last_row_key {
                apply_submenu_row(
                    #[cfg(target_os = "macos")]
                    self.ns_menu_ptr,
                    #[cfg(target_os = "macos")]
                    h.menu_index,
                    &h.submenu,
                    p,
                    cfg,
                );
                h.last_row_key = row_key;
            }

            let diag_head = p
                .diagnosis
                .as_ref()
                .map(|d| d.headline.as_str())
                .unwrap_or("");
            let digest = format!(
                "{}|{:.1}|{:.1}|{}|{}|{}|{:.2}|{:.0}",
                p.active,
                p.latest_end,
                p.base_7d.unwrap_or(0.0),
                p.burn30_tokens,
                p.last_reqs.len(),
                diag_head,
                p.ttft_med.unwrap_or(0.0),
                p.cache_hit_pct.unwrap_or(0.0)
            );
            if digest != h.last_digest {
                populate_provider_submenu(&h.submenu, p);
                h.last_digest = digest;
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

        let ov = &snap.block_overview;
        self.block_line.set_text(if !cfg.show_5h_block {
            "5h block: hidden (enable in Settings)".to_string()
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
        });

        self.refresh_item.set_text(if refreshing {
            "Refreshing Reports && 7d Baselines…"
        } else {
            "Refresh Reports && 7d Baselines"
        });
        self.refresh_item.set_enabled(!refreshing);
    }
}

fn tray_icon_cache_key(filtered: &LiveSnapshot, cfg: &TokPulseConfig, cycle_idx: usize) -> String {
    let active = filtered.active_providers();
    #[cfg(not(target_os = "macos"))]
    {
        let is_multi = cfg.multi_model_bar && active.len() >= 2;
        let slot = if is_multi {
            cycle_idx % active.len()
        } else {
            0
        };
        let shown = active
            .get(slot)
            .map(|p| {
                let tps_part = if cfg.tray_icon_tps {
                    format!(":{:.0}", p.win5_tps.or(p.last_tps).unwrap_or(0.0).round())
                } else {
                    String::new()
                };
                format!("{:?}:{:?}{tps_part}", p.id, health_of(p))
            })
            .unwrap_or_else(|| "idle".to_string());
        format!(
            "{shown}|{:?}|{}|{}|{}|{}",
            cfg.theme,
            cfg.colorful_icons,
            cfg.show_health_badge,
            cfg.multi_model_bar,
            cfg.tray_icon_tps
        )
    }

    #[cfg(target_os = "macos")]
    {
        let _ = cycle_idx;
        let p0 = active
            .first()
            .map(|p| format!("{:?}:{:?}", p.id, health_of(p)))
            .unwrap_or_else(|| "idle".to_string());
        let p1 = active
            .get(1)
            .map(|p| format!("{:?}:{:?}", p.id, health_of(p)))
            .unwrap_or_default();
        format!(
            "{p0}|{p1}|{:?}|{}|{}|{}|{}",
            cfg.theme,
            cfg.colorful_icons,
            cfg.show_health_badge,
            cfg.multi_model_bar,
            cfg.tray_icon_tps
        )
    }
}

struct ActiveTray {
    icon: TrayIcon,
    handles: MenuHandles,
}

fn build_active_tray(
    snap: &LiveSnapshot,
    cfg: &TokPulseConfig,
    cycle_idx: usize,
) -> Option<ActiveTray> {
    let filtered = snap.filtered_for(cfg);
    let widget_active = crate::live::is_widget_active();
    let (menu, mut handles) = MenuHandles::build(snap, cfg, widget_active);
    let icon_img = render_tray_icon(&filtered, cfg, cycle_idx);

    #[allow(unused_mut)]
    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(filtered.tray_tooltip_for(cfg));

    #[cfg(target_os = "macos")]
    {
        let use_template =
            !cfg.colorful_icons && !(cfg.show_health_badge && filtered.active_provider.is_some());
        builder = if use_template {
            builder.with_icon_templated(icon_img)
        } else {
            builder.with_icon(icon_img)
        }
        .with_title(filtered.bar_title_for(cfg));
    }
    #[cfg(target_os = "linux")]
    {
        builder = builder
            .with_icon(icon_img)
            .with_title(format!("TokPulse — {}", filtered.bar_title_for(cfg)));
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "linux")))]
    {
        builder = builder.with_icon(icon_img);
    }

    handles.last_tray_icon_key = tray_icon_cache_key(&filtered, cfg, cycle_idx);
    match builder.build() {
        Ok(icon) => Some(ActiveTray { icon, handles }),
        Err(e) => {
            eprintln!("tokpulse: system tray unavailable ({e}); continuing without tray icon");
            None
        }
    }
}

fn sync_tray_state(
    active_tray: &mut Option<ActiveTray>,
    snap: &LiveSnapshot,
    cfg: &TokPulseConfig,
    no_tray: bool,
    refreshing: bool,
    cycle_idx: usize,
) {
    snap.write_live_json(cfg);
    if no_tray || !cfg.show_tray_icon {
        *active_tray = None;
        return;
    }
    if active_tray.is_none() {
        *active_tray = build_active_tray(snap, cfg, cycle_idx);
    }
    if let Some(tray) = active_tray.as_mut() {
        apply_tray_state(
            &tray.icon,
            &mut tray.handles,
            snap,
            cfg,
            refreshing,
            cycle_idx,
        );
    }
}

fn apply_tray_state(
    tray_icon: &TrayIcon,
    handles: &mut MenuHandles,
    snap: &LiveSnapshot,
    cfg: &TokPulseConfig,
    refreshing: bool,
    cycle_idx: usize,
) {
    let filtered = snap.filtered_for(cfg);
    let desired: Vec<ProviderId> = filtered.providers.iter().map(|p| p.id).collect();
    let widget_active = crate::live::is_widget_active();

    if desired != handles.visible_providers || widget_active != handles.widget_active {
        let prev_icon_key = std::mem::take(&mut handles.last_tray_icon_key);
        let (new_menu, mut new_handles) = MenuHandles::build(snap, cfg, widget_active);
        new_handles.last_tray_icon_key = prev_icon_key;
        tray_icon.set_menu(Some(Box::new(new_menu)));
        *handles = new_handles;
    }

    let icon_key = tray_icon_cache_key(&filtered, cfg, cycle_idx);
    if icon_key != handles.last_tray_icon_key {
        let icon = render_tray_icon(&filtered, cfg, cycle_idx);
        #[cfg(target_os = "macos")]
        {
            let use_template = !cfg.colorful_icons
                && !(cfg.show_health_badge && filtered.active_provider.is_some());
            if use_template {
                let _ = tray_icon.set_icon_templated(Some(icon));
            } else {
                let _ = tray_icon.set_icon(Some(icon));
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = tray_icon.set_icon(Some(icon));
        }
        handles.last_tray_icon_key = icon_key;
    }

    #[cfg(target_os = "macos")]
    tray_icon.set_title(Some(filtered.bar_title_for(cfg)));
    #[cfg(target_os = "linux")]
    tray_icon.set_title(Some(format!("TokPulse — {}", filtered.bar_title_for(cfg))));

    let _ = tray_icon.set_tooltip(Some(filtered.tray_tooltip_for(cfg)));
    handles.update(&filtered, cfg, refreshing);
}

struct TrayApp {
    sender: EventSender,
    cfg_shared: Arc<RwLock<TokPulseConfig>>,
    baselines: Arc<RwLock<HashMap<ProviderId, HashMap<String, f64>>>>,
    refreshing: Arc<AtomicBool>,
    settings_url: Arc<RwLock<Option<String>>>,
    active_tray: Option<ActiveTray>,
    latest_snap: LiveSnapshot,
    cfg: TokPulseConfig,
    alerts: AlertManager,
    no_tray: bool,
    pending_ui_update: bool,
    cycle_idx: usize,
}

impl TrayApp {
    #[cfg(not(target_os = "linux"))]
    fn flush_pending(&mut self, menu_open: bool) {
        if self.pending_ui_update && !menu_open {
            sync_tray_state(
                &mut self.active_tray,
                &self.latest_snap,
                &self.cfg,
                self.no_tray,
                self.refreshing.load(Ordering::Relaxed),
                self.cycle_idx,
            );
            self.pending_ui_update = false;
        }
    }

    /// Handles a single `UserEvent`. Returns `true` when the daemon should exit cleanly.
    fn handle_event(&mut self, ev: UserEvent, menu_open: bool) -> bool {
        match ev {
            UserEvent::Snapshot(snap) => {
                self.alerts.check_and_notify(&snap, &self.cfg);
                self.latest_snap = snap;
                self.cycle_idx = self.cycle_idx.wrapping_add(1);
                if menu_open {
                    self.pending_ui_update = true;
                } else {
                    sync_tray_state(
                        &mut self.active_tray,
                        &self.latest_snap,
                        &self.cfg,
                        self.no_tray,
                        self.refreshing.load(Ordering::Relaxed),
                        self.cycle_idx,
                    );
                    self.pending_ui_update = false;
                }
            }
            UserEvent::ConfigChanged(next_cfg) => {
                self.cfg = next_cfg;
                if menu_open {
                    self.pending_ui_update = true;
                } else {
                    sync_tray_state(
                        &mut self.active_tray,
                        &self.latest_snap,
                        &self.cfg,
                        self.no_tray,
                        self.refreshing.load(Ordering::Relaxed),
                        self.cycle_idx,
                    );
                    self.pending_ui_update = false;
                }
            }
            UserEvent::MenuAction(id) => {
                if id == ID_QUIT {
                    self.active_tray = None;
                    return true;
                } else if id == ID_OPEN_SETTINGS {
                    let mut url_guard = self.settings_url.write().unwrap();
                    if url_guard.is_none() {
                        let s_clone = self.sender.clone();
                        *url_guard =
                            spawn_settings_server(Arc::clone(&self.cfg_shared), move |next| {
                                s_clone.send_event(UserEvent::ConfigChanged(next));
                            });
                    }
                    if let Some(url) = url_guard.clone() {
                        std::thread::spawn(move || {
                            let _ = open::that(&url);
                        });
                    }
                } else if id == ID_HIDE_TRAY {
                    let mut next = self.cfg.clone();
                    next.show_tray_icon = false;
                    if crate::config::save_config(&next).is_ok() {
                        if let Ok(mut w) = self.cfg_shared.write() {
                            *w = next.clone();
                        }
                        self.cfg = next;
                        sync_tray_state(
                            &mut self.active_tray,
                            &self.latest_snap,
                            &self.cfg,
                            self.no_tray,
                            self.refreshing.load(Ordering::Relaxed),
                            self.cycle_idx,
                        );
                        self.pending_ui_update = false;
                    }
                } else if id == ID_OPEN_COMPARE {
                    std::thread::spawn(|| {
                        let cmp = report_dir().join("compare.html");
                        if is_report_stale(&cmp) {
                            regenerate_reports(false);
                        }
                        let _ = open::that(&cmp);
                    });
                } else if let Some(slug) = id.strip_prefix("open_report:") {
                    let slug = slug.to_string();
                    std::thread::spawn(move || {
                        let p = report_dir().join(format!("{slug}.html"));
                        if is_report_stale(&p) {
                            regenerate_reports(false);
                        }
                        let _ = open::that(&p);
                    });
                } else if id == ID_REFRESH_ALL && !self.refreshing.swap(true, Ordering::Relaxed) {
                    sync_tray_state(
                        &mut self.active_tray,
                        &self.latest_snap,
                        &self.cfg,
                        self.no_tray,
                        true,
                        self.cycle_idx,
                    );
                    let b_arc = Arc::clone(&self.baselines);
                    let r_arc = Arc::clone(&self.refreshing);
                    let s_clone = self.sender.clone();
                    std::thread::spawn(move || {
                        let computed = compute_all_baselines();
                        {
                            let mut w = b_arc.write().unwrap();
                            *w = computed;
                        }
                        regenerate_reports(true);
                        r_arc.store(false, Ordering::Relaxed);
                        let snap = {
                            let r = b_arc.read().unwrap();
                            collect_live_snapshot(&r)
                        };
                        s_clone.send_event(UserEvent::Snapshot(snap));
                    });
                }
            }
        }
        false
    }
}

fn init_tray_app(sender: EventSender, poll_secs_override: Option<u64>, no_tray: bool) -> TrayApp {
    // Keep Rayon thread count bounded so the background tray daemon doesn't spawn 16+
    // worker threads and per-thread malloc arenas on high-core laptops.
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build_global();

    let menu_sender = sender.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
        menu_sender.send_event(UserEvent::MenuAction(ev.id.0));
    })));

    let mut initial_cfg = load_config();
    if let Some(p) = poll_secs_override {
        initial_cfg.poll_secs = p.clamp(1, 30);
    }
    let cfg_shared = Arc::new(RwLock::new(initial_cfg.clone()));

    let baselines: Arc<RwLock<HashMap<ProviderId, HashMap<String, f64>>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let refreshing = Arc::new(AtomicBool::new(false));

    // Loopback-only Settings server (shared between tray menu and Plasma widget Settings button)
    let s_settings = sender.clone();
    let initial_settings_url = spawn_settings_server(Arc::clone(&cfg_shared), move |next| {
        s_settings.send_event(UserEvent::ConfigChanged(next));
    });
    crate::live::set_live_settings_url(initial_settings_url.clone());
    let settings_url: Arc<RwLock<Option<String>>> = Arc::new(RwLock::new(initial_settings_url));

    let initial_snap = {
        let b = baselines.read().unwrap();
        collect_live_snapshot(&b)
    };
    initial_snap.write_live_json(&initial_cfg);
    crate::live::spawn_live_server();

    let active_tray = if !no_tray && initial_cfg.show_tray_icon {
        build_active_tray(&initial_snap, &initial_cfg, 0)
    } else {
        None
    };

    // Background polling thread (also watches ~/.tokpulse/config.json mtime for live reloads)
    let bg_baselines = Arc::clone(&baselines);
    let bg_cfg = Arc::clone(&cfg_shared);
    let bg_sender = sender.clone();
    let mut last_activity_ts = max_activity_ts(&initial_snap);
    let mut last_report_activity_ts = 0.0_f64;
    std::thread::spawn(move || {
        let computed = compute_all_baselines();
        {
            let mut w = bg_baselines.write().unwrap();
            *w = computed;
        }
        // Ensure offline HTML reports exist & stay fresh for Plasma widget clicks
        let cmp_path = report_dir().join("compare.html");
        if is_report_stale(&cmp_path) {
            regenerate_reports(false);
            last_report_activity_ts = last_activity_ts;
        }
        let mut last_baseline = Instant::now();
        let cfg_path = crate::config::config_path();
        let mut last_cfg_mtime = std::fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();

        loop {
            if last_baseline.elapsed() >= Duration::from_secs(900) {
                let computed = compute_all_baselines();
                {
                    let mut w = bg_baselines.write().unwrap();
                    *w = computed;
                }
                crate::db::checkpoint_wal();
                if last_activity_ts > last_report_activity_ts || !cmp_path.exists() {
                    regenerate_reports(false);
                    last_report_activity_ts = last_activity_ts;
                }
                last_baseline = Instant::now();
            }

            let cur_mtime = std::fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
            if cur_mtime.is_some() && cur_mtime != last_cfg_mtime {
                last_cfg_mtime = cur_mtime;
                let mut reloaded = load_config();
                if let Some(p) = poll_secs_override {
                    reloaded.poll_secs = p.clamp(1, 30);
                }
                {
                    let mut w = bg_cfg.write().unwrap();
                    *w = reloaded.clone();
                }
                if !bg_sender.send_event(UserEvent::ConfigChanged(reloaded)) {
                    break;
                }
            }

            let snap = {
                let r = bg_baselines.read().unwrap();
                collect_live_snapshot(&r)
            };
            last_activity_ts = last_activity_ts.max(max_activity_ts(&snap));
            if !bg_sender.send_event(UserEvent::Snapshot(snap)) {
                break;
            }
            let sleep_s = bg_cfg.read().unwrap().poll_secs.max(1);
            std::thread::sleep(Duration::from_secs(sleep_s));
        }
    });

    TrayApp {
        sender,
        cfg_shared,
        baselines,
        refreshing,
        settings_url,
        active_tray,
        latest_snap: initial_snap,
        cfg: initial_cfg,
        alerts: AlertManager::default(),
        no_tray,
        pending_ui_update: false,
        cycle_idx: 0,
    }
}

pub fn run_tray(poll_secs_override: Option<u64>, no_tray: bool) {
    #[cfg(target_os = "linux")]
    {
        // Linux uses ksni (pure DBus StatusNotifierItem) without GTK/Wayland display connections,
        // preventing display-disconnect crashes and GTK init panics on logout/shutdown.
        let (tx, rx) = std::sync::mpsc::channel::<UserEvent>();
        let mut app = init_tray_app(EventSender { tx }, poll_secs_override, no_tray);
        while let Ok(ev) = rx.recv() {
            if app.handle_event(ev, false) {
                break;
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        #[allow(unused_mut)]
        let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

        #[cfg(target_os = "macos")]
        event_loop.set_activation_policy(ActivationPolicy::Accessory);

        let sender = EventSender {
            proxy: event_loop.create_proxy(),
        };
        let mut app = init_tray_app(sender, poll_secs_override, no_tray);

        event_loop.run(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;

            #[cfg(target_os = "macos")]
            let menu_open = app.active_tray.is_some() && crate::macos_menu::is_menu_tracking();
            #[cfg(not(target_os = "macos"))]
            let menu_open = false;

            match event {
                Event::UserEvent(ev) => {
                    if app.handle_event(ev, menu_open) {
                        *control_flow = ControlFlow::Exit;
                    }
                }
                Event::MainEventsCleared => {
                    app.flush_pending(menu_open);
                }
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::BlockOverview;

    #[test]
    fn renders_64x64_square_speed_icon_for_linux_and_windows() {
        let cfg = TokPulseConfig::default();
        let snap = LiveSnapshot {
            providers: vec![ProviderLiveState {
                id: ProviderId::Kimi,
                active: true,
                latest_end: 100.0,
                last_tps: Some(47.0),
                win5_tps: Some(47.0),
                win5_eff: Some(42.0),
                base_7d: Some(30.0),
                ttft_med: None,
                prompt_tps_med: Some(6000.0),
                cache_hit_pct: Some(90.0),
                active_sessions: 1,
                burn30_tokens: 10_000,
                burn30_usd: 0.1,
                latest_ctx_tokens: 5_000,
                latest_ctx_limit: 256_000,
                diagnosis: None,
                slowest_tools: vec![],
                last_reqs: vec![],
            }],
            active_provider: Some(ProviderId::Kimi),
            total_burn30_tokens: 10_000,
            total_burn30_usd: 0.1,
            block_overview: BlockOverview {
                total_tokens: 0,
                total_cost_usd: 0.0,
                total_cache_saved_usd: 0.0,
                min_resets_in_secs: None,
                providers: vec![],
            },
        };
        let (rgba, w, h) = render_square_icon_rgba(&snap, &cfg, 0);
        assert_eq!((w, h), (64, 64));
        assert_eq!(rgba.len(), 64 * 64 * 4);
        let non_empty = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 0)
            .count();
        assert!(non_empty > 200, "expected crisp non-empty 64x64 brand icon");

        // Optional live TPS digits mode renders white digits in the bottom half
        let cfg_tps = TokPulseConfig {
            tray_icon_tps: true,
            ..cfg
        };
        let (rgba_tps, w2, h2) = render_square_icon_rgba(&snap, &cfg_tps, 0);
        assert_eq!((w2, h2), (64, 64));
        let bottom_white = rgba_tps[(33 * 64 * 4)..]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] == 255 && px[1] == 255 && px[2] == 255 && px[3] == 255)
            .count();
        assert!(
            bottom_white > 100,
            "expected crisp white TPS digits in lower half when tray_icon_tps=true"
        );

        // Multi-model auto-cycling alternates cleanly between full-size active provider icons
        let mut multi_snap = snap.clone();
        let mut claude = snap.providers[0].clone();
        claude.id = ProviderId::Claude;
        claude.latest_end = 90.0;
        claude.win5_tps = Some(98.0);
        multi_snap.providers.push(claude);
        let (frame0, _, _) = render_square_icon_rgba(&multi_snap, &cfg_tps, 0);
        let (frame1, _, _) = render_square_icon_rgba(&multi_snap, &cfg_tps, 1);
        assert_ne!(
            frame0, frame1,
            "expected multi-model cycle frames to alternate provider icons"
        );
    }
}
