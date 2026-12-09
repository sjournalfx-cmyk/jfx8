Use the `migrate-to-rust` skill (in ~/.config/opencode/skills/migrate-to-rust) and follow its stages, telemetry and 5-iteration self-heal cap. Local codebase, this repo, already trusted, so Stage 0 confirmation is granted.
Earlier phases live in rust/ (Cargo workspace). Do not break them: `cargo test --workspace` must still pass. Do not edit or delete any original TS/Python files, vercel.json, package.json or the .github folder. Never commit secrets, keys, tokens or .env files; config comes only from env vars with the same names the original code reads, and each crate gets a .env.example with names only.
Rules: `#![forbid(unsafe_code)]`, <=400 LOC per file, rustdoc, `cargo clippy --all-targets -- -D warnings` clean, `cargo fmt --check` clean. No real network calls in tests (use traits and mocks). Append telemetry to migration/migration_telemetry.json (keep earlier entries).
Budget: finish well within 90 minutes. If running short, stop porting new items, make everything compile and pass tests, and write the report. Be honest about failures in the report.


Phase 4 of the JFX Rust migration (WebAssembly analytics core).
Scope: the pure trade-statistics maths used by components/Analytics.tsx, components/analytics/*.tsx, components/Dashboard.tsx and any utils/lib they import (win rate, profit factor, expectancy, drawdown, R-multiples, streaks, per-day/session breakdowns). Find the pure functions; do not port React components.
Output: new crate rust/crates/jfx_stats (pure Rust lib, no I/O) plus wasm-bindgen exports, built with `wasm-pack build --target web` into rust/crates/jfx_stats/pkg (gitignore pkg), and a typed TS wrapper rust/wasm/jfxStats.ts with the same function signatures as the TS originals. Do NOT edit any existing React/TS file; wiring it in is a later decision.
Parity: rust/parity_stats.sh (or a node script) running the original TS functions and the WASM functions on the same fixture trades and diffing results (float tolerance 1e-9). Include a benchmark on 10k synthetic trades.
Outputs: migration/phase4-blueprint.md, migration/phase4_infographic.html, migration/PHASE4-REPORT.md.
