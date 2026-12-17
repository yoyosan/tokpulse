# Security Policy

## Privacy & Threat Model
TokPulse is designed to be **100% local and read-only**:
- **Zero network requests:** TokPulse never phones home, sends telemetry, or downloads external assets.
- **Isolated `unsafe` FFI:** `unsafe_code = "deny"` is enforced crate-wide in `Cargo.toml`, with a single scoped exception in `src/macos_menu.rs` for macOS AppKit `NSTextAttachment` icon rendering and `NSRunLoop` menu-tracking checks.
- **Read-only agent log access:** SQLite databases are opened with `SQLITE_OPEN_READ_ONLY`; provider logs are never modified.
- **Metadata only:** Reports and caches store numeric metrics, model IDs, tool names, and sanitized project basenames — never prompt contents, code snippets, or API keys.

## Reporting a Vulnerability
If you discover a security or privacy issue (for example, accidental leakage of prompt content or unsafe HTML injection in generated reports), please **do not** open a public issue.

Instead, use GitHub's private Security Advisory reporting on this repository or email `contact@handcraftsoftware.ro` with reproduction steps. We will acknowledge reports within 72 hours.
