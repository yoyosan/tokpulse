# Changelog

All notable changes to **TokPulse** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.11] - 2027-01-02

### Added
- **Read-only Privacy & Harness Hygiene Audit (`tokpulse doctor`, `tokpulse doctor --hygiene-only`, `src/hygiene.rs`)**:
  - **Telemetry opt-out audit**: checks local opt-out settings offline with zero network calls and zero secret output for Claude Code (`DISABLE_TELEMETRY`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, `DISABLE_ERROR_REPORTING` in env or `~/.claude/settings.json`), Codex (`[analytics] enabled = false` in `~/.codex/config.toml`), and Kimi Code (top-level `telemetry = false` in `~/.kimi-code/config.toml`).
  - **Harness overhead & log bloat hygiene**: counts enabled MCP servers, hooks (highlighting hot `PreToolUse` / `PostToolUse` handlers), and plugins across Claude Code, Codex (deduplicating `.env`/`.tools.*` subtables), and OpenCode, and measures raw local agent log directories in parallel (flagging directories `>= 5.0 GiB`).

### Security & Dependencies
- Updated `zbus` from `5.19.2` to `5.19.3` (and `zbus_macros` to `5.19.3`) to resolve `RUSTSEC-2026-0752` (D-Bus service deadlock).
- Upgraded `tray-icon` from `0.28.0` to `0.29.0`.

## [0.1.10] - 2026-12-31

### Added
- **Native DeepSeek Harness CLI (`dsh`) tracking (`src/providers/deepseek.rs`, `src/providers/mod.rs`)**:
  - Added pure-Rust streaming zstd decompression (`ruzstd` `0.9`, zero C dependencies) supporting concatenated multi-frame `~/.dsh/sessions/**/session*.jsonl.zstd` logs (plus plain `.jsonl`).
  - Parses `dsh` v1–v4 sessions with zero-bloat typed `serde` visitors, skipping streaming chunk noise and capturing millisecond TTFT, uncached `inputTokens`, KV-cache reads, reasoning/text counts, and tool-gap attribution (grouping `dsh-review.*` temp dirs cleanly as `dsh-review`).
  - Strictly filters `dsh` sessions to `deepseek*` / `deepseek-official` turns so local (`omlx`, `mlx-dspark`) and other providers (`kimi-coding`, `zai`) are not mixed into DeepSeek stats.
- **DeepSeek 1M context window (`src/model.rs`)**: Updated context window calculation to `1,000,000` for DeepSeek `flash` and `v4` models.

## [0.1.9] - 2026-12-30

### Performance
- **Massive memory footprint reduction (2.8 GiB → ~20–146 MB peak, 1.1 GiB → ~40–140 MB RSS)**:
  - **Streaming JSONL reader & bounded `Arc` parse cache (`src/providers/mod.rs`)**: Replaced whole-file `read_lossy_lines` with streaming `for_each_lossy_line` (64 KB `BufReader`, shrinks buffer after >256 KB lines), switched `FILE_PARSE_CACHE` to `Arc<Vec<RequestRecord>>` capped at 64 entries with LRU eviction, skipped caching on full scans, added `filter_recent_records`, and added per-adapter `sync_all_to_db`.
  - **Typed zero-bloat parsers (`src/providers/`)**: Streamed all 6 JSONL providers and added custom streaming `serde` visitors in `claude.rs` and `gemini.rs` that count characters in-place and skip base64/tool payloads with zero heap allocation.
  - **SQLite-backed incremental reports & WAL hygiene (`src/db.rs`, `src/report.rs`, `src/tray.rs`)**: Capped SQLite `cache_size = -4000` (~4 MB), enabled `wal_autocheckpoint = 1000` + periodic `wal_checkpoint(TRUNCATE)`, synced only the last 24h on tray background refreshes, rendered dashboards one provider at a time from SQLite, and skipped idle 15-minute rewrites when no new activity occurred.
  - **Bounded threads & macOS heap trimming (`src/tray.rs`, `src/main.rs`, `src/macos_menu.rs`)**: Capped Rayon to 2 threads in `tokpulse tray` (4 in `tokpulse report`), wrapped AppKit menu calls in `autoreleasepool`, and purged empty macOS `libmalloc` magazines via `malloc_zone_pressure_relief` after report regeneration.

## [0.1.8] - 2026-12-23

### Added
- **Windows Scoop & Winget v1.9 packaging**: Added `packaging/scoop/tokpulse.json` and `packaging/winget/` manifests for easy Windows installation and updates.

