# Phase 3 Report — VPS Manager (`vps-manager-main.py` → Rust)

New crate `rust/crates/vps_manager`, Axum binary `vps-manager`. No original
TS/Python file, `vercel.json`, `package.json`, `.github/`, or MT5/bridge
script was touched (`git status` shows only `rust/**` and `migration/**`).
Earlier phases still pass: `cargo test --workspace` = **195 passed, 0 failed**
(170 pre-existing + 25 new). `cargo clippy --all-targets --workspace --
-D warnings` clean, `cargo fmt --check` clean, every file ≤400 LOC
(largest exactly 400), `#![forbid(unsafe_code)]` in lib/binary/example,
zero unsafe blocks (telemetry census: 20 files, 2,822 code LOC, 16.7%
docs/comments, 3 doc-tests, max nesting 6).

Outputs: `migration/phase3-blueprint.md`, `migration/phase3_infographic.html`,
this report, `rust/parity_vps.sh`, telemetry appended to
`migration/migration_telemetry.json` (opportunities 26→32, test iterations
+4, parity iterations +2, `story_phase3` added; the `log-benchmark` tool is
stage-keyed and replaces per-stage entries, so the four prior-phase
benchmark entries were restored by appending them back — 8 total).

## What was ported

All 15 routes from the 387-line FastAPI app, with probed-identical shapes:

