mod autostart;
mod config;
mod db;
mod engine;
mod live;
#[cfg(target_os = "macos")]
mod macos_menu;
mod model;
mod notify;
mod pricing;
mod providers;
mod report;
mod settings;
mod tray;
mod watch;

use autostart::AutostartAction;
use clap::{Parser, Subcommand};
use engine::{diagnose_window, rolling_7d_baselines};
use model::ProviderId;
use providers::{all_adapters, collect_provider};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "tokpulse",
    version,
    about = "100% local AI coding agent throughput & bottleneck monitor"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Detect local agent logs and diagnose recent model-vs-harness bottlenecks
    Doctor {
        /// Lookback window in minutes for live bottleneck diagnosis (default: 60)
        #[arg(long, default_value_t = 60)]
        window_min: u64,
    },
    /// Print a side-by-side summary table across all detected providers
    Summary,
    /// Generate offline HTML reports (and unified comparison dashboard)
    Report {
        /// Output directory (defaults to ~/.tokpulse/reports)
        #[arg(short, long)]
        out_dir: Option<PathBuf>,
        /// Open the unified comparison report in your browser
        #[arg(long)]
        open: bool,
    },
    /// Run the cross-platform system tray / menu bar daemon
    Tray {
        /// Optional live polling interval override in seconds (defaults to ~/.tokpulse/config.json)
        #[arg(long)]
        poll_secs: Option<u64>,
    },
    /// Live terminal monitor (or Waybar JSON output)
    Watch {
        /// Refresh interval in seconds (default: 2)
        #[arg(short, long, default_value_t = 2)]
        interval: u64,
        /// Output Waybar-compatible JSON lines instead of ANSI TUI
        #[arg(long)]
        waybar: bool,
        /// Print a single snapshot and exit
        #[arg(long)]
        once: bool,
    },
    /// Install, uninstall, or check OS login autostart for `tokpulse tray`
    Autostart {
        #[arg(value_enum)]
        action: AutostartAction,
    },
    /// Show active 5-hour rolling session blocks, reset timers & KV-cache savings
    Blocks,
    /// Show daily throughput, cache hit rate, spend & KV-cache savings from history.db
    Daily {
        /// Number of days to display (default: 7)
        #[arg(short, long, default_value_t = 7)]
        days: usize,
    },
}

fn fmt_opt(v: Option<f64>, dec: usize) -> String {
    match v {
        Some(x) => format!("{x:.dec$}"),
        None => "-".to_string(),
    }
}