### Fixed
- **Linux logout/shutdown crash loop (`src/autostart.rs`, `src/tray.rs`)**:
  - Added `PartOf=graphical-session.target` to the generated `systemd --user` `tokpulse.service` unit so systemd stops TokPulse cleanly when the graphical session ends instead of crash-looping after logout.
  - Replaced `tao`/GTK3 on Linux with a pure `std::sync::mpsc` event loop (since Linux already uses pure-DBus `ksni`) and made tray initialization fall back gracefully instead of panicking — eliminating Wayland `Broken pipe` exits, `Failed to initialize GTK` panics, and all GTK3/X11 runtime library dependencies on Linux (linking only `libc`, `libm`, and `libgcc_s`).
- **Parallel tool attribution (`src/engine.rs`)**: Excluded instant meta-tools (`update_focus`, `update_steps`, etc.) in parallel tool batches so slowest-tool bottleneck attribution stays accurate.

## [0.1.7] - 2026-12-20

### Added
- **Visible running version across all UIs**: Added a muted `TokPulse v0.1.7` footer to the tray dropdown (macOS, Windows, Linux), a `v0.1.7 · 100% Local` badge to the Settings UI header, and a `"version"` field in `live.json` rendered in the KDE Plasma 6 widget popup.

### Packaging & Docs
- **Arch / CachyOS AUR `PKGBUILD`**: Added `options=('!strip' '!debug')` so prebuilt binaries install cleanly without debug-package errors.
- **README**: Added a KDE Plasma 6 widget popup preview screenshot (`docs/screenshots/kde-plasma-popup.png`).

## [0.1.6] - 2026-12-20

### Added
- **1-click Settings button in the KDE Plasma 6 widget popup**: Added a **Settings** button right beside **Comparison Report** in the Plasmoid popup so users with the system tray icon hidden can open the live Settings UI directly without a terminal.
- **Refresh Reports button & tab deduplication in Settings UI**: Added `POST /api/reports/refresh` and a **Refresh Reports** button under *Local SQLite Warehouse* for on-demand offline HTML dashboard regeneration when running tray-less, plus `BroadcastChannel` tab deduplication and live cross-tab config sync.

### Fixed
- **Claude Code glyph color on Linux/KDE**: Replaced `✳` (`U+2733`, which Qt/Noto Color Emoji rendered as a green square button ignoring `#d97757` terracotta tinting) with non-emoji `✽` (`U+273D`).

### Security
- **Hardened `127.0.0.1:47621/live.json` endpoint**: Enforced strict loopback `Host` validation (`127.0.0.1:47621` / `localhost:47621`), rejected requests with `Origin` or cross-site `Sec-Fetch-Site` headers (`403 Forbidden`), and kept `settings_url` strictly in memory (never written to `~/.tokpulse/live.json` on disk).

## [0.1.5] - 2026-12-20

### Added
- **1-line Windows PowerShell installer (`install.ps1`)**: Downloads the latest `x86_64-pc-windows-msvc.zip` + `SHA256SUMS.txt` from GitHub Releases (TLS 1.2 + PowerShell 5.1 & 7 compatible), verifies the SHA-256 checksum, extracts `tokpulse.exe` to `%LOCALAPPDATA%\tokpulse\bin`, and updates User `PATH` with no admin/UAC prompt (`irm https://raw.githubusercontent.com/yoyosan/tokpulse/main/install.ps1 | iex`).

### Changed
- **Full-size auto-cycling square system tray icon (Windows & Linux)**: Enlarged the brand glyph inside the 64×64 square tray icon (`60×60` with compact bottom TPS pill overlay and single top-right health badge; `64×64` when TPS digits are off), and switched multi-model mode on square trays to smoothly auto-cycle through all concurrent active models each poll tick so every model stays bold and readable at 16–24px taskbar sizes.
- **Clearer post-install next steps (`install.ps1`, `install.sh`)**: Highlighted `tokpulse autostart install` (start now & at login) first alongside `tokpulse tray` as the foreground option.

