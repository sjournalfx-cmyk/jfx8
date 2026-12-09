# Task: run the Rust jfx_api on Vercel (branch rust-migration only; preview deployments only)

Context: rust/crates/jfx_api is a finished Rust (Axum) port of the Vercel TypeScript API in api/ (auth, API keys, rate limit, economic calendar, Finnhub/FMP proxies, nvidia, transcribe, cTrader exchange/refresh/accounts/trade/candles, trading locks, candle harvest). It has 170+ tests and passes parity against the TS. Today it is a standalone server binary. Pushes to this branch create Vercel PREVIEW deployments only (production deploys only from main, which you must not touch).

Goal: the Vercel preview deployment of this branch serves the API from Rust, using Vercel's Rust runtime (community runtime "vercel-rust" / crate `vercel_runtime`; read its current README with webfetch for the right version, vercel.json "functions" runtime string and axum adapter).

Steps:
1. Add a thin Vercel entry point that wraps the existing jfx_api Axum router (one catch-all Rust function, e.g. api/rs/[...path].rs or the layout the runtime requires). Do NOT rewrite the business logic; reuse the jfx_api library. Remove anything a serverless function can't use: no listening on a port, no in-process background loops. The candle harvest must run per request so the existing Vercel cron (/api/candles/harvest, "0 3 * * *") still works.
2. In vercel.json on this branch, route the same public paths the app already calls (/api/ctrader/*, /api/candles*, /api/economic-calendar, /api/finnhub/*, /api/fmp/*, /api/nvidia, /api/transcribe, /api/keys or whatever exists) to the Rust function, so the frontend needs no change. Keep the TypeScript api/ files in the repo untouched as a fallback; keep the Vite frontend build, headers, CSP and other rewrites exactly as they are.
3. Config comes only from the same environment variable names the TS API uses (already set in the Vercel project). Never hardcode or commit secrets or .env files. Keep the rust/ workspace building: cargo test --workspace, cargo clippy -- -D warnings, cargo fmt --check must pass.
4. Make sure the Rust function builds within Vercel limits (Linux x86_64, release profile; trim features if the build is too slow or the bundle too big). Add a short rust/VERCEL.md: how it's wired, which routes go to Rust, and how to roll back (delete the rewrites to return to TS).
5. Add a GET /api/rs/health route returning {"engine":"rust","version":...} so the preview can be checked.
6. Do not touch main, production settings, the VPS, or .github/workflows/*.

At the end, print a short report: files changed, test/clippy results, routes moved to Rust, anything incomplete or risky.
