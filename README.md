# TokPulse

[![CI](https://github.com/yoyosan/tokpulse/actions/workflows/ci.yml/badge.svg)](https://github.com/yoyosan/tokpulse/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Changelog](https://img.shields.io/badge/Changelog-Keep%20a%20Changelog-blue.svg)](CHANGELOG.md)

> **Is the model slow today, or is it your harness?**

**TokPulse** is a **100% local, zero-telemetry**, cross-platform (**macOS, Windows, Linux**) single-binary Rust monitor and offline analytics suite for AI coding agents. It reads your existing local agent logs — no proxy, no API keys, no network calls — and gives you live token throughput, prompt-processing speed, **4-way model-vs-harness bottleneck diagnosis**, persistent SQLite history, and interactive **Apache ECharts 6** HTML dashboards.

*New to AI metrics (`tok/s`, `TTFT`, `KV-cache`, `effective speed`)? Jump to [TokPulse for Dummies](#tokpulse-for-dummies-what-do-all-these-numbers-mean).*

<p align="center">
  <img src="docs/screenshots/menubar-hero.png" alt="TokPulse native menu bar and 4-way bottleneck diagnosis dropdown" width="640" />
</p>

---

## Quick Start

### 1. Install Pre-Built Binary (Recommended)

**macOS & Linux (1-line installer with SHA-256 verification):**
```bash
curl -fsSL https://raw.githubusercontent.com/yoyosan/tokpulse/main/install.sh | bash
```

**macOS / Linux (Homebrew tap):**
```bash
brew install yoyosan/tap/tokpulse
```

**Arch / CachyOS (`PKGBUILD` in [`packaging/aur/tokpulse-bin`](packaging/aur/tokpulse-bin)):**
```bash
git clone https://github.com/yoyosan/tokpulse.git && cd tokpulse/packaging/aur/tokpulse-bin && makepkg -si
```

**Windows (PowerShell 1-line installer with SHA-256 verification, no admin/UAC required):**
```powershell
irm https://raw.githubusercontent.com/yoyosan/tokpulse/main/install.ps1 | iex
```

**Windows (Scoop):**
```powershell
scoop install https://raw.githubusercontent.com/yoyosan/tokpulse/main/packaging/scoop/tokpulse.json
```

*(Winget v1.9 manifests are also in [`packaging/winget`](packaging/winget), or download `tokpulse-v*-x86_64-pc-windows-msvc.zip` manually from [GitHub Releases](https://github.com/yoyosan/tokpulse/releases/latest).)*

<details>
<summary><strong>Or Build from Source</strong> (requires Rust toolchain — macOS, Windows, Linux)</summary>

**Prerequisites:**
- **macOS:** Xcode Command Line Tools (`xcode-select --install`) and Rust (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`).
- **Windows:** Rust and Visual Studio C++ Build Tools (for linking & bundled SQLite):
  ```powershell
  winget install --id Rustlang.Rustup -e
  winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
  ```
- **Linux:** Rust and a standard C toolchain (`build-essential` / `base-devel`, for bundled SQLite) — no GTK or X11 dev headers required.

**Build:**
```bash
git clone https://github.com/yoyosan/tokpulse.git
cd tokpulse
cargo build --release
```

The single ~3–4 MB binary is at `./target/release/tokpulse` (macOS / Linux) or `.\target\release\tokpulse.exe` (Windows).

</details>

### 2. Commands

```bash
# Run the native system tray / menu bar daemon (or --no-tray for headless Plasma/Waybar mode)
tokpulse tray
tokpulse tray --no-tray

# Open the live Settings UI in your browser (works even when the systray icon is disabled)
tokpulse settings

# Install login autostart (macOS LaunchAgent / Linux systemd --user / Windows Startup)
tokpulse autostart install
tokpulse autostart status
tokpulse autostart uninstall

# Install native KDE Plasma 6 panel widget (full "✦ 65 | K 47" horizontal bar on Linux/KDE)
tokpulse plasma install
tokpulse plasma status
tokpulse plasma uninstall

# Generate offline HTML dashboards + unified comparison & open in browser
tokpulse report --open

# Show active 5-hour rolling session blocks, reset countdown & KV-cache savings
tokpulse blocks

# Show daily throughput, cache hit rate, cost & KV-cache savings from history.db
tokpulse daily --days 7

# Detect local agent logs, diagnose bottlenecks & audit telemetry/harness hygiene
tokpulse doctor
tokpulse doctor --hygiene-only

# Side-by-side summary table across all detected providers
tokpulse summary

# Live terminal monitor (or Waybar JSON output for Hyprland / Sway)
tokpulse watch
tokpulse watch --waybar --once
```

### 3. Linux Desktop Setup (KDE Plasma 6, Waybar & Other DEs)

<p>
  <img src="docs/screenshots/kde-plasma-panel.png" alt="TokPulse native KDE Plasma 6 panel widget showing two active models side-by-side" height="36" />
</p>
<p>
  <img src="docs/screenshots/kde-plasma-popup.png" alt="TokPulse KDE Plasma 6 popup with 4-way diagnosis, live 5m telemetry, burn, 5h block, Comparison Report, and Settings" width="420" />
</p>

- **KDE Plasma 6 (Horizontal Panel Bar `K 30 | ✦ 91`):**
  1. Start the background daemon at login: `tokpulse autostart install` (sets up `systemctl --user` `tokpulse.service`).
  2. Install the native Plasma 6 widget: `tokpulse plasma install`.
  3. Right-click your KDE panel → **Add Widgets…** → search **"TokPulse"** → drag it onto your panel. Click any provider in the popup to open its auto-refreshed offline HTML report, click **Settings** in the popup to open the live Settings UI, or right-click the widget → **Configure TokPulse…** to customize panel font size, max concurrent models (1–3), idle label, and refresh interval.
  4. *(Optional)* Once the Plasma widget is active, click **Hide System Tray Icon** directly from the systray menu (or toggle **Show System Tray Icon** off in Settings / run `tokpulse tray --no-tray`) to remove the duplicate tray icon completely. The daemon keeps feeding the Plasma widget and OS alerts, and you can open Settings anytime directly from the Plasma widget popup (or via `tokpulse settings`).
- **Other Linux Desktops (GNOME, XFCE, Cinnamon, etc.) & Windows 10/11:**
  - Run `tokpulse autostart install` (on Windows, registers a headless `conhost.exe --headless` Startup entry with zero console window flashing and starts the tray daemon immediately; on Linux, uses native `StatusNotifierItem` / `ksni` with hover tooltips). Open **Settings…** (`Ctrl+,`) and enable **Systray Icon TPS Digits (Linux / Windows)** to render full-size brand icons with crisp anti-aliased live TPS badges that smoothly auto-cycle across concurrent active models.
- **Hyprland / Sway (Waybar):**
  - Point a Waybar `custom/tokpulse` module at `tokpulse watch --waybar --once` (`"return-type": "json"`, `"interval": 3`).

---

## Core Metrics & 4-Way Bottleneck Diagnosis

TokPulse runs as a **single ~3 MB Rust binary** (zero Python, Node, or Electron) and continuously analyzes your local agent logs to separate **model speed**, **prompt ingestion**, and **local tool/harness overhead**:

### 1. Live Token Throughput & Native Menu Bar (`tokpulse tray`)
- **Live output speed (`tok/s`), pure decode speed, effective wall-clock speed (`eff`), and visible `chars/s`** across concurrent coding sessions.
- **Multi-model side-by-side bar** when 2+ agents run simultaneously (top 2 Retina brand icons & speeds + `+N` overflow so it never hides behind a MacBook notch).
- **Colorful or monochrome** Retina icons with a **bottom-right health status dot** in both the menu bar and dropdown, a native **KDE Plasma 6 panel widget (`tokpulse plasma install`)** with horizontal multi-model display, live 5m TTFT/cache/context telemetry, clickable per-provider HTML reports, and a 1-click **Settings** button, native Linux `StatusNotifierItem` (`ksni`) tray tooltips with an optional **Systray Icon TPS Digits** toggle, and rock-solid open menus (updates defer while you browse).
- **Built-in Settings UI (`⌘,` / `Ctrl+,`, Plasma widget **Settings** button, or `tokpulse settings`)** over a loopback-only `127.0.0.1` CSPRNG session token: **Tracked Providers** toggles (defaults to **Claude Code, Gemini, and Codex / ChatGPT**; toggle any of the 7 providers live), **System / Light / Dark** theme, **Colorful / Monochrome** icons, **Health Badge**, **Show System Tray Icon** (headless toggle), **Systray Icon TPS Digits**, **Menu Bar Format**, **Multi-Model Bar**, **5-Hour Rolling Block**, **Smart OS Notifications**, **SQLite Warehouse (Refresh Reports / Export CSV / Vacuum)**, and **Custom Pricing (`pricing.toml`)**.

### 2. Prompt Processing & KV-Cache Telemetry
- **TTFT (Time To First Token):** Median & p90 wait before the first streamed block.
- **Prompt Read (`k/s`) & Fresh Prefill:** Tracks how fast the provider ingests your context and detects KV-cache invalidations.
- **KV-Cache Hit % & Dollar Savings (`$`):** Quantifies both latency speedup and API-equivalent savings from cache hits.

### 3. 4-Way Model-vs-Harness Bottleneck Diagnosis
Compares each model's live median speed against **that exact model's rolling 7-day baseline** (never mixing models) and names the real culprit:
- `🔴 Model slow` — output TPS dropped >35% below that model's 7-day baseline
- `🟠 Cache-miss prefill / Provider queue` — high TTFT with low KV-cache hit or server queue lag
- `🟡 Tools / harness bound` — ≥35% of active time spent in local tools or harness hooks, naming the exact slowest tool (`Bash`, `run_command`, `mcp__*`, etc.)
- `🟣 Thinking-heavy` — ≥50% hidden reasoning tokens reducing visible output speed
- `🟢 Healthy` — model, prefill, and harness all within normal range

### 4. Persistent SQLite Warehouse, 5-Hour Blocks & Smart Alerts
- **Local SQLite Warehouse (`~/.tokpulse/history.db`):** Preserves metadata-only history even after coding agents purge 30-day JSONL logs, powers instant 7-day baselines, tracks **5-hour rolling blocks** + **KV-cache dollar savings**, and exports RFC 4180 formula-safe CSV.
- **Smart OS Notifications:** Rate-limited (15m cooldown) native alerts on macOS, Linux, and Windows when a model is throttled or a KV-cache bust hits.

### 5. Read-Only Privacy & Harness Hygiene Audit (`tokpulse doctor`)
Runs 100% offline with zero network calls and zero secret output (or fast-path with `tokpulse doctor --hygiene-only`):
- **Telemetry Opt-Out Audit:** checks local opt-out flags for Claude Code (`DISABLE_TELEMETRY`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, `DISABLE_ERROR_REPORTING` in env or `~/.claude/settings.json`), Codex (`[analytics] enabled = false` in `~/.codex/config.toml`), and Kimi Code (`telemetry = false` in `~/.kimi-code/config.toml`).
- **Harness Overhead & Log Bloat:** flags high MCP server / hook / plugin counts (including hot `PreToolUse` / `PostToolUse` hooks) that inflate TTFT and tool latency, and reports local agent log directories exceeding `5.0 GiB`.

---

## Offline HTML Dashboards & Reporting

Run `tokpulse report --open` (or press **`⌘C`** / **`Ctrl+C`** in the tray menu) to generate self-contained, strictly offline HTML dashboards (**Apache ECharts 6** bundled, interactive zoom/crosshairs/PNG export, click-to-sort tables with plain-English column tooltips, `default-src 'none'` CSP) for **every provider** plus a **unified all-providers comparison** with a 1-click top switcher bar:

### All-Providers Comparison (`compare.html`)
Side-by-side output TPS, rolling 7-day baselines, long-reply (`≥500 tok`) speed, pure decode speed, effective wall-clock speed, apples-to-apples **visible `chars/s`**, prompt-read tok/s, TTFT, KV-cache hit rate, model time share, and API-equivalent cost:

![TokPulse All-Providers Comparison Dashboard](docs/screenshots/compare-dashboard.png)

### Per-Provider Deep-Dive (`claude.html`, `gemini.html`, `codex.html`, …)
KPI summary cards, daily per-model output TPS with 10th–90th percentile bands & effective-speed overlay, daily prompt-processing speed & TTFT (`med` + `p90`), interactive weekday × hour speed heatmap, and long-reply scatter plots:

![TokPulse Per-Provider Throughput & Prompt-Processing Report](docs/screenshots/provider-dashboard.png)

---

## Supported Coding Agents

| Agent | Default Local Log Path | Captured Metrics |
|---|---|---|
| **Claude Code** | `~/.claude/projects/**/*.jsonl` | Output TPS, TTFT, Prompt Read, Prefill, Tool vs Harness split |
| **Gemini (Antigravity)** | `~/.gemini/antigravity/{brain,conversations}` | Output TPS, sub-second SQLite TTFT, Prompt Read, Tool attribution |
| **Codex / ChatGPT** | `~/.codex/sessions/**/rollout-*.jsonl` | Output TPS, TTFT (first output item), Prompt Read, Tool attribution |
| **DeepSeek** | `~/.dsh/sessions/**/session*.jsonl.zstd`, `~/.deepseek/**/*.jsonl` + **auto-routed** | DeepSeek Harness CLI (`dsh`) + TTFT, cache & tool attribution (DeepSeek models only), plus any `deepseek*` model logged via another harness |
| **Kimi Code** | `~/.kimi-code/sessions/**/wire.jsonl` | Exact ms `step.begin`→`usage.record`, Tool vs Harness split |
| **ZCode / GLM** | `~/.zcode/cli/rollout/model-io-*.jsonl` | Exact `durationMs`, reasoning-aware stats |
| **OpenCode** | `~/.local/share/opencode/opencode.db` | Read-only indexed SQLite queries, reasoning & cache stats |

---

## TokPulse for Dummies (What Do All These Numbers Mean?)

New to AI metrics? No jargon required — here is every number in plain English:

### 1. The Basics: Typing Speed
- **Token:** A small chunk of text (~¾ of an English word, or ~3–4 characters of code). AI models read and write in tokens.
- **`tok/s` or `t/s` (Output Speed):** How fast the AI types its reply. Higher = faster.
  - **Med tok/s (Median):** The typical middle speed (ignores weird 1-second outliers).
  - **7d Base (7-Day Baseline):** How fast *that exact model* normally ran over the last 7 days. If today is way below this, the AI provider is likely overloaded or throttling.
  - **Long ≥500:** Speed on longer answers (500+ tokens). Short replies look slower because waiting time before typing starts dominates.
  - **Pure Decode:** True typing speed *after* the AI finishes reading your prompt (strips out the initial wait).
  - **Effective (`eff`):** Your *real-world* speed including the time your computer spends running local tools (terminal commands, tests, file edits) between AI replies. If Output is `120 t/s` but Effective is `45 t/s`, the AI is fast — your local tools are the bottleneck!
  - **Visible `ch/s` (Characters/sec):** Readable characters shown on screen per second. Different AIs pack different characters per token (and some hide "thinking" tokens), so `ch/s` is the fairest apples-to-apples speed comparison across providers.

### 2. Reading Your Prompt (Before Typing Starts)
Before an AI can write a single word, it has to read your prompt, chat history, and open files:
- **TTFT (Time To First Token):** Seconds you stare at a spinner before the first word appears. Lower = snappier.
- **Prompt Read (`k/s`):** Thousands of prompt tokens per second the AI read before replying.
- **Fresh Prefill:** Speed of reading brand-new, uncached text (slower than reading from cache).
- **KV-Cache Hit % & Cache Saved (`$`):** Think of KV-cache as the AI's short-term memory. When 95% of your chat is cached, the AI skips re-reading it — making replies **much faster** and **~90% cheaper**. If cache hit suddenly drops below 50% (*"cache bust"*), replies get noticeably slower and pricier.

### 3. Model vs. Tools vs. Harness (`Model %`)
When a coding session feels slow, TokPulse splits your time into three buckets:
- **Model:** Time waiting on the AI server to think and generate text.
- **Tools:** Time your own machine spent running commands (`Bash`, tests, linters, MCP servers).
- **Harness:** Time the coding app itself (Claude Code, Antigravity, Codex, etc.) spent gluing things together (hooks, summarizing context, building prompts).

### 4. Memory Limits & Rate-Limit Windows
- **Context Window (`ctx 140k / 200k`):** The AI's maximum conversation memory. Shown quietly inside each provider's submenu so you can see how large the current prompt context has grown.
- **5-Hour Rolling Block (`5h block`):** Many AI subscriptions measure usage in rolling 5-hour windows. TokPulse shows your usage in the current window, how much money KV-caching saved you, and when it resets.
- **API Cost (API-Equivalent):** What your usage would cost at public pay-as-you-go API list prices (useful even on flat-rate subscriptions to see real value and cache savings).

### 5. Traffic-Light Health Dots
- `🟢` **Healthy** — Model, prompt reading, and tools are all running normally.
- `🟡` **Tools / harness bound** — The AI is fast; your local commands or harness hooks are taking most of the time.
- `🟠` **Slow start** — High TTFT caused by server queue lag or a KV-cache miss.
- `🔴` **Model slow** — The AI is >35% slower than its own 7-day average.
- `🟣` **Thinking-heavy** — Over half the AI's tokens are hidden internal reasoning rather than visible output.

---

## Tray Shortcuts & Configuration

| Shortcut (macOS / Win & Linux) | Action |
|---|---|
| `⌘C` / `Ctrl+C` | Open All-Providers Comparison HTML dashboard |
| `⌘R` / `Ctrl+R` | Refresh all HTML reports & rolling 7-day baselines |
| `⌘,` / `Ctrl+,` | Open live Settings UI |
| `⌘Q` / `Ctrl+Q` | Quit TokPulse |

- **Preferences:** `~/.tokpulse/config.json` (`0600` permissions) — `enabled_providers` (defaults to `["claude", "gemini", "codex"]`), `theme` (`system`/`light`/`dark`), `colorful_icons`, `show_tray_icon` (default `true`; set `false` for headless Plasma/Waybar mode), `show_health_badge`, `tray_icon_tps` (optional live TPS digits inside the Linux/Windows tray icon, default `false`), `multi_model_bar`, `show_5h_block`, `bar_format` (`clean_tps`/`out_prompt`/`out_eff`), `notify_model_slow`, `notify_cache_bust`, `poll_secs`.
- **Custom Pricing:** `~/.tokpulse/pricing.toml` (`0600` permissions) — override any model's rates or add `$0` local Ollama / vLLM models:
  ```toml
  # "model-pattern" = [input_per_1m, output_per_1m, cache_write_per_1m, cache_read_per_1m]
  "deepseek-chat" = [0.28, 0.42, 0.28, 0.028]
  "ollama/*" = [0.0, 0.0, 0.0, 0.0]
  ```

---

## Privacy & Security

- **Zero outbound network access:** Strictly offline — no telemetry, no update pings, no external CDN calls. The tray daemon exposes only a read-only loopback endpoint (`http://127.0.0.1:47621/live.json`) for local desktop widgets (like the KDE Plasma 6 Plasmoid) and a loopback-only CSPRNG-authenticated Settings UI.
- **Read-only log access:** Agent SQLite databases are opened with `SQLITE_OPEN_READ_ONLY`; provider logs are never modified.
- **Metadata only & hardened local storage:** `~/.tokpulse/` is `0700` and config, `history.db`, reports, and RFC 4180 formula-safe CSV exports are `0600`, storing only numeric timestamps, token counts, model IDs, tool names, and sanitized project basenames — never prompt contents, code snippets, or credentials.
- **Audited supply chain:** CI enforces `rustfmt`, strict `clippy -D warnings`, `cargo-deny` (RustSec advisories + license compliance), unit & integration tests, and 3-OS builds on every commit. See [SECURITY.md](SECURITY.md).

---

## Roadmap

- [x] **Phase 1:** Rust core engine, cross-platform provider adapters, 4-way diagnosis, offline HTML reports, CLI (`doctor`, `summary`, `report`)
- [x] **Phase 2:** Native cross-platform system tray, multi-model side-by-side bar, live Settings UI, SQLite warehouse (`history.db`), 5h blocks & daily CLI, Smart OS notifications, DeepSeek & OpenCode adapters, custom `pricing.toml`, `tokpulse watch` TUI + Waybar JSON, cross-platform `autostart`, CI + `cargo-deny`
- [x] **Phase 3:** Automated multi-OS GitHub Releases (macOS arm64/x86_64, Linux x86_64, Windows x86_64 + `SHA256SUMS.txt`), 1-line `install.sh` & `install.ps1`, Homebrew formula (`Formula/tokpulse.rb`), and AUR `PKGBUILD`
- [ ] **Phase 4:** More community adapters (Cursor, Cline, Windsurf, Aider) — see [CONTRIBUTING.md](CONTRIBUTING.md)

## License

MIT — see [LICENSE](LICENSE).
