# Task: fix nested API routes on Vercel (production 404s)

Branch: `rust-migration` only. Do NOT touch `main`, `.github/workflows/*`, production settings, or secrets.

## Problem (seen live on production, 2026-12-10 01:43 SAST, then rolled back)
The single Rust function `api/rs/[...path].rs` only serves ONE path segment after `/api/rs/`:
- 200 OK: `/api/rs/health`, `/api/economic-calendar` → `/api/rs/economic-calendar`, `/api/candles?symbol=EURUSD&timeframe=H1` → `/api/rs/candles`
- Vercel NOT_FOUND (404 from the platform, the function is never invoked):
  `/api/ctrader/accounts`, `/api/finnhub/market-news`, `/api/fmp/quote`, and even `/api/rs/finnhub/market-news` directly.
So `[...path]` in the filename is not acting as a multi-segment catch-all for the Rust runtime (vercel_runtime 2.4).

## Fix
Make every multi-segment route reach the Rust function, e.g.:
- rewrite all public `/api/...` paths (vercel.json `rewrites`) to ONE single-segment destination such as `/api/rs` (file `api/rs.rs` or `api/rs/index.rs`), passing the original path in a query param (e.g. `?__p=/api/ctrader/accounts`) or by reading the original request path the runtime gives, and
- in the Rust entry, rebuild the request URI from that original path (keep the original query string, drop the helper param) before handing it to the `jfx_api::app` router.
Pick whatever is the documented/working approach for `vercel_runtime` 2.4 and Vercel rewrites. Keep the function count at 1 (Hobby limit 12). Keep the cron `/api/candles/harvest` working.

## Must cover (every route the TS API had)
`/api/candles`, `/api/candles/harvest`, `/api/ctrader/accounts`, `/api/ctrader/callback`, `/api/ctrader/exchange`, `/api/ctrader/refresh`, `/api/ctrader/trade`, `/api/economic-calendar`, `/api/finnhub`, `/api/finnhub/<any>/<depth>`, `/api/fmp`, `/api/fmp/<any>/<depth>`, `/api/health`, plus `nvidia.ts` / `transcribe.ts` if they still exist as TS (leave them TS if so).

## Verify
- Add a Rust test for the entry-point path rewriting (single, nested, with query string, bare `/api/finnhub`).
- `cargo test --workspace`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` (both `rust/` and root bridge), `npx vitest run`, `npx tsc --noEmit` (no new errors).
- Update `rust/VERCEL.md` with the routing approach.
- End with a short report: files changed, test counts, the exact public→function routing.
