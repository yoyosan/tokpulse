use crate::live::{collect_live_snapshot, compute_all_baselines, fmt_tokens, LiveSnapshot};
use serde_json::json;
use std::io::{self, Write};
use std::time::{Duration, Instant};

fn fmt_opt(v: Option<f64>, dec: usize) -> String {
    match v {
        Some(x) => format!("{x:.dec$}"),
        None => "-".to_string(),
    }
}

pub fn render_waybar_json(snap: &LiveSnapshot) -> String {
    let (text, class) = if let Some(st) = snap.active_state() {
        let cls = st
            .diagnosis
            .as_ref()
            .map(|d| d.category.replace('_', "-"))
            .unwrap_or_else(|| "active".to_string());
        (format!("{} {}", st.id.glyph(), snap.bar_title()), cls)
    } else {
        ("⚡ idle".to_string(), "idle".to_string())
    };

    json!({
        "text": text,
        "tooltip": snap.tooltip(),
        "class": class,
    })
    .to_string()
}

fn render_tui(snap: &LiveSnapshot) -> String {
    let mut out = String::new();
    out.push_str("\x1b[2J\x1b[H");
    out.push_str("\x1b[1mTokPulse Watch\x1b[0m  (Ctrl-C to exit)\n\n");

    if let Some(st) = snap.active_state() {
        if let Some(diag) = &st.diagnosis {
            out.push_str(&format!(
                "  \x1b[1m{} {}\x1b[0m — {} {}\n",
                st.id.glyph(),
                st.id.display_name(),
                diag.badge,
                diag.headline
            ));
            out.push_str(&format!("  \x1b[2m{}\x1b[0m\n\n", diag.detail));
        }
    } else {
        out.push_str("  ⚡ All agents idle (no requests in last 5 min)\n\n");
    }

    out.push_str(&format!(
        "{:<24} {:>7} {:>7} {:>7} {:>9} {:>6} {:>6} {:>10}\n",
        "Provider", "5m TPS", "7d Base", "Eff", "Prompt", "TTFT", "Cache", "30m Burn"
    ));
    out.push_str(&format!("{}\n", "-".repeat(84)));

    for p in &snap.providers {
        let mark = if snap.active_provider == Some(p.id) {
            "●"
        } else if p.active {
            "○"
        } else {
            " "
        };
        let label = format!("{mark} {} {}", p.id.glyph(), p.id.display_name());
        let prompt = p
            .prompt_tps_med
            .map(|v| format!("{:.1}k/s", v / 1e3))
            .unwrap_or_else(|| "-".into());
        let ttft = p
            .ttft_med
            .map(|v| format!("{v:.2}s"))
            .unwrap_or_else(|| "-".into());
        let cache = p
            .cache_hit_pct
            .map(|v| format!("{v:.0}%"))
            .unwrap_or_else(|| "-".into());
        let burn = if p.burn30_tokens > 0 {
            format!("{} (${:.2})", fmt_tokens(p.burn30_tokens), p.burn30_usd)
        } else {
            "-".to_string()
        };

        out.push_str(&format!(
            "{:<24} {:>7} {:>7} {:>7} {:>9} {:>6} {:>6} {:>10}\n",
            label,
            fmt_opt(p.win5_tps.or(p.last_tps), 1),
            fmt_opt(p.base_7d, 1),
            fmt_opt(p.win5_eff, 1),
            prompt,
            ttft,
            cache,
            burn
        ));
    }

    if let Some(st) = snap.active_state() {
        if !st.slowest_tools.is_empty() {
            let tools: Vec<String> = st
                .slowest_tools
                .iter()
                .map(|(n, s)| format!("{n} ({s:.1}s)"))
                .collect();
            out.push_str(&format!("\n  Slowest tools (5m): {}\n", tools.join(" · ")));
        }
        if !st.last_reqs.is_empty() {
            out.push_str("\n  Recent requests:\n");
            for r in &st.last_reqs {
                let spd = r
                    .tps
                    .map(|v| format!("{v:>5.1} t/s"))
                    .unwrap_or_else(|| "    -    ".into());
                let tt = r
                    .ttft
                    .map(|v| format!("ttft {v:.2}s"))
                    .unwrap_or_else(|| "ttft -".into());
                out.push_str(&format!(
                    "    {}  {:<22}  {}  {:>5} tok  {}\n",
                    r.time_str, r.model_short, spd, r.output_tokens, tt
                ));
            }
        }
    }

    out.push_str(&format!(
        "\n  30m total burn: {} tok (~${:.2})\n",
        fmt_tokens(snap.total_burn30_tokens),
        snap.total_burn30_usd
    ));
    out
}

pub fn run_watch(interval_secs: u64, waybar: bool, once: bool) {
    let mut baselines = compute_all_baselines();
    let mut last_base = Instant::now();
    let mut stdout = io::stdout();

    loop {
        if last_base.elapsed() >= Duration::from_secs(900) {
            baselines = compute_all_baselines();
            last_base = Instant::now();
        }
        let snap = collect_live_snapshot(&baselines);
        let write_res = if waybar {
            writeln!(stdout, "{}", render_waybar_json(&snap))
        } else {
            write!(stdout, "{}", render_tui(&snap))
        };
        if write_res.is_err() || stdout.flush().is_err() {
            // Exit cleanly when consumer (e.g. Waybar) closes stdout pipe.
            break;
        }

        if once {
            break;
        }
        std::thread::sleep(Duration::from_secs(interval_secs.max(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::BlockOverview;

    #[test]
    fn waybar_json_emits_valid_idle_payload() {
        let snap = LiveSnapshot {
            providers: vec![],
            active_provider: None,
            total_burn30_tokens: 0,
            total_burn30_usd: 0.0,
            block_overview: BlockOverview {
                total_tokens: 0,
                total_cost_usd: 0.0,
                total_cache_saved_usd: 0.0,
                min_resets_in_secs: None,
                providers: vec![],
            },
        };
        let raw = render_waybar_json(&snap);
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["class"], "idle");
        assert_eq!(parsed["text"], "⚡ idle");
    }
}