fn main() {
    let cli = Cli::parse();
    match cli.cmd {
        Commands::Doctor { window_min } => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let cutoff = now - (window_min as f64) * 60.0;

            println!("TokPulse Doctor — Local Agent Detection & Bottleneck Check\n");
            for adapter in all_adapters() {
                let id = adapter.id();
                let root = adapter.default_root();
                let exists = root.as_ref().map(|p| p.exists()).unwrap_or(false);
                if !exists {
                    println!("  [ ] {:22} (no logs found)", id.display_name());
                    continue;
                }
                let recs = collect_provider(id);
                let baselines = rolling_7d_baselines(&recs);
                let recent: Vec<_> = recs.iter().filter(|r| r.end >= cutoff).collect();
                let base_str = baselines
                    .get("__default__")
                    .map(|b| format!("{b:.1} tok/s 7d base"))
                    .unwrap_or_else(|| "no baseline".into());
                println!(
                    "  [x] {:22} {:6} reqs  ({})",
                    id.display_name(),
                    recs.len(),
                    base_str
                );
                if let Some(diag) = diagnose_window(id, &recent, &baselines) {
                    println!("      {} {}", diag.badge, diag.headline);
                    println!("        {}", diag.detail);
                }
            }
        }
        Commands::Summary => {
            println!(
                "{:<22} {:>7} {:>8} {:>8} {:>8} {:>8} {:>10} {:>7}",
                "Provider", "Reqs", "Med", "7d Base", "Eff", "Vis ch/s", "Prompt", "TTFT"
            );
            println!("{}", "-".repeat(86));
            for id in ProviderId::ALL {
                let recs = collect_provider(id);
                if recs.is_empty() {
                    continue;
                }
                let payload = report::build_provider_payload(id, &recs);
                let t = &payload["totals"];
                let prompt = if let Some(p) = t["prompt_tps_med"].as_f64() {
                    format!("{:.1}k/s", p / 1000.0)
                } else if let Some(p) = t["prompt_rate_med"].as_f64() {
                    format!(">={:.1}k/s", p / 1000.0)
                } else {
                    "-".to_string()
                };
                let ttft = t["ttft_med"]
                    .as_f64()
                    .map(|v| format!("{v:.2}s"))
                    .unwrap_or_else(|| "-".into());
                println!(
                    "{:<22} {:>7} {:>8} {:>8} {:>8} {:>8} {:>10} {:>7}",
                    id.display_name(),
                    t["n"].as_u64().unwrap_or(0),
                    fmt_opt(t["med"].as_f64(), 1),
                    fmt_opt(t["med_7d"].as_f64(), 1),
                    fmt_opt(t["eff"].as_f64(), 1),
                    fmt_opt(t["vis_cps"].as_f64(), 0),
                    prompt,
                    ttft
                );
            }
        }
        Commands::Report { out_dir, open } => {
            let dir = out_dir.unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".tokpulse")
                    .join("reports")
            });
            std::fs::create_dir_all(&dir).expect("failed to create report directory");
            let mut payloads = Vec::new();
            let mut nav = Vec::new();
            for id in ProviderId::ALL {
                let recs = collect_provider(id);
                if recs.is_empty() {
                    continue;
                }
                let payload = report::build_provider_payload(id, &recs);
                nav.push(serde_json::json!({
                    "slug": id.slug(),
                    "name": id.display_name(),
                    "accent": id.accent(),
                }));
                payloads.push((id, payload));
            }
            let raw_payloads: Vec<_> = payloads.iter().map(|(_, p)| p.clone()).collect();
            for (id, payload) in &payloads {
                let html_path = dir.join(format!("{}.html", id.slug()));
                report::write_provider_html(payload, &nav, &html_path)
                    .expect("failed to write report");
                println!("wrote {}", html_path.display());
            }
            let cmp_path = dir.join("compare.html");
            report::write_compare_html(&raw_payloads, &cmp_path)
                .expect("failed to write compare.html");
            println!("wrote {}", cmp_path.display());
            if open {
                let _ = open::that(&cmp_path);
            }
        }
        Commands::Tray { poll_secs } => {
            tray::run_tray(poll_secs);
        }
        Commands::Watch {
            interval,
            waybar,
            once,
        } => {
            watch::run_watch(interval, waybar, once);
        }
        Commands::Autostart { action } => {
            if let Err(e) = autostart::run_autostart(action) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Blocks => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let recent = providers::collect_all_recent(db::FIVE_HOURS_SECS as u64 + 60);
            db::upsert_records(&recent);
            let ov = db::five_hour_block_overview(now);
            println!("TokPulse — Active 5-Hour Rolling Blocks\n");
            if ov.providers.is_empty() {
                println!("  No requests in the last 5 hours.");
            } else {
                for p in &ov.providers {
                    let frac = (1.0 - p.resets_in_secs / db::FIVE_HOURS_SECS).clamp(0.0, 1.0);
                    let filled = (frac * 10.0).round() as usize;
                    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
                    let mins = (p.resets_in_secs / 60.0).round() as u64;
                    let rem = if mins >= 60 {
                        format!("{}h {:02}m left", mins / 60, mins % 60)
                    } else {
                        format!("{mins}m left")
                    };
                    println!(
                        "  {:<22} [{}] {:>12}  reqs: {:>4}  med: {:>5} t/s  cost: ${:.2} (saved ${:.2})",
                        p.provider.display_name(),
                        bar,
                        rem,
                        p.reqs,
                        fmt_opt(p.med_tps, 0),
                        p.cost_usd,
                        p.cache_saved_usd
                    );
                }
                println!(
                    "\n  Total (5h): {} tok · ${:.2} (saved ${:.2} via KV cache)",
                    live::fmt_tokens(ov.total_tokens),
                    ov.total_cost_usd,
                    ov.total_cache_saved_usd
                );
            }
        }
        Commands::Daily { days } => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let cutoff =
                SystemTime::now().checked_sub(std::time::Duration::from_secs(days as u64 * 86_400));
            let recent = providers::collect_all_since(cutoff);
            db::upsert_records(&recent);
            let rows = db::daily_summary(days, now);
            println!(
                "{:<12} {:>6} {:>9} {:>8} {:>9} {:>12}",
                "Date", "Reqs", "Med TPS", "Cache%", "Cost", "Cache Saved"
            );
            println!("{}", "-".repeat(62));
            for r in rows {
                let flag = if r.is_slow_day { " 🔴" } else { "" };
                println!(
                    "{:<12} {:>6} {:>9} {:>7.0}% {:>8.2} {:>11.2}{}",
                    r.day,
                    r.reqs,
                    fmt_opt(r.med_tps, 1),
                    r.cache_hit_pct,
                    r.cost_usd,
                    r.cache_saved_usd,
                    flag
                );
            }
        }
    }
}
