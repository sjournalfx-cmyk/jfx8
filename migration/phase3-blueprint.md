# Phase 3 Blueprint — VPS Manager (Rust)

Local codebase, Stage 0 confirmation granted by instruction. Baseline:
`cargo test --workspace` green before changes (Phases 1 + 2a/2b, ~169 tests).
No edits to original TS/Python, `vercel.json`, `package.json`, `.github/`, or any
MT5/bridge script. No secrets; config from env vars with the same names the
Python code reads. Earlier telemetry entries are preserved (append-only).

## 1. Codebase audit, legacy census & latent bugs

Scope: `vps-manager-main.py` (387 LOC, FastAPI + httpx + subprocess) — the
"JournalFX MT5 Bridge Manager". It sits in front of a local MT5 bridge
(default `http://127.0.0.1:8001`), holds per-user broker state in memory,
reports host diagnostics via subprocesses, and syncs account/positions/history
to a Supabase edge function (`{SUPABASE_URL}/functions/v1/sync-trades`).

Routes (probed live with FastAPI `TestClient` + mocks — shapes below are
measured, not guessed):

| Route | Auth | Behaviour |
|---|---|---|
| `GET /health` | public | `200 {"status":"ok","bridge":<bridge /health JSON>}`; any failure → `200 {"status":"degraded","bridge":"unreachable"}` (bare `except:`) |
| `GET /api/broker/diagnostics` | key | `{system:{uptime,memory}, services:{mt5_terminal:{running,pid}, mt5_bridge:{reachable,status_code\|error}}, users:{active,connected}}` |
| `GET /api/mt5/account` | key | proxied `/account` merged with `broker_login/server`, `account_name` (from `name`), `account_type` (from `company`), hardcoded `account_status:"Active"`, `broker_sync_enabled:true`, `mt_terminal_status:"connected"`, `last_sync_at` from matching in-memory state else now |
| `GET /api/mt5/positions` | key | verbatim proxy of bridge `/positions` |
| `GET /api/mt5/history/{symbol}` | key | proxy `/history/{symbol}` |
| `GET /api/mt5/rates/{symbol}?timeframe=M1&count=100` | key | proxy `/rates/{symbol}?timeframe=..&count=..` |
| `GET /api/mt5/tick/{symbol}` | key | proxy `/tick/{symbol}` |
| `POST /api/mt5/order` | key | `TradeRequest{symbol, volume=0.01, direction="BUY", sl=0, tp=0}` → POST bridge `/order` |
| `POST /api/mt5/close` | key | `CloseRequest{ticket:int}` → POST bridge `/close` |
| `POST /api/broker/credentials?user_id=` | key | `CredentialsBody{server,login,password,id_token?}` → stores state `credentials_stored`, returns `{"status":"ok","message":"Credentials stored"}` |
| `POST /api/broker/sync` | key | `SyncBody{user_id,sync_key}` → bridge account/positions/history → edge function; 200 → `connected`, returns `{"synced":true,"status":200,"last_sync_at":now}` |
| `GET /api/broker/status/{user_id}` | key | unknown user: 3-key shape `{connected:false, mt_terminal_status:"disconnected", broker_sync_enabled:false}`; known: 10 keys incl. `broker_server/login`, `last_sync_at`, `last_error`, `bridge_reachable`, `mt5_running`, `account:null` |
| `POST /api/broker/disconnect/{user_id}` | key | always `{"status":"ok","message":"Disconnected"}` (even unknown user) |
| `POST /api/mt5/sync` | key | legacy: still proxies account+positions, then returns `{"synced":false,"status":401,"error":"Unauthenticated legacy sync is disabled"}` |

Measured FastAPI/pydantic edge shapes (parity targets):

- Auth: `X-API-Key` header, `auto_error=False`; missing/empty/wrong →
  `401 {"detail":"Invalid API key"}`. Auth runs **before** body/query
  validation (bad key + bad body → 401, probed).
- Validation: `422 {"detail":[{"type","loc","msg","input"}, ...]}` collecting
  errors in field-declaration order. Types probed: `missing`
  (`loc ["body",field]`, `input` = whole body; whole-body missing →
  `loc ["body"]`, `input: null`), `string_type`, `float_parsing`,
  `float_type` (null), `int_parsing`, `int_from_float`, `json_invalid`
  (`loc ["body",line]`, `ctx.error` = Python json message),
  `model_attributes_type` (non-object body). Pydantic lax coercions:
  numeric strings → numbers, `true` → `1.0`/`1`, extra fields ignored,
  `42.0` → ticket `42`.
- Errors: unknown route `404 {"detail":"Not Found"}`; wrong method
  `405 {"detail":"Method Not Allowed"}` + `Allow` header; trailing slash →
  `307` redirect (Starlette `redirect_slashes`).
- Unhandled exceptions (e.g. missing body on the two `= None` body endpoints,
  non-finite `volume`, bug paths below) → plain-text
  `500 Internal Server Error` with **no** CORS headers
  (ServerErrorMiddleware sits outside CORSMiddleware).