- Public `GET /health` (200 `ok`/`degraded`, bare-except semantics kept).
- `X-API-Key` auth as middleware (constant-time compare, no early exit —
  the `hmac.compare_digest` equivalent; auth evaluates **before** body/query
  validation exactly like FastAPI's security dependency, probed).
- Starlette-faithful CORS: reflected `Origin` + credentials (because the
  Python config is `*` + credentials), `Vary: Origin` everywhere, preflight
  short-circuit with the expanded method list and `Max-Age: 600`, and
  plain-text 500s bypassing CORS like ServerErrorMiddleware-outside-CORS.
- Pydantic-v2-shaped validation implemented by hand: 422
  `{"detail":[{type,loc,msg,input}]}` with probed types (`missing`,
  `string_type`, `float_parsing/type`, `int_parsing`, `int_from_float`,
  `json_invalid`, `model_attributes_type`), lax coercions (numeric strings,
  `true`→1, integral floats→ints, extra fields ignored), error collection
  in field order, `sl`/`tp` tri-state (absent→`0`, null→`null`, value→float),
  arbitrary-precision `count`/`ticket` normalisation.
- Bridge proxy semantics: `>=400` → same status with raw text as `detail`;
  transport → `503 "MT5 bridge unreachable: .."`; non-JSON 200 → plain 500.
- Broker state machine identical, including Python's quirks (below).
- 404/405 `detail` JSON (+`Allow`), 307 trailing-slash redirect with
  absolute `Location` from the `Host` header.

External effects sit behind traits so **no test touches the network or a
process**: `BridgeClient` (`ReqwestBridge` in prod; recording `MockBridge`
in tests, incl. the edge-function POST) and `CommandRunner`
(`SystemCommandRunner`; `MockRunner` records every argv and validates it).

## Security hardening (the one intentional behaviour change)

Python interpolated `symbol`/`timeframe` raw into bridge URLs. Rust
whitelist-validates them (symbols: 1–32 chars matching
`^[A-Za-z0-9][A-Za-z0-9._+#-]*$`; timeframes: the 21 standard MT5 values)
and percent-encodes before building the bridge path; hostile values get
422 and are never proxied. Subprocess argv is an exact whitelist —
`pgrep -f terminal64.exe`, `pgrep -f wine.*terminal64`, `uptime -p`,
`free -m` — validated before spawn, no shell anywhere; unit tests feed
injection attempts (`;`, `$(...)`, absolute paths, extra args) and all are
rejected. Config comes only from env vars with the Python names
(`SUPABASE_URL`, `SUPABASE_ANON_KEY`, `VPS_API_KEY`, `MT5_BRIDGE_URL`,
plus additive `HOST`/`PORT`); `.env.example` contains names only.

## Preserved Python bugs (parity over "fixes", all documented/logged)

1. `get_system_info` reads `parts[3]` under a `>=3` guard → plain 500 on a
   3-column `free` line. Preserved; the fix (require ≥4) is one character.
2. Missing/null body on credentials/sync (Python `= None` defaults) →
   plain-text 500, no CORS headers. Preserved.
3. Non-dict `/positions` in sync → `auth_failed` + `500 "Sync failed:
   '<type>' object has no attribute 'get'"`; in legacy sync → plain 500.
4. Non-numeric pgrep output → plain 500 (`int()` in Python).
5. `VPS_API_KEY` default `change-me`. Preserved for parity; binary warns
   loudly at startup when the default is in effect.
6. Sync error asymmetry (`last_error` "Bridge unreachable:" vs detail
   "MT5 bridge unreachable:"), bridge-down-in-sync leaving state untouched
   (the unreachable Python `RequestError` handler), non-finite `volume`
   (`"inf"`) → plain 500.

Dropped as unobservable: the dead `terminal_ok` computation in
`broker_status`. One real bug of *mine* was caught by parity iteration 1
and fixed: `get_account` used "now" when a matched state existed but had
never synced (Python yields `null`); plus Starlette's absolute redirect
`Location`. Both now have unit-test asserts.

## Verification

- Verification crucible converged in **4 iterations** (cap 5), all logged:
  (1) compile — `Send` bound on a borrowed `Request` across await +
  borrow-then-move; (2) clippy `double_must_use`/`field_reassign`;
  (3) LOC census split (`validate_url.rs`, `tests/common|routes|broker.rs`);
  (4) clean: 195/195 workspace tests, clippy/fmt clean.
- Parity (`rust/parity_vps.sh`, 41 ordered fixtures, Python TestClient with
  mocks vs Rust mock-backed server over real HTTP): **39 exact-match**
  (status, parsed JSON with timestamps normalised, header subsets incl.
  CORS/preflight/`Allow`/`Location`-by-path), **2 expected security
  divergences** (hostile symbol: Python 404 vs Rust 422; invalid timeframe:
  Python 200-proxied vs Rust 422), **0 failures**. Iteration 1 was
  39/41 with the 2 real bugs above; iteration 2 clean. Max abs error 0
  (JSON-exact; `0 == 0.0` numeric equality only).
- Benchmarks are reported without embellishment: legacy probe (mocked,
  in-process TestClient, 400 reqs) 581 ms / 66.9 MB RSS; Rust release
  binary (4.3 MB, fat LTO) against loopback with a refused bridge and
  **real** `pgrep`/`uptime`/`free` subprocesses per diagnostics request:
  3,854 ms — not comparable wall-clock to the mocked probe; peak RSS
  **5.6 MB** VmHWM. `soa_simd` is documented N/A (IO-bound service, no
  numeric kernels). Real PGO was attempted (profile-generate build,
  full parity workload clean on the instrumented server) and **blocked**:
  rustc LLVM 23.1.5 writes profraw v11, available `llvm-profdata-20/21/22`
  expect v10 — the same blocker as Phase 2b. Fallback
  `-Ctarget-cpu=native` rebuild measured 3,737 ms / 5.6 MB.

## Known divergences / limits (honest list)

- Hostile `symbol`/`timeframe` (above) — deliberate.
- FastAPI's generated `/docs` Swagger UI is not replicated.
- `json_invalid` `ctx.error` text is serde_json's message, not Python's
  (`loc` line number and envelope match).
- Transport-error message wording differs (httpx vs reqwest strings);
  statuses, shapes, and state transitions match and are what parity asserts.
- Integers beyond u64 in `ticket` are approximated via f64 (serde_json
  already rounds at parse); `count` is exact at any precision.
- Broker login `str()` rendering is exact for scalars; exotic JSON values
  (objects/arrays as a login) render differently from Python `repr`.
- Coverage percentage was not instrumented (no tarpaulin in this
  environment); the census `branch_coverage_pct` records 0.0 rather than
  an invented estimate. Test count and the mutation-style branch cases in
  the sync/auth/validation tests are the coverage evidence available.
- Live-bridge and live-edge-function behaviour cannot be exercised
  offline/safely; everything external ran against recording mocks with
  identical scripts on both sides.
