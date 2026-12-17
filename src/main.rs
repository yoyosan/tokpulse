mod autostart;
mod config;
mod engine;
mod live;
#[cfg(target_os = "macos")]
mod macos_menu;
mod model;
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
            for id in ProviderId::ALL {
                let recs = collect_provider(id);
                if recs.is_empty() {
                    continue;
                }
                let payload = report::build_provider_payload(id, &recs);
                let html_path = dir.join(format!("{}.html", id.slug()));
                report::write_provider_html(&payload, &html_path).expect("failed to write report");
                println!("wrote {}", html_path.display());
                payloads.push(payload);
            }
            let cmp_path = dir.join("compare.html");
            report::write_compare_html(&payloads, &cmp_path).expect("failed to write compare.html");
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
    }
}