- CORS: `allow_origins=["*"]` + `allow_credentials=True` → Reflect the request
  `Origin`, `Access-Control-Allow-Credentials: true`, `Vary: Origin` on every
  response. Preflight (`OPTIONS` + `Origin` + `Access-Control-Request-Method`)
  → `200 OK` text, `Allow-Methods: DELETE, GET, HEAD, OPTIONS, PATCH, POST,
  PUT, QUERY`, `Max-Age: 600`, reflected `Allow-Headers` only when requested.

Latent bugs / quirks found (logged to telemetry; Rust decision noted):

1. `symbol`/`timeframe` interpolated into bridge URL unvalidated
   (`vps-manager-main.py:214,218,222`) — path/query injection into the bridge
   (e.g. `../` segments, `&` smuggling) reaches a trading bridge.
   **Rust: whitelist-validate + percent-encode (intentional divergence on
   hostile values only; legitimate symbols/timeframes unchanged).**
2. `get_system_info` memory parse guards `len(parts) >= 3` but reads
   `parts[3]` (`:144-145`) → `IndexError` → plain 500 on a 3-column `free`
   line. Rust preserves this for parity (documented, trivial fix flagged).
3. `credentials`/`sync` bodies default `= None` (`:238,:255`); absent/null
   body → `AttributeError` → plain 500 (probed). Rust preserves plain 500.
4. `positions.get(...)` (`:277,:371`) raises on non-dict `/positions`;
   in broker sync → `500 {"detail":"Sync failed: '<type>' object has no
   attribute 'get'"}` + `auth_failed` state; in legacy sync → plain 500.
   Rust preserves both.
5. `check_mt5_process` `int(pid.split(...)[0])` (`:124`) raises on
   non-numeric pgrep output → plain 500 from diagnostics/status. Preserved.
6. `VPS_API_KEY` defaults to `"change-me"` (`:27`) — insecure shipped default.
   Preserved for parity (env set in any real deployment); flagged loudly.
7. `broker_sync` catches `httpx.RequestError` from the edge POST but
   `proxy_to_bridge` already converts bridge transport errors to
   `HTTPException(503)` — so bridge-down in sync leaves state untouched,
   while edge-down sets `auth_failed`. Preserved exactly.
8. `broker_status` computes `terminal_ok` and never uses it (`:337`).
   Dropped (no observable effect).
9. Sync error string asymmetry: `last_error="Bridge unreachable: .."` vs
   detail `"MT5 bridge unreachable: .."` (`:316-317`). Preserved.
10. Proxy assumes JSON: bridge 200 with non-JSON body → unhandled plain 500.
    Rust preserves (InvalidJson → plain 500), except `/health` bare-except
    → `degraded`.
11. Blocking sync calls inside async handlers (`httpx.get` health,
    `subprocess.run` diagnostics) stall the event loop. Rust uses async
    reqwest + `tokio::process` with the same 5s/10s budgets — same shapes,
    no loop-blocking defect carried over.
12. `SUPABASE_ANON_KEY` is read but never used (`:25`, comment `:284-286`
    explains the anon key is never sent as a credential). Rust keeps the
    config field, still unused; the stored per-user Supabase JWT
    (`id_token`) is forwarded as `Authorization: Bearer` only when present.
13. Passwords/`id_token`/`sync_key` held in plaintext memory and never
    serialised back (`broker_status` returns `account: null` and no secret
    fields — probed). Rust keeps the same in-memory store and the same
    "never echo secrets" contract; persistence is out of scope (parity).

## 2. Target architecture & mapping

New crate `rust/crates/vps_manager` (workspace member added to
`rust/Cargo.toml` — the only workspace-file edit; no legacy file touched):
Axum binary `vps-manager`, `#![forbid(unsafe_code)]`, every file ≤400 LOC.