### Fixed
- **Headless Windows login autostart (`src/autostart.rs`)**: `tokpulse autostart install` now registers `conhost.exe --headless "<exe>" tray` in `HKCU\...\Run` and starts the tray daemon immediately with `CREATE_NEW_PROCESS_GROUP` (zero stray console window on login), silences raw `reg.exe` errors in `autostart status` while also reporting live `running` state, and makes `autostart uninstall` idempotent.
- **Windows 10/11 toast notifications (`src/notify.rs`)**: Fixed PowerShell 5.1 `Collection was modified` error by using `.Item(0)`/`.Item(1)` on WinRT `XmlNodeList`, switched to Windows PowerShell's registered AUMID so Action Center delivers toasts cleanly, and added `CREATE_NO_WINDOW` (`0x0800_0000`) to eliminate console flashes.
- **Windows tray hover tooltip truncation (`src/live.rs`, `src/tray.rs`)**: Formatted a concise <=127 UTF-16 code-unit tooltip on Windows (`NOTIFYICONDATAW.szTip` limit) with surrogate-safe truncation instead of clipping mid-sentence.
- **Windows path & URL polish (`src/providers/claude.rs`, `src/live.rs`)**: Stripped Windows `C--Users-<user>-` project prefixes in Claude Code log parsing and emitted RFC 8089 `file:///C:/...` URLs in `live.json`.

## [0.1.4] - 2026-12-19

### Added
- **Option to disable the system tray icon (`show_tray_icon` / `--no-tray`)**: Added a **Show System Tray Icon** toggle in Settings (`~/.tokpulse/config.json`, default `true`), a 1-click **Hide System Tray Icon** action in the systray menu whenever the Plasma widget is actively polling, and a `tokpulse tray --no-tray` CLI flag to run headless while still serving the KDE Plasma 6 widget (`live.json` + loopback HTTP), SQLite warehouse, and OS notifications.
- **`tokpulse settings` command & live config reload**: Added a standalone `tokpulse settings` CLI command to open the loopback Settings UI even when the systray icon is disabled, and automatic `~/.tokpulse/config.json` reload in the running daemon so external edits apply live without restarting.
- **Native KDE Plasma 6 *Configure TokPulse…* dialog**: Added KConfigXT settings (`contents/config/main.xml`, `config.qml`, `configGeneral.qml`) to customize panel font size (10–20px), max concurrent panel models (1–3), idle label visibility, and poll interval directly from Plasma.
- **Arch / CachyOS AUR package (`tokpulse-bin`)**: Added `packaging/aur/tokpulse-bin/PKGBUILD` and `.SRCINFO`, plus a KDE Plasma 6 panel preview screenshot in `README.md`.

### Changed
- **Automatic background HTML report generation**: `tokpulse tray` now generates missing/stale offline HTML reports on startup and refreshes them alongside the 15-minute baseline update so clicking any provider or comparison link in the Plasma widget always opens fresh dashboards.

## [0.1.3] - 2026-12-19

### Added
- **Native KDE Plasma 6 panel widget (`dev.tokpulse.widget`)**: Embedded Plasmoid managed via `tokpulse plasma install|uninstall|status` showing a horizontal multi-model panel bar (`✦ 65 | K 47` + health dots and `+N` overflow) and an interactive popup with verdict, live 5m telemetry (`TTFT`, `cache %`, context window, active sessions, slowest tool), 30m burn, 5h rolling block, clickable per-provider HTML reports, and a 1-click comparison report button.
- **Read-only loopback live endpoint (`http://127.0.0.1:47621/live.json`)**: Served alongside `~/.tokpulse/live.json` so Qt 6.8+ / Plasma 6 QML widgets can poll live metrics without requiring `QML_XHR_ALLOW_FILE_READ`.
- **Native Linux `ksni` system tray backend**: Switched Linux from `libappindicator`/GTK3 to `tray-icon`'s `ksni` (`StatusNotifierItem`) backend, adding real KDE hover tooltips, in-memory 64×64 `IconPixmap` updates (no temp PNG directory churn or `bwrap`/`glycin` child processes), and native in-place `dbusmenu` updates.
- **Settings toggle for systray TPS digits (`tray_icon_tps`)**: Added **Systray Icon TPS Digits (Linux / Windows)** in the live Settings UI (defaults to `false` for a clean brand glyph + health dot alongside the Plasma widget; when enabled, renders live TPS inside a rounded dark pill using smooth anti-aliased vector digits).

### Changed
- Replaced the blocky 5×7 bitmap systray digits with pixel-space SDF anti-aliased geometric sans-serif digits and a cleaner rounded pill.
- Avoided unnecessary tray icon redraws when `tray_icon_tps` is disabled (cache key only tracks TPS when digits are drawn).
- Updated Linux build prerequisites and configuration docs in `README.md` (`libayatana-appindicator3-dev` is no longer required).

