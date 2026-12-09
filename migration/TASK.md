Use the `migrate-to-rust` skill (in ~/.config/opencode/skills/migrate-to-rust) and follow its stages, telemetry and 5-iteration self-heal cap. Local codebase, this repo, already trusted, so Stage 0 confirmation is granted.
Earlier phases live in rust/ (Cargo workspace). Do not break them: `cargo test --workspace` must still pass. Do not edit or delete any original TS/Python files, vercel.json, package.json or the .github folder. Never commit secrets, keys, tokens or .env files; config comes only from env vars with the same names the original code reads, and each crate gets a .env.example with names only.
Rules: `#![forbid(unsafe_code)]`, <=400 LOC per file, rustdoc, `cargo clippy --all-targets -- -D warnings` clean, `cargo fmt --check` clean. No real network calls in tests (use traits and mocks). Append telemetry to migration/migration_telemetry.json (keep earlier entries).
Budget: finish well within 90 minutes. If running short, stop porting new items, make everything compile and pass tests, and write the report. Be honest about failures in the report.


Phase 3 of the JFX Rust migration (VPS manager).
Scope: vps-manager-main.py (FastAPI + httpx + subprocess). Port to a new crate rust/crates/vps_manager: an Axum server binary `vps-manager` with the same routes, API-key header auth (constant-time compare like hmac.compare_digest), CORS, request/response JSON shapes and status codes. Subprocess calls go through a trait so tests never run real system commands; validate/whitelist every argument passed to a command (no shell injection). Do not touch any MT5 or bridge scripts.
Parity: rust/parity_vps.sh comparing the Python app (via fastapi TestClient with mocks) and the Rust app on the same fixture requests where feasible.
Outputs: migration/phase3-blueprint.md, migration/phase3_infographic.html, migration/PHASE3-REPORT.md.