| Legacy | Rust target |
|---|---|
| config (`:24-28`) | `src/config.rs` — `SUPABASE_URL`, `SUPABASE_ANON_KEY`, `VPS_API_KEY` (default `change-me`), `MT5_BRIDGE_URL` (default `http://127.0.0.1:8001`), plus additive `HOST`/`PORT` (uvicorn CLI equivalents, default `127.0.0.1:8000`). Values trimmed; URL concat semantics preserved (`{base}{path}`, `{SUPABASE_URL}/functions/v1/sync-trades`) |
| `verify_key` + `hmac.compare_digest` (`:62-66`) | `src/auth.rs` — constant-time slice compare (length folded in, no early exit), `401 {"detail":"Invalid API key"}`, middleware so auth precedes all validation |
| CORSMiddleware (`:52-58`) | `src/cors.rs` — hand-rolled middleware replicating Starlette semantics measured above (reflect-origin + credentials, `Vary: Origin`, preflight short-circuit, plain-500 bypass) |
| pydantic models + 422 shapes | `src/validate.rs` — manual body parsing reproducing pydantic v2 error entries/types/coercions probed above |
| `proxy_to_bridge` (`:94-109`) | `BridgeClient` trait in `src/bridge.rs`; `ReqwestBridge` in prod (30s timeout, `>=400` → status + raw text detail, transport → `503 MT5 bridge unreachable: ..`), `MockBridge` in tests |
| `run_cmd`/checks (`:114-146`) | `CommandRunner` trait in `src/runner.rs` (async, 10s timeout, no shell); `validate_argv` whitelist: only `pgrep -f <"terminal64.exe"\|"wine.*terminal64">`, `uptime -p`, `free -m` — every other argv rejected before spawn. Parsing in `src/system.rs` |
| `BrokerState`/`user_states` (`:33-45`) | `src/state.rs` — insertion-ordered store, same fields, same transitions |
| handlers (`:151-379`) | `src/handlers_health.rs` (health, diagnostics), `src/handlers_mt5.rs` (account/positions + proxies + legacy sync), `src/handlers_broker.rs` (credentials/sync/status/disconnect) |
| app assembly (`:50`) | `src/lib.rs` `app()`; `src/main.rs` binary `vps-manager` |
| error shapes | `src/error.rs` — `Detail` (FastAPI `{"detail":..}`), `Validation` (422 list), plain-text 500 |

Tests never touch the network, a subprocess, or the bridge: both external
effects sit behind traits (`BridgeClient`, `CommandRunner`) with recording
mocks. The mock server example (`examples/mock_server.rs`) reuses the same
mocks so the parity harness can drive the real HTTP surface.

## 3. API ergonomics

Before: module-level globals, blocking sync subprocess/HTTP inside async
handlers, unvalidated interpolation into URLs, error behaviour scattered
across bare `except:` blocks. After: typed traits with one production impl
each (`ReqwestBridge`, `SystemCommandRunner`), a single error enum that
renders all three FastAPI response styles (`detail` JSON, 422 list,
plain-text 500), and pure validation helpers. Same paths, methods, status
codes, header names, JSON keys/order, and state transitions.

## 4. Test / parity strategy

- Unit tests: constant-time compare, argv whitelist (injection attempts
  rejected), symbol/timeframe validation, percent-encoding, pydantic-style
  coercions + error entries, system parsing (incl. the preserved 3-column
  `free` bug and non-numeric pid), config defaults/trimming.
- Route tests via `tower::ServiceExt::oneshot` + `MockBridge`/`MockRunner`
  only: every route, auth-before-validation ordering, CORS simple +
  preflight, 404/405/307 edges, stateful credentials→sync→status→disconnect
  sequence, sync failure branches (edge 4xx, edge transport, non-dict
  positions) with state assertions, and proof that no test spawns a process
  (mock records every argv; whitelist rejects anything else).
- A/B parity (`rust/parity_vps.sh`): the identical fixture request list is
  run against (a) the Python app via FastAPI `TestClient` with mocks and
  (b) the Rust mock-backed server over real HTTP. Statuses, parsed JSON
  bodies (timestamps normalised, `0 == 0.0` numeric equality), and CORS
  header subsets must match. The two security-hardening cases (hostile
  `symbol`, invalid `timeframe`) are labelled EXPECTED-DIVERGENCE: Python
  proxies them, Rust returns 422 — asserted as such, never hidden.
- `cargo test --workspace` (all phases), `cargo clippy --all-targets --
  -D warnings`, `cargo fmt --check` must stay green.

## 5. Benchmark / PGO plan

IO-bound proxy/diagnostics service: the honest metrics are startup RSS and
request latency class, not kernels. `legacy_baseline`: wall/RSS of the
Python TestClient harness run. `safe_rust`: release build/startup probe of
`vps-manager`. `soa_simd`: documented N/A (no numeric kernels; string/JSON
work only). `pgo_lto`: attempted with `-Cprofile-generate` →
`llvm-profdata` merge → `-Cprofile-use` + existing fat LTO; if the profraw
format mismatches the available `llvm-profdata` (as in Phase 2b), record the
blocker honestly with the `-Ctarget-cpu=native` fallback measured instead.

## 6. Roadmap & open questions

1. Crate scaffold: config/auth/cors/error/validate. 2. Traits + prod/mocks:
bridge, runner, state, system. 3. Handlers + router + binary. 4. Unit/route
tests; verification crucible (≤5 heal iterations, telemetry-logged).
5. `rust/parity_vps.sh` + Python fixture driver. 6. Benchmarks/PGO attempt,
telemetry story, infographic, `migration/PHASE3-REPORT.md`.

Open: FastAPI's generated `/docs` (Swagger UI) is not replicated (not part of
the manager's contract; documented divergence). Python `str()` rendering of
arbitrary JSON values in the login-match path is approximated for
scalars (the only realistic login shapes). Network-error message strings
(httpx vs reqwest wording) differ by construction; statuses, shapes, and
state transitions match and are what parity asserts.
