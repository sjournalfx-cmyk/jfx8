# Phase 2b Blueprint — cTrader Trading API (Rust)

Local codebase, Stage 0 granted by instruction. Baseline: `cargo test --workspace`
green before changes (Phase 1 + 2a). No TS/Python, `vercel.json`, `package.json`,
`.github/` edits. No secrets; env names only.

## 1. Codebase audit, legacy census & latent bugs

Scope (3,401 LOC): `api/ctrader/trade.ts` (1556), `exchange.ts` (186),
`refresh.ts` (207), `accounts.ts` (226), `api/_lib/ctraderHarvester.ts` (187,
re-exports `harvestCore.js` 70), `ctraderSession.ts` (230), `tradingLocks.ts`
(621) + `tradingLocks.test.ts` (118).

Load-bearing invariants (AGENTS.md §3a, verified in files): refresh tokens are
single-use; mint only when cached access token expired (60s skew); every mint
takes the 30s DB lease (`try_acquire_ctrader_token_refresh_lock`) and releases
in `finally`; every token fetch `AbortSignal.timeout(25000)`; always persist
the rotated pair (upsert, never PATCH-only) and surface persist failures;
fail fast (503) before burning a single-use `code` when DB/creds missing;
native APK has no cookies — DB-stored grant fallback for verified users.

Latent bugs / quirks found (logged to telemetry):
- `trade.ts:1274` side: anything ≠ `sell` (incl. typos) becomes buy (`tradeSide=1`).
- `trade.ts:1282-83` invalid volume: `toVolumeCents` throws → outer catch → opaque 500.
- `trade.ts:158` WS `send()` has no per-request timeout (open has 25s).
- Token loader duplicated verbatim in `trade.ts` and `ctraderSession.ts`.
- `accounts.ts` never checks method — any method lists accounts.
- `stream_spots` cleanup depends on req/res `close` events only.
- Pending lock changes with future timestamps must NOT be clamped (would shorten 24h wait).

## 2. Target architecture & mapping

One existing crate `rust/crates/jfx_api` (Phase 2a) extended; `#![forbid(unsafe_code)]`,
each new file ≤400 LOC.

| Legacy | Rust target |
|---|---|
| `_lib/tradingLocks.ts` (pure rules) | `src/trading_locks.rs` (+ `trading_locks_tests.rs`) |
| `_lib/tradingLocks.ts` DB/portfolio helpers | `Upstream` default methods + `ReqwestUpstream` impls; pure `match_portfolios_for_account` in `trading_locks.rs` |
| `_lib/ctraderSession.ts` (session/mint/load) | `src/ctrader_broker.rs` (trait), `src/ctrader_ws.rs` (tokio-tungstenite session), `src/ctrader_token.rs` (cache/lease/mint/persist service), `src/ctrader.rs` (pure helpers: parse_is_demo, to_volume_cents, choose account) |
| `_lib/ctraderHarvester.ts` + `harvestCore.js` | `src/harvester.rs` (pure decode/merge/cap already in `harvest.rs`; service-session via broker trait) |
| `api/ctrader/exchange.ts` | `handlers/ctrader_exchange.rs` `GET /api/ctrader/exchange` |
| `api/ctrader/refresh.ts` | `handlers/ctrader_refresh.rs` `POST /api/ctrader/refresh` |
| `api/ctrader/accounts.ts` | `handlers/ctrader_accounts.rs` `/api/ctrader/accounts` |
| `api/ctrader/trade.ts` | `handlers/ctrader_trade.rs` (+ `ctrader_trade_helpers.rs`) `/api/ctrader/trade` any method |

Broker behind trait `CtraderBroker` (`open_session` → `BrokerSession::send`),
with `MockCtraderBroker` in tests: **no test ever touches cTrader or any broker**.

## 3. API ergonomics

Before: WS `send(payloadType, payload)` on an ad-hoc `WsSession`, global
`fetch` for token/DB, duplicated mint logic. After: typed
`BrokerSession::send(i64, Value) -> Result<Value,String>`, one
`load_user_ctrader_access_token(store, broker, …)` service, all DB via
`Upstream` trait (mocked in tests). Same URL paths/methods/params/status/JSON.

## 4. Test / parity strategy

Port `tradingLocks.test.ts` (118 LOC) case-for-case into Rust unit tests; add
duplicate-order prevention (idempotency replay → `deduplicated:true`, conflict
→ 409, API-key open without key → 400), volume/side validation (sell→2,
other→1 parity, volume ≤0/non-finite branch → 500 `Invalid volume`), and auth
tests (browser session, JFX PAT scopes/rate limit, raw token, missing → 401).
Route tests via `tower::oneshot` + mocks only. A/B parity: JSON-shape fixtures
derived from TS branches (no live broker calls — unsafe and impossible offline).

## 5. Benchmark / PGO plan

4-stage staircase attempted where meaningful: legacy baseline N/A (serverless
TS, no local binary); `safe_rust` = workspace release build timing;
`soa_simd` N/A for IO-bound handlers (documented); `pgo_lto` via
`-Cprofile-generate` → `llvm-profdata merge` → `-Cprofile-use` + fat LTO if
time permits, else documented fallback. IO-bound trading handlers: perf
headroom is not the risk — correctness of the single-use grant chain is.

## 6. Roadmap & open questions

1. `trading_locks.rs` + ported tests. 2. Broker trait + WS session + mock.
3. Token service + Upstream store extensions (mock + reqwest). 4. exchange /
refresh / accounts handlers. 5. trade handler incl. locks + idempotency.
6. Harvester service session. 7. Verify (test/clippy/fmt), telemetry, report.

Open: live-broker parity cannot be exercised in tests (safety); SSE spot
streaming is implemented as a real Axum SSE stream over the WS event channel
but only unit-tested against the mock (no events). Positions live-mid spot
snapshot (1.4s) ported via the same event channel.
