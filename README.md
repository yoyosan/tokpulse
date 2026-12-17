# TokPulse

> **Is the model slow today, or is it your harness?**

**TokPulse** is a **100% local, zero-telemetry**, cross-platform (macOS, Windows, Linux) throughput, prompt-processing, and model-vs-harness bottleneck monitor for AI coding agents.

It reads your existing local agent logs (no proxy, no API keys, no network calls) and tells you:
- **Output TPS** (median, p90, long-reply ≥500 tok, and **rolling 7-day per-model baseline**)
- **Prompt Processing Speed & TTFT** (total prompt-read tok/s, uncached prefill tok/s, KV-cache hit %)
- **4-Way Bottleneck Diagnosis** — instantly separates:
  - `🔴 Model slow` (throttled/degraded vs that exact model's 7-day baseline)
  - `🟠 Cache-miss prefill` / `Provider queue` / `Context compaction soon`
  - `🟡 Tools / harness bound` (with **tool-by-tool attribution** naming the slowest tool/MCP)
  - `🟣 Thinking-heavy` (high raw tok/s, low visible speed due to hidden reasoning)
- **Apples-to-apples visible `chars/s`** across different tokenizers
- **Parallel-session interval merging** so concurrent tabs/subagents never double-count wall-clock time

## Supported Coding Agents

| Agent | Default Log Location | Metrics |
|---|---|---|
| **Claude Code** | `~/.claude/projects/**/*.jsonl` | Output TPS, TTFT, Prompt Read, Prefill, Tool vs Harness split |
| **Gemini (Antigravity)** | `~/.gemini/antigravity/{brain,conversations}` | Output TPS, sub-second DB TTFT, Prompt Read, Tool attribution |
| **Codex / ChatGPT** | `~/.codex/sessions/**/rollout-*.jsonl` | Output TPS, TTFT (first output item), Prompt Read, Tool attribution |
| **Kimi Code** | `~/.kimi-code/sessions/**/wire.jsonl` | Exact ms `step.begin`→`usage.record`, Tool vs Harness split |
| **ZCode / GLM** | `~/.zcode/cli/rollout/model-io-*.jsonl` | Exact `durationMs`, reasoning-aware stats |

## Quick Start

```bash
# Build from source (macOS, Windows, Linux)
cargo build --release

# Detect local agent logs & run live model-vs-harness diagnosis
./target/release/tokpulse doctor

# Side-by-side summary table across all detected providers
./target/release/tokpulse summary

# Generate offline HTML dashboards + unified comparison & open in browser
./target/release/tokpulse report --open

# Run the native system tray / menu bar daemon (macOS, Windows, Linux)
./target/release/tokpulse tray

# Live terminal monitor (or Waybar JSON for Linux Hyprland/Sway)
./target/release/tokpulse watch
./target/release/tokpulse watch --waybar --once

# Install login autostart (macOS LaunchAgent / Linux systemd --user / Windows Startup)
./target/release/tokpulse autostart install
```

## Privacy & Security Guarantees
- **Strictly offline:** Zero network requests, zero analytics, Chart.js bundled locally, strict HTML CSP (`default-src 'none'`).
- **Read-only:** Never modifies any provider's logs or SQLite databases (`SQLITE_OPEN_READ_ONLY`).
- **Metadata only:** Never exports prompt text, code snippets, or usernames.

## Roadmap
- [x] Phase 1: Rust core engine, 5 cross-platform provider adapters, 4-way diagnosis, offline HTML reports, CLI (`doctor`, `summary`, `report`)
- [x] Phase 2: Native cross-platform system tray (`tray-icon` + `muda` + `tao`), `tokpulse watch` live TUI + Waybar JSON, cross-platform `autostart` installer
- [ ] Phase 3: Signed releases via GitHub Actions (Homebrew, `winget`, `.AppImage`, `.deb`, AUR)
- [ ] Phase 4: Community adapters (Cursor, OpenCode, Cline, Windsurf, Aider)

## License
MIT — see [LICENSE](LICENSE).
