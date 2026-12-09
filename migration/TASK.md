Phase 2a of the JFX Rust migration. Use the `migrate-to-rust` skill (in ~/.config/opencode/skills/migrate-to-rust) and follow its stages, telemetry and 5-iteration self-heal cap. Phase 1 (rust/crates/ff_calendar, rust/crates/bar_replay) is done; do not modify those crates except to add them as workspace members if needed.

Source is TypeScript (Vercel serverless functions). The skill's methodology still applies: audit, blueprint, port, tests, parity, telemetry, report.

Scope (local codebase, this repo, already trusted, so Stage 0 confirmation is granted):
- api/_lib/auth.ts, api/_lib/rateLimit.ts, api/_lib/apiKeys.ts (+ apiKeys.test.ts), api/_lib/jfxApiKey.ts, api/_lib/candlesHandler.ts, api/_lib/harvestCore.js, api/_lib/zenHandler.ts, api/_lib/logoutHandler.ts
- api/candles/index.ts, api/candles/harvest.ts, api/economic-calendar.ts, api/finnhub/[[route]].ts, api/fmp/[[route]].ts, api/nvidia.ts, api/transcribe.ts

Out of scope, do NOT touch or port in this phase: everything under api/ctrader/, api/_lib/ctraderHarvester.ts, api/_lib/ctraderSession.ts, api/_lib/tradingLocks.ts (+ test) (those are Phase 2b). Also all React/TS outside api/, all Python, MT5 scripts, vps-manager-main.py, vercel.json, package.json, the .github folder. Do not edit or delete any TypeScript originals.

Output:
- New crate `rust/crates/jfx_api` added to the existing `rust/` Cargo workspace: an Axum (tokio) HTTP server binary `jfx-api` exposing the same routes, methods, query/body params, status codes, headers and JSON shapes as the Vercel functions above (same URL paths, e.g. /api/candles, /api/economic-calendar, /api/finnhub/*, /api/fmp/*).
- Configuration only from environment variables with the SAME names the TS code reads (process.env.X). Never hardcode or commit any secret, key, token or .env file. Provide `rust/crates/jfx_api/.env.example` with variable names only, no values.
- Supabase/upstream calls go through a trait so tests can use mocks. No real network calls in tests.
- `#![forbid(unsafe_code)]`, <=400 LOC per file, rustdoc, `cargo clippy --all-targets -- -D warnings` clean, `cargo fmt --check` clean, `cargo test --workspace` passing (including the Phase 1 crates).
- Port the logic of api/_lib/apiKeys.test.ts into Rust tests. Add route-level tests (tower::ServiceExt::oneshot) for each endpoint: auth required/denied, rate limit, bad input, happy path with mocked upstream.
- Parity: `rust/parity_api.sh` that, where feasible without network or secrets, compares the TS handlers (run with node/tsx against mocks) and the Rust handlers on the same fixture requests. If full parity is not feasible for an endpoint, say so per endpoint in the report.
- Write blueprint to `migration/phase2a-blueprint.md`, append telemetry to `migration/migration_telemetry.json` (keep Phase 1 entries), infographic `migration/phase2a_infographic.html`.
- Finish with `migration/PHASE2A-REPORT.md`: endpoint-by-endpoint status (ported / partial / not ported), test/clippy/parity results, env vars needed, how to run it on a Linux VPS behind a reverse proxy, and what is still incomplete. Be honest about failures.
- Budget: finish well within 100 minutes. If running short, stop porting new endpoints, make sure everything compiles and tests pass, and write the report.