### Fixed
- Fixed Qt 6 QML type errors in the Plasma 6 widget (`font.pixelSize` integers, strict boolean `visible` bindings, and `Layout` sizing).
- Fixed light/dark theme hover and active-card contrast in the Plasma 6 widget.

## [0.1.2] - 2026-12-19

### Added
- Rendered live TPS digits directly inside the 64×64 Linux/Windows square system tray icon for desktop environments that ignore tray text labels.
- Added hero menu bar preview screenshot to `README.md`.

### Changed
- Reorganized `README.md` to lead with Quick Start, live metrics, and 4-way bottleneck diagnosis before offline dashboards, and collapsed the Build from Source section.
- Updated `Formula/tokpulse.rb` with `v0.1.1` checksums.

### Fixed
- Fixed stale KDE `dbusmenu` submenu labels on Linux by rebuilding the menu when provider row labels changed.

## [0.1.1] - 2026-12-17

### Added
- Added 1-line `install.sh` installer with SHA-256 checksum verification for macOS and Linux.
- Added Homebrew formula (`Formula/tokpulse.rb`).

### Changed
- Removed `compaction_soon` warning from the health status badge, OS alerts, and `README.md` glossary so context size is shown quietly without noisy warnings.

## [0.1.0] - 2026-12-17

### Added
- **Core throughput & 4-way diagnosis engine**: Local, zero-telemetry Rust analyzer separating model speed (`tok/s`, pure decode, `eff`, visible `ch/s`), prompt ingestion (`TTFT`, prompt read `k/s`, fresh prefill, KV-cache hit % & dollar savings), and local tool/harness overhead against per-model rolling 7-day baselines.
- **7 coding agent adapters**: Claude Code, Gemini (Antigravity), Codex / ChatGPT, DeepSeek (standalone + automatic cross-harness routing), Kimi Code, ZCode / GLM, and OpenCode.
- **Native cross-platform system tray & menu bar (`tokpulse tray`)**: Multi-model side-by-side bar, colorful/monochrome brand icons with health status badges, System/Light/Dark contrast palettes, inline macOS Retina dropdown icons, keyboard shortcuts, and deferred updates while browsing open menus.
- **Live loopback-only Settings UI (`⌘,` / `Ctrl+,`)**: CSPRNG session-token authenticated local web UI for tracked provider toggles, theme, icon style, health badge, bar format, multi-model bar, 5h block toggle, poll interval, notifications, SQLite warehouse CSV export/vacuum, and custom `pricing.toml`.
- **Offline HTML dashboards (`tokpulse report`)**: Self-contained **Apache ECharts 6.1.0** per-provider and all-providers comparison dashboards with 1-click switcher navbar, click-to-sort columns, plain-English column tooltips, and `default-src 'none'` CSP.
- **Persistent SQLite warehouse (`~/.tokpulse/history.db`)**: Preserves metadata-only history, powers instant 7-day baselines, 5-hour rolling block tracking (`tokpulse blocks`), daily rollups (`tokpulse daily`), and formula-safe CSV export.
- **CLI & ecosystem tools**: `tokpulse doctor`, `tokpulse summary`, `tokpulse watch` (live TUI + `--waybar` JSON output), `tokpulse autostart` (macOS LaunchAgent / Linux `systemd --user` / Windows Startup), Smart OS notifications, `README.md` plain-English glossary, CI (`rustfmt`, `clippy -D warnings`, `cargo-deny`), unit & integration tests, and multi-OS GitHub Release workflow.

### Security
- Hardened loopback Settings HTTP server (Host/Origin validation, CSPRNG token, concurrency & size limits), `0700`/`0600` local state permissions, RFC 4180 formula-safe CSV export, `SQLITE_OPEN_READ_ONLY` agent log reads, and `rusqlite 0.44` upgrade (CVE-2026-119375).

[0.1.8]: https://github.com/yoyosan/tokpulse/compare/v0.1.7...v0.1.8
[0.1.7]: https://github.com/yoyosan/tokpulse/compare/v0.1.6...v0.1.7
[0.1.6]: https://github.com/yoyosan/tokpulse/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/yoyosan/tokpulse/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/yoyosan/tokpulse/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/yoyosan/tokpulse/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/yoyosan/tokpulse/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/yoyosan/tokpulse/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/yoyosan/tokpulse/releases/tag/v0.1.0
