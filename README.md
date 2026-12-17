# TokPulse

[![CI](https://github.com/yoyosan/tokpulse/actions/workflows/ci.yml/badge.svg)](https://github.com/yoyosan/tokpulse/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

> **Is the model slow today, or is it your harness?**

**TokPulse** is a **100% local, zero-telemetry**, cross-platform (**macOS, Windows, Linux**) single-binary monitor for AI coding agents. It reads your existing local agent logs (no proxy, no API keys, no network calls) and shows live token throughput, prompt-processing speed, and **exact model-vs-harness bottleneck attribution** right in your system tray, terminal, or offline HTML dashboard.

---

## Highlights

- **Single ~3 MB Rust Binary** — zero runtime dependencies (no Python, Node, or Electron).
- **Native System Tray / Menu Bar (`tokpulse tray`)**
  - Dynamic **colorful or monochrome** brand icons with a **bottom-right health status dot**.
  - **Multi-model side-by-side** display when 2+ agents run concurrently (shows top 2 icons & speeds + `+N` overflow so it never hides behind a MacBook notch).
  - In-place live updates — the dropdown menu never closes or flickers while open.
  - Built-in **Settings UI (`⌘,` / `Ctrl+,`)** served over a loopback-only `127.0.0.1` session token: switch **System / Light / Dark** theme, **Colorful / Monochrome** icons, **Health Badge**, **Menu Bar Format**, **Multi-Model Bar**, and **Refresh Interval** with instant live updates.
- **4-Way Bottleneck Diagnosis** — compares live speed against **each model's rolling 7-day baseline**:
  - `🔴 Model slow` — output TPS dropped >35% below that model's 7-day baseline
  - `🟠 Cache-miss prefill / Provider queue / Compaction soon` — high TTFT with low KV-cache hit, server queue lag, or ≥80% context window fill
  - `🟡 Tools / harness bound` — ≥35% of active time spent in local tools or harness hooks, naming the exact slowest tool (`Bash`, `run_command`, `mcp__*`, etc.)
  - `🟣 Thinking-heavy` — ≥50% hidden reasoning tokens reducing visible output speed
  - `🟢 Healthy` — model, prefill, and harness all within normal range
- **Accuracy-First Metrics**
  - Smoothed 5-minute output TPS, effective wall-clock TPS (**parallel-session interval merging** so concurrent tabs/subagents never double-count time), TTFT, prompt-read & uncached prefill tok/s, KV-cache hit %, apples-to-apples **visible `chars/s`**, and live 30-minute token/cost burn.
- **Terminal TUI, Waybar JSON & Offline HTML Dashboards** — `tokpulse watch`, `tokpulse watch --waybar`, and self-contained HTML reports (`tokpulse report --open`) with bundled Chart.js.

---

## Supported Coding Agents

| Agent | Default Local Log Path | Captured Metrics |
|---|---|---|
| **Claude Code** | `~/.claude/projects/**/*.jsonl` | Output TPS, TTFT, Prompt Read, Prefill, Tool vs Harness split |
| **Gemini (Antigravity)** | `~/.gemini/antigravity/{brain,conversations}` | Output TPS, sub-second SQLite TTFT, Prompt Read, Tool attribution |
| **Codex / ChatGPT** | `~/.codex/sessions/**/rollout-*.jsonl` | Output TPS, TTFT (first output item), Prompt Read, Tool attribution |
| **Kimi Code** | `~/.kimi-code/sessions/**/wire.jsonl` | Exact ms `step.begin`→`usage.record`, Tool vs Harness split |
| **ZCode / GLM** | `~/.zcode/cli/rollout/model-io-*.jsonl` | Exact `durationMs`, reasoning-aware stats |

---

## Quick Start

### 1. Build from Source

> **Linux prerequisite:** install GTK / AppIndicator headers before building:
> ```bash
> sudo apt-get install -y libgtk-3-dev libayatana-appindicator3-dev libxdo-dev
> ```

```bash
git clone https://github.com/yoyosan/tokpulse.git
cd tokpulse
cargo build --release
```

The single binary is at `./target/release/tokpulse` (copy it anywhere on your `PATH`, e.g. `~/.local/bin/tokpulse`).

### 2. Commands

```bash
# Run the native system tray / menu bar daemon
tokpulse tray

# Install login autostart (macOS LaunchAgent / Linux systemd --user / Windows Startup)
tokpulse autostart install
tokpulse autostart status
tokpulse autostart uninstall

# Detect local agent logs & print live model-vs-harness bottleneck diagnosis
tokpulse doctor

# Side-by-side summary table across all detected providers
tokpulse summary

# Live terminal monitor (or Waybar JSON output for Hyprland / Sway)
tokpulse watch
tokpulse watch --waybar --once

# Generate offline HTML dashboards + unified comparison & open in browser
tokpulse report --open
```

---

## Tray Shortcuts & Configuration

| Shortcut (macOS / Win & Linux) | Action |
|---|---|
| `⌘C` / `Ctrl+C` | Open All-Providers Comparison HTML dashboard |
| `⌘R` / `Ctrl+R` | Refresh all HTML reports & rolling 7-day baselines |
| `⌘,` / `Ctrl+,` | Open live Settings UI |
| `⌘Q` / `Ctrl+Q` | Quit TokPulse |

Settings are saved automatically to `~/.tokpulse/config.json` (`0600` owner-only permissions):

```json
{
  "theme": "system",
  "colorful_icons": true,
  "show_health_badge": true,
  "multi_model_bar": true,
  "bar_format": "clean_tps",
  "poll_secs": 3
}
```

- **`theme`:** `"system"` | `"light"` | `"dark"`
- **`bar_format`:** `"clean_tps"` (`94 t/s`) | `"out_prompt"` (`94 · 29k/s`) | `"out_eff"` (`94 out · 80 eff`)

---

## Privacy & Security

- **Zero network access:** Strictly offline — no telemetry, no update pings, no external CDN calls.
- **Read-only log access:** Agent SQLite databases are opened with `SQLITE_OPEN_READ_ONLY`; provider logs are never modified.
- **Metadata only:** Reports and caches store only numeric timestamps, token counts, model IDs, tool names, and sanitized project basenames — never prompt contents, code snippets, or credentials.
- **Audited supply chain:** CI enforces `rustfmt`, strict `clippy -D warnings`, `cargo-deny` (RustSec advisories + license compliance), and multi-OS builds on every commit. See [SECURITY.md](SECURITY.md).

---

## Roadmap

- [x] **Phase 1:** Rust core engine, 5 cross-platform provider adapters, 4-way diagnosis, offline HTML reports, CLI (`doctor`, `summary`, `report`)
- [x] **Phase 2:** Native cross-platform system tray (`tray-icon` + `muda` + `tao`), multi-model side-by-side bar, live Settings UI, `tokpulse watch` TUI + Waybar JSON, cross-platform `autostart` installer, CI + `cargo-deny` audit
- [ ] **Phase 3:** Automated GitHub Releases (macOS Universal `.tar.gz`/Homebrew, Windows `.zip`/`winget`, Linux `.tar.gz`/`.deb`/AUR) + screenshots & demo GIF
- [ ] **Phase 4:** Community provider adapters (Cursor, OpenCode, Cline, Windsurf, Aider) — see [CONTRIBUTING.md](CONTRIBUTING.md)

## License

MIT — see [LICENSE](LICENSE).
