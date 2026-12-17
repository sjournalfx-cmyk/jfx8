# Task: wire Rust live candles (PR #4 blocker)

Branch `rust-migration`. Scope: `rust/` crates, `docs/`, `migration/`. Do NOT touch workflows, secrets, vercel.json, Supabase schema, or the TS backend under `api/` (production). Never place, modify or cancel orders; no live trading calls in tests (use mocks / `mock_broker.rs`).

## Problem
Live test on 2026-12-16: the Rust `ReqwestUpstream` in `rust/crates/jfx_api/src/reqwest_upstream.rs` still stubs `ctrader_candles` and `ctrader_symbols` ("ctrader broker session is Phase 2b (not wired in this build)"). So after merge, `GET /api/ctrader/candles` (`handlers/agent_candles.rs`) and `POST /api/charts/render` without `bars` would fail. Meanwhile the harvest path already has a working broker session (`ctrader_harvester.rs`, `ctrader_broker.rs`, `ctrader_ws.rs`, `ctrader_pt.rs`, `fetch_trendbars`, `decode_trendbars` with fixed 1/100000 scale).

Production TS (`api/_lib/candlesHandler.ts`) returns USDJPY H1 close 16180.5 (×100, it divides by 10^digits). Rust must return ~161.805.

## Do
1. Implement `ctrader_candles` and `ctrader_symbols` on the real upstream by reusing the existing broker/WS session code (same as harvest uses): resolve the user's connected cTrader account + access token (as `agent_candles.rs` already expects), open the session, symbols list (id, name, digits), get trendbars for the window, decode with `decode_trendbars` (1/100000, round to digits). Bounded timeouts; clear errors (no panics). Keep the response shape of `/api/ctrader/candles` identical to the TS one (`ok, symbol, symbolId, timeframe, digits, unit, accountId, isDemo, warnings, count, bars`).
2. Make the chart render endpoint's live-load use the same path.
3. Mock tests via `mock_broker.rs`: USDJPY digits 3 → ~161.805 (raw 16180500), EURUSD digits 5 → 1.07616 (raw 107616), XAUUSD digits 2 → ~3720.05; symbol resolution; empty-bars retry; broker error → JSON error, not 500 panic.
4. Add `rust/LIVE-TEST.md`: exact curl commands to verify on the Vercel preview with an `X-API-Key` (no key values).

## Done when
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` pass in `rust/`.
- Append "Live candles wired" to `migration/CHARTS-REPORT.md` with what changed and test counts.
