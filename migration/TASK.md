# Task: fix the Vercel preview build (Hobby plan: max 12 serverless functions). Branch rust-migration only.

Problem: both Vercel preview deployments of commit 64d348e failed with: "No more than 12 Serverless Functions can be added to a Deployment on the Hobby plan." The Rust function itself is fine (no cargo errors; Vite build OK). The branch now has 13 functions: 12 TypeScript files under api/ (candles/harvest, candles/index, ctrader/accounts, ctrader/callback, ctrader/exchange, ctrader/refresh, ctrader/trade, economic-calendar, finnhub/[[route]], fmp/[[route]], nvidia, transcribe) + api/rs/[...path].rs.

Fix (this branch only):
1. For every TS function whose public route vercel.json now rewrites to the Rust function (see rust/VERCEL.md), stop Vercel from deploying the TS copy. Preferred: delete those TS entry files on this branch (git history and main keep them as rollback). Keep api/_lib/* if anything that remains still imports it, plus its tests.
2. Keep as TypeScript only the functions Rust does not serve yet (ctrader/callback, and finnhub/fmp if their bare/multi-segment paths still need TS). Ideally also port those small remaining routes into the Rust router (reusing jfx_api code) and remove their TS files, but only if it is quick and fully tested; otherwise leave them in TS.
3. End state: total serverless functions well under 12 (count .ts/.js/.mjs/.rs entry files under api/ excluding api/_lib and *.test.*). The Vercel cron /api/candles/harvest ("0 3 * * *") must still resolve to a function (the Rust one via the rewrite).
4. Make sure nothing else imports the deleted files (frontend code, tests, scripts). Update vitest/tsc so they still pass: `npx tsc --noEmit` no new errors, `npx vitest run` passes (tests of deleted TS handlers may be removed; keep tests for anything remaining). Rust: cargo test --workspace, clippy -D warnings, fmt --check must pass (in rust/ and at the repo root).
5. Update rust/VERCEL.md: function count, which routes are Rust vs TS, and rollback (restore the TS files from main + remove the rewrites).
6. Do not touch main, production settings, the VPS, or .github/workflows/*. No secrets or .env.

At the end, print a short report: files removed/changed, final function count, tests, routes still on TS.
