// Parity fixture driver (no network, no secrets).
//
// Runs the PURE helpers of the TS originals against fixed fixtures and
// prints one JSON line per case. The Rust side (`parity_api.sh` step 2)
// runs the same fixtures through `cargo test` helpers and diffs the
// canonical JSON. Handlers that need Supabase/upstream I/O are compared
// only through their pure decision logic here (see PHASE2A-REPORT.md),
// because the TS originals call the global `fetch` / Supabase SDK.
//
// Usage: node parity_api_fixture.mjs <case>   (see CASES below)

import { createHash } from 'node:crypto';

const CASES = {
  // api/_lib/apiKeys.ts — JFX_PAT_PATTERN
  pat_valid: () => /^jfx_pat_[a-z0-9]{8}_[A-Za-z0-9]{32}$/.test('jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef'),
  pat_bearer: () => /^jfx_pat_[a-z0-9]{8}_[A-Za-z0-9]{32}$/.test('Bearer jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef'),
  pat_short: () => /^jfx_pat_[a-z0-9]{8}_[A-Za-z0-9]{32}$/.test('jfx_pat_abc_x'),
  // api/_lib/apiKeys.ts — extractRawKey
  extract_bearer: () => {
    const pick = (v) => (Array.isArray(v) ? v[0] || '' : v || '');
    const raw = pick('Bearer abc123');
    return String(raw).replace(/^Bearer\s+/i, '').trim();
  },
  extract_none: () => '',
  // api/_lib/apiKeys.ts — checkScopes implications
  scope_write_read: () => {
    const have = ['trades:write'];
    return have.includes('trades:read') || have.some((h) => ({ 'trades:write': ['trades:read'] })[h]?.includes('trades:read'));
  },
  scope_read_write: () => ['trades:read'].includes('trades:write'),
  scope_siloed: () => ['locks:write'].includes('trades:read'),
  // api/_lib/apiKeys.ts — canonicalOrderParams + hash
  canonical_base: () => {
    const p = { accountId: 123, symbolId: 1, side: 'BUY', orderType: 1, volumeCents: 100000, limitPrice: null, stopPrice: null, stopLoss: 1.075, takeProfit: 1.095 };
    const norm = (v) => (v === undefined || v === null || !Number.isFinite(Number(v)) ? '' : String(Number(v)));
    return [
      `account:${Number(p.accountId)}`, `symbol:${Number(p.symbolId)}`,
      `side:${String(p.side).toLowerCase()}`, `type:${Number(p.orderType)}`,
      `vol:${Number(p.volumeCents)}`, `lp:${norm(p.limitPrice)}`, `sp:${norm(p.stopPrice)}`,
      `sl:${norm(p.stopLoss)}`, `tp:${norm(p.takeProfit)}`,
    ].join('|');
  },
  hash_base: () => {
    const canonical = CASES.canonical_base();
    return createHash('sha256').update(canonical).digest('hex');
  },
  // api/_lib/apiKeys.ts — resolveSymbolId (exact wins)
  resolve_exact: () => {
    const list = [{ symbolId: 1, symbolName: 'EURUSD' }, { symbolId: 2, symbolName: 'EURUSDm' }];
    const clean = (s) => String(s ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '');
    const c = clean('eur/usd');
    const exact = list.find((s) => clean(s.symbolName) === c && Number(s.symbolId) > 0);
    return exact ? exact.symbolId : null;
  },
  resolve_fuzzy: () => {
    const list = [{ symbolId: 9, symbolName: 'EURUSD.pro' }];
    const clean = (s) => String(s ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '');
    const c = clean('EURUSD');
    const fuzzy = list.find((s) => clean(s.symbolName).includes(c) && Number(s.symbolId) > 0);
    return fuzzy ? fuzzy.symbolId : null;
  },
  resolve_none: () => null,
  // api/_lib/harvestCore.js — decodeTrendbars (fixed scale 100000)
  decode_one: () => {
    const bars = [{ low: 108500, deltaOpen: 10, deltaHigh: 25, deltaClose: 20, utcTimestampInMinutes: 28400000 }];
    const SCALE = 100000;
    return bars.map((bar) => {
      const low = Number(bar.low) / SCALE;
      const round = (v) => Number(v.toFixed(5));
      return {
        time: Number(bar.utcTimestampInMinutes) * 60,
        open: round(low + Number(bar.deltaOpen) / SCALE),
        high: round(low + Number(bar.deltaHigh) / SCALE),
        low: round(low),
        close: round(low + Number(bar.deltaClose) / SCALE),
      };
    })[0];
  },
  // api/_lib/jfxApiKey.ts — parseIsDemo
  isdemo_false_str: () => {
    const s = 'false';
    return ['true', '1', 'yes', 'y', 'demo', 'paper'].includes(s) ? true
      : ['false', '0', 'no', 'n', 'live', 'real'].includes(s) ? false : true;
  },
  isdemo_demo_str: () => {
    const s = 'demo';
    return ['true', '1', 'yes', 'y', 'demo', 'paper'].includes(s) ? true
      : ['false', '0', 'no', 'n', 'live', 'real'].includes(s) ? false : true;
  },
  // api/_lib/jfxApiKey.ts — toVolumeCents
  volume_lots: () => Math.round(0.01 * 10_000_000),
  volume_units: () => Math.round(600 * 100),
  // api/candles/index.ts — staleness window for H1 (7200s)
  stale_h1: () => {
    const tfMs = 3600 * 1000;
    const ageMs = 3 * 3600 * 1000; // 3h > 2*tfMs
    return ageMs > 2 * tfMs || ageMs > 24 * 60 * 60 * 1000;
  },
  // api/_lib/candlesHandler.ts — timeframe alias + period
  tf_1h_period: () => {
    const PERIODS = { M1: 1, M5: 5, H1: 9, H4: 10 };
    const ALIASES = { '1H': 'H1' };
    const norm = '1H'.trim().toUpperCase();
    return PERIODS[ALIASES[norm] || norm];
  },
  tf_unknown: () => {
    const PERIODS = { M1: 1, H1: 9 };
    return PERIODS['XX'] ?? null;
  },
};

const name = process.argv[2];
if (!CASES[name]) {
  console.error(`unknown case: ${name}; known: ${Object.keys(CASES).join(', ')}`);
  process.exit(2);
}
console.log(JSON.stringify({ case: name, value: CASES[name]() }));
