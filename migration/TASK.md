Phase 1 of the JFX Rust migration. Use the `migrate-to-rust` skill (in ~/.config/opencode/skills/migrate-to-rust) and follow its stages, telemetry and 5-iteration self-heal cap.

Scope (local codebase, this repo, already trusted, so Stage 0 confirmation is granted):
1. scripts/forexfactory/ (the ForexFactory economic-calendar scraper package) + scripts/get_forexfactory_calendar.py
2. bar_replay.py

Out of scope, do NOT touch: anything using the MetaTrader5 Python library (scripts/mt5.py, open_position.py, close_position.py, close_all.py, get_history.py, public/jfx_bridge*.py, public/build_bridge.py), vps-manager-main.py, all TypeScript/React, api/, and every existing file outside the new folders below. Do not delete or edit the Python originals.

Output:
- A Cargo workspace in `rust/` with crates `ff_calendar` (lib + `ff-calendar` CLI matching the Python CLI's args and CSV/JSON output) and `bar_replay` (lib + CLI). `#![forbid(unsafe_code)]`, <=400 LOC per file, rustdoc, cargo clippy with 0 warnings, cargo test passing. No network calls in tests: use saved HTML fixtures (copy any existing fixtures; otherwise create small synthetic ones).
- A parity test script `rust/parity.sh` that runs the Python and Rust versions on the same fixture input and diffs the output.
- Write the blueprint to `migration/phase1-blueprint.md`, telemetry to `migration/migration_telemetry.json`, and the infographic to `migration/phase1_infographic.html`.
- Finish with `migration/PHASE1-REPORT.md`: what was ported, test/clippy/parity results, and what is still incomplete. Be honest about any failures.
- Never commit secrets or .env files. Do not touch the .github folder.
