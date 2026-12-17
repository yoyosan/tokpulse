# Contributing to TokPulse

Adding a new AI coding agent provider takes one file!

## Adding a Provider Adapter

1. Add a variant to `ProviderId` in `src/model.rs` (slug, display name, accent color, context window, and approximate list pricing).
2. Create `src/providers/<your_provider>.rs` implementing `ProviderAdapter`:
   - `default_root()` — resolve cross-platform path via `dirs::home_dir()` (works on macOS, Linux, and Windows).
   - `collect()` — parse local session logs in parallel with `rayon` into normalized `RequestRecord` structs.
3. Register the adapter in `all_adapters()` in `src/providers/mod.rs`.
4. Add unit tests with anonymized synthetic fixtures (never commit real personal transcripts).

## Running Checks

```bash
cargo fmt --check
cargo clippy --all-targets
cargo test
```
