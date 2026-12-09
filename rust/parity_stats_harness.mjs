// Phase 4 parity harness: original TS (esbuild bundle) vs jfx_stats WASM.
// Usage: node parity_stats_harness.mjs <ts-bundle.mjs> <pkg-dir>
// Float tolerance: |a-b| <= 1e-9 + 1e-9*max(|a|,|b|) (abs 1e-9 with a
// relative guard for large money sums); non-finite values must match
// exactly. Component-inline maths (Dashboard / MomentumStreak /
// DrawdownOverTime / SessionWidgets) is compared against EXTRACTED
// verbatim reference snippets below, labelled as such — the .tsx
// components themselves are not imported.
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const [bundlePath, pkgDir] = process.argv.slice(2);
if (!bundlePath || !pkgDir) {
  console.error('usage: node parity_stats_harness.mjs <ts-bundle.mjs> <pkg-dir>');
  process.exit(2);
}
const ts = await import(pathToFileURL(bundlePath).href);
const wasmPkg = await import(pathToFileURL(`${pkgDir}/jfx_stats.js`).href);
await wasmPkg.default(readFileSync(`${pkgDir}/jfx_stats_bg.wasm`));

// ---------- WASM wrapper (mirrors rust/wasm/jfxStats.ts revive logic) ---
function revive(v) {
  if (v === '__INF__') return Infinity;
  if (v === '__NEG_INF__') return -Infinity;
  if (v === '__NAN__') return NaN;
  if (Array.isArray(v)) return v.map(revive);
  if (v && typeof v === 'object') {
    const o = {};
    for (const [k, x] of Object.entries(v)) o[k] = revive(x);
    return o;
  }
  return v;
}
const parse = (s) => revive(JSON.parse(s));
const W = {
  calculateStats: (trades) => parse(wasmPkg.calculate_stats_json(JSON.stringify(trades))),
  dashboardSummary: (trades) => parse(wasmPkg.dashboard_summary_json(JSON.stringify(trades))),
  currentStreak: (trades) => parse(wasmPkg.current_streak_json(JSON.stringify(trades))),
  equityCurve: (trades) => parse(wasmPkg.equity_curve_json(JSON.stringify(trades))),
  drawdownSeriesPct: (trades, bal) =>
    parse(wasmPkg.drawdown_series_pct_json(JSON.stringify(trades), bal)),
  momentumStreaks: (trades) => parse(wasmPkg.momentum_streaks_json(JSON.stringify(trades))),
  sessionBreakdown: (trades) => parse(wasmPkg.session_breakdown_json(JSON.stringify(trades))),
  hourlyBreakdown: (trades) => parse(wasmPkg.hourly_breakdown_json(JSON.stringify(trades))),
  hourlyRanking: (trades) => parse(wasmPkg.hourly_ranking_json(JSON.stringify(trades))),
  calculatePnL: (t) => wasmPkg.calculate_pnl_json(JSON.stringify(t)),
  calculatePnLAtPrice: (t, x) => wasmPkg.calculate_pnl_at_price_json(JSON.stringify(t), x),
  calculateRiskReward: (f) => parse(wasmPkg.calculate_risk_reward_json(JSON.stringify(f))),
  getPipSize: (a, p) => wasmPkg.get_pip_size(a, p),
  getSessionFromTime: (t) => wasmPkg.get_session_from_time(t),
  getSastHourFromTrade: (t) => parse(wasmPkg.sast_hour_from_trade_json(JSON.stringify(t))),
};

// ---------- EXTRACTED verbatim inline references ---------------------------
// Dashboard.tsx:43 safePnL
const safePnL = (value) => {
  const n = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(n) ? n : 0;
};
// Dashboard.tsx:646 equityCurve
function refEquityCurve(trades) {
  let cumulative = 0;
  const data = [0];
  ts.sortTradesChronologically(trades).forEach((t) => {
    cumulative += Number.isFinite(Number(t.pnl)) ? Number(t.pnl) : 0;
    data.push(cumulative);
  });
  return data;
}
// Dashboard.tsx:662 streakInfo
function refCurrentStreak(trades) {
  if (trades.length === 0) return null;
  const sorted = ts.sortTradesChronologically([...trades]);
  let currentStreak = 0;
  let currentType = null;
  for (let i = sorted.length - 1; i >= 0; i--) {
    const r = sorted[i].result;
    if (r !== 'Win' && r !== 'Loss') break;
    if (currentType === null) {
      currentType = r;
      currentStreak = 1;
    } else if (r === currentType) {
      currentStreak++;
    } else break;
  }
  if (!currentType) return null;
  return { count: currentStreak, type: currentType };
}
// Dashboard.tsx:683 quick summary
function refDashboardSummary(trades) {
  const pnl = trades.reduce((acc, t) => acc + (Number.isFinite(Number(t.pnl)) ? Number(t.pnl) : 0), 0);
  const w = trades.filter((t) => t.result === 'Win');
  const l = trades.filter((t) => t.result === 'Loss');
  const wr = trades.length > 0 ? ((w.length / trades.length) * 100).toFixed(1) : 0;
  const grossProfit = w.reduce((acc, t) => acc + safePnL(t.pnl), 0);
  const grossLoss = Math.abs(l.reduce((acc, t) => acc + safePnL(t.pnl), 0));
  const pf = grossLoss > 0 ? (grossProfit / grossLoss).toFixed(2) : grossProfit > 0 ? '9.9' : '0.00';
  return {
    totalPnL: pnl,
    numWins: w.length,
    numLosses: l.length,
    winRate: typeof wr === 'string' ? Number(wr) : wr,
    profitFactor: pf,
  };
}
// DrawdownOverTimeWidget.tsx:21
function refDrawdownSeriesPct(trades, startingBalance) {
  if (!trades.length) return [];
  const sortedTrades = ts.sortTradesChronologically(trades);
  let currentBalance = startingBalance || 0;
  let peak = currentBalance;
  return sortedTrades.map((t) => {
    currentBalance += Number.isFinite(Number(t.pnl)) ? Number(t.pnl) : 0;
    if (currentBalance > peak) peak = currentBalance;
    const drawdown = peak > 0 ? ((peak - currentBalance) / peak) * 100 : 0;
    return { balance: currentBalance, drawdown };
  });
}
// MomentumStreakWidget.tsx:13
function refMomentumStreaks(trades) {
  const sortedTrades = [...trades].sort(
    (a, b) => new Date(`${a.date}T${a.time || '00:00'}`).getTime() - new Date(`${b.date}T${b.time || '00:00'}`).getTime(),
  );
  const groupedRecent = [];
  let j = 0;
  while (j < sortedTrades.length) {
    const current = sortedTrades[j];
    const setupId = current.setupId;
    const result = current.result;
    if (setupId) {
      let count = 1;
      while (j + count < sortedTrades.length && sortedTrades[j + count].setupId === setupId && sortedTrades[j + count].result === result) count++;
      groupedRecent.push({ result });
      j += count;
    } else {
      groupedRecent.push({ result });
      j++;
    }
  }
  let longestWin = 0, longestLoss = 0, tempWin = 0, tempLoss = 0;
  groupedRecent.forEach((item) => {
    if (item.result === 'Win') {
      tempWin++; tempLoss = 0;
      if (tempWin > longestWin) longestWin = tempWin;
    } else if (item.result === 'Loss') {
      tempLoss++; tempWin = 0;
      if (tempLoss > longestLoss) longestLoss = tempLoss;
    } else { tempWin = 0; tempLoss = 0; }
  });
  let currentStreakValue = 0;
  let currentStreakType = null;
  const lastGroups = [...groupedRecent].reverse();
  if (lastGroups.length > 0) {
    currentStreakType = lastGroups[0].result;
    for (const item of lastGroups) {
      if (item.result === currentStreakType) currentStreakValue++;
      else break;
    }
  }
  return { longestWin, longestLoss, currentStreakType, currentStreakValue, recent: groupedRecent.slice(-12).map((g) => g.result) };
}
// SessionWidgets.tsx:47 getTradeSession + :25 safePnL(=same) + :99/:198 memos
function refGetTradeSession(trade) {
  const session = (trade.session && trade.session !== 'Session' ? trade.session : '') || '';
  if (session) return session;
  const hour = ts.getSastHourFromTrade(trade);
  if (hour === null) return 'Unknown';
  if (hour >= 0 && hour < 9) return 'Asian';
  if (hour >= 9 && hour < 15) return 'London';
  if (hour >= 15 && hour < 18) return 'Overlap';
  if (hour >= 18) return 'New York';
  return 'Unknown';
}
function refSessionBreakdown(trades) {
  const stats = {
    Asian: { pnl: 0, wins: 0, count: 0 },
    London: { pnl: 0, wins: 0, count: 0 },
    Overlap: { pnl: 0, wins: 0, count: 0 },
    'New York': { pnl: 0, wins: 0, count: 0 },
  };
  trades.forEach((trade) => {
    const session = refGetTradeSession(trade);
    let key = 'New York';
    if (/Asia|Tokyo|Sydney/i.test(session)) key = 'Asian';
    else if (/London/i.test(session)) key = 'London';
    else if (/Overlap/i.test(session)) key = 'Overlap';
    else if (/York/i.test(session)) key = 'New York';
    stats[key].pnl += safePnL(trade.pnl);
    stats[key].count += 1;
    if (trade.result === 'Win') stats[key].wins += 1;
  });
  return Object.entries(stats).map(([name, d]) => ({
    name, pnl: d.pnl, winRate: d.count > 0 ? (d.wins / d.count) * 100 : 0, count: d.count,
  }));
}
function refCalculateHoldMinutes(trade) {
  if (!trade.openTime || !trade.closeTime) return null;
  const start = new Date(trade.openTime).getTime();
  const end = new Date(trade.closeTime).getTime();
  if (!Number.isFinite(start) || !Number.isFinite(end) || end <= start) return null;
  return (end - start) / (1000 * 60);
}
function refHourly(trades) {
  const stats = {};
  Array.from({ length: 24 }).forEach((_, i) => { stats[i] = { pnl: 0, count: 0, wins: 0, holdMinutes: 0, holdCount: 0 }; });
  trades.forEach((t) => {
    const hour = ts.getSastHourFromTrade(t);
    if (hour !== null) {
      const holdMinutes = refCalculateHoldMinutes(t);
      stats[hour].pnl += safePnL(t.pnl);
      stats[hour].count += 1;
      if (t.result === 'Win') stats[hour].wins += 1;
      if (holdMinutes !== null) { stats[hour].holdMinutes += holdMinutes; stats[hour].holdCount += 1; }
    }
  });
  const hourly = Object.entries(stats).map(([hour, d]) => ({
    hour: parseInt(hour), label: `${hour}:00`, pnl: d.pnl, count: d.count,
    avgHoldMinutes: d.holdCount > 0 ? d.holdMinutes / d.holdCount : 0,
  })).filter((d) => d.count > 0);
  const ranking = Object.entries(stats).map(([hour, d]) => ({
    hour: parseInt(hour), label: `${hour}:00`, count: d.count, wins: d.wins,
    winRate: d.count > 0 ? (d.wins / d.count) * 100 : 0,
    avgHoldMinutes: d.holdCount > 0 ? d.holdMinutes / d.holdCount : 0,
    avgPnL: d.count > 0 ? d.pnl / d.count : 0,
  })).filter((d) => d.count >= 3)
    .sort((a, b) => b.winRate - a.winRate || b.avgPnL - a.avgPnL || b.count - a.count);
  return { hourly, ranking };
}

// ---------- comparison -----------------------------------------------------
let checks = 0;
let failures = 0;
let maxAbsErr = 0;
const TOL = 1e-9;
function numEq(a, b, path) {
  if (Object.is(a, b)) return true;
  if (typeof a === 'number' && typeof b === 'number') {
    if (!Number.isFinite(a) || !Number.isFinite(b)) return false;
    const err = Math.abs(a - b);
    if (err > maxAbsErr) maxAbsErr = err;
    return err <= TOL + TOL * Math.max(Math.abs(a), Math.abs(b));
  }
  return false;
}
function deepEq(a, b, path, errs) {
  if (typeof a === 'number' || typeof b === 'number') {
    if (!numEq(a, b, path)) errs.push(`${path}: TS=${a} WASM=${b}`);
    return;
  }
  if (a === null || b === null || typeof a !== 'object' || typeof b !== 'object') {
    if (a !== b) errs.push(`${path}: TS=${JSON.stringify(a)} WASM=${JSON.stringify(b)}`);
    return;
  }
  if (Array.isArray(a) !== Array.isArray(b) || a.length !== undefined && Array.isArray(a) && a.length !== b.length) {
    errs.push(`${path}: length TS=${a?.length} WASM=${b?.length}`);
    return;
  }
  const ak = Object.keys(a);
  const bk = Object.keys(b);
  if (ak.length !== bk.length) errs.push(`${path}: keys TS=[${ak}] WASM=[${bk}]`);
  for (const k of ak) {
    if (!(k in b)) { errs.push(`${path}.${k}: missing in WASM`); continue; }
    deepEq(a[k], b[k], `${path}.${k}`, errs);
  }
}
function check(label, tsVal, wasmVal) {
  checks++;
  const errs = [];
  deepEq(tsVal, wasmVal, label, errs);
  if (errs.length) {
    failures++;
    console.log(`FAIL ${label}`);
    for (const e of errs.slice(0, 8)) console.log(`  ${e}`);
    if (errs.length > 8) console.log(`  ... and ${errs.length - 8} more`);
  }
}

// ---------- fixtures -------------------------------------------------------
function mulberry32(seed) {
  return function () {
    seed |= 0; seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
let fid = 0;
function T(over = {}) {
  fid++;
  return {
    id: `f${fid}`, pair: 'EURUSD', assetType: 'Forex', date: '2026-04-01', time: '09:00',
    session: 'London', direction: 'Long', entryPrice: 1.1, stopLoss: 1.09, takeProfit: 1.12,
    lots: 1, result: 'Win', pnl: 100, rr: 2, rating: 3, tags: [], ...over,
  };
}
const fixtures = {
  empty: [],
  statsUtilsTest1: [T({ result: 'Win', pnl: 150 }), T({ result: 'Loss', pnl: -50 }), T({ result: 'Pending', pnl: 999 })],
  statsUtilsTest2: [T({ result: 'Win', pnl: 200 }), T({ result: 'BE', pnl: -10 }), T({ result: 'Loss', pnl: -40 })],
  statsUtilsTest3: [T({ result: 'Win', pnl: 100 }), T({ result: 'Win', pnl: 80 })],
  bePositiveInflatesAvgWin: [T({ result: 'Win', pnl: 100 }), T({ result: 'BE', pnl: 500 }), T({ result: 'Loss', pnl: -50 })],
  zeroPnlAndEmptyPair: [T({ result: 'BE', pnl: 0, pair: '' }), T({ result: 'Win', pnl: 0, pair: 'gbpusd' })],
  nonIsoAndInvalidDates: [
    T({ date: '01/04/2026', result: 'Win', pnl: 300 }),
    T({ date: '2026-13-01', result: 'Loss', pnl: -100 }),
    T({ date: '2026-04-02', result: 'Win', pnl: 50 }),
  ],
  stringAndNullPnl: [T({ result: 'Win', pnl: '150.5' }), T({ result: 'Loss', pnl: null }), T({ result: 'Win', pnl: 'abc' })],
  stopLossZero: [T({ result: 'Win', pnl: 100, stopLoss: 0 }), T({ result: 'Loss', pnl: -100, stopLoss: 0 })],
  holdTimes: [
    T({ result: 'Win', pnl: 10, openTime: '2026-04-01T09:00:00Z', closeTime: '2026-04-01T10:30:00Z' }),
    T({ result: 'Loss', pnl: -5, openTime: '2026-04-01T09:00:00Z', closeTime: '2026-04-01T08:00:00Z' }), // negative hold allowed in statsUtils
    T({ result: 'BE', pnl: 0, openTime: '2026-04-01', closeTime: '2026-04-02' }),
    T({ result: 'Win', pnl: 10, openTime: '2026-04-01T09:00:00Z' }),
  ],
  drawdownFirstLoss: [T({ date: '2026-04-01', result: 'Loss', pnl: -200 }), T({ date: '2026-04-02', result: 'Win', pnl: 50 })],
  commissions: [T({ pnl: 100, commissions: 2.5, fees: 1.25, swap: -0.5 }), T({ result: 'Loss', pnl: -50, commissions: 2.5 })],
  sessions: [
    T({ session: 'Tokyo Session', result: 'Win', pnl: 10 }),
    T({ session: 'London/NY Overlap', result: 'Loss', pnl: -5 }),
    T({ session: 'Session', time: '02:00', result: 'Win', pnl: 20 }),
    T({ session: '', time: '16:30', result: 'Win', pnl: 30 }),
    T({ session: 'New York Session', time: '21:00', result: 'Loss', pnl: -7 }),
    T({ session: 'UnknownThing', time: '12:00', result: 'Win', pnl: 3 }),
  ],
  hourlyZ: [
    T({ time: '09:15', result: 'Win', pnl: 100, openTime: '2026-04-01T07:00:00Z', closeTime: '2026-04-01T07:45:00Z' }),
    T({ time: '09:45', result: 'Win', pnl: 50 }),
    T({ time: '09:05', result: 'Loss', pnl: -20 }),
    T({ time: '10:00', result: 'Win', pnl: 5 }),
    T({ time: '', session: '', openTime: '2026-04-01T22:30:00Z', result: 'Loss', pnl: -9 }),
  ],
  momentumSetupGroups: [
    T({ result: 'Win', pnl: 1, setupId: 'A' }), T({ result: 'Win', pnl: 1, setupId: 'A' }),
    T({ result: 'Win', pnl: 1, setupId: 'A' }), T({ result: 'Loss', pnl: -1, setupId: 'B' }),
    T({ result: 'Loss', pnl: -1, setupId: 'B' }), T({ result: 'Win', pnl: 1 }),
    T({ result: 'BE', pnl: 0 }),
  ],
};
function randomSet(seed, n) {
  const rnd = mulberry32(seed);
  const pairs = [['EURUSD', 'Forex', 1.1, 1.09], ['GBPUSD', 'Forex', 1.27, 1.25], ['USDJPY', 'Forex', 151.0, 150.5],
    ['XAUUSD', 'Commodities', 2300, 2280], ['US30', 'Indices', 39000, 38800], ['BTCUSD', 'Crypto', 67000, 65000]];
  const results = ['Win', 'Loss', 'BE', 'Pending'];
  const sessions = ['London', 'Tokyo Session', 'New York Session', 'London/NY Overlap', 'Session', ''];
  const out = [];
  for (let i = 0; i < n; i++) {
    const p = pairs[Math.floor(rnd() * pairs.length)];
    const day = 1 + Math.floor(rnd() * 28);
    const month = 1 + Math.floor(rnd() * 12);
    const t = T({
      pair: p[0], assetType: p[1], entryPrice: p[2], stopLoss: p[3],
      takeProfit: p[2] * 1.02, lots: 0.25 + rnd() * 2,
      direction: rnd() < 0.5 ? 'Long' : 'Short',
      date: `2026-${String(month).padStart(2, '0')}-${String(day).padStart(2, '0')}`,
      time: `${String(Math.floor(rnd() * 24)).padStart(2, '0')}:${String(Math.floor(rnd() * 60)).padStart(2, '0')}`,
      session: sessions[Math.floor(rnd() * sessions.length)],
      result: results[Math.floor(rnd() * results.length)],
      pnl: Math.round((rnd() * 2000 - 900) * 100) / 100,
      rr: Math.round(rnd() * 40) / 10,
      commissions: rnd() < 0.5 ? 2.5 : undefined,
      fees: rnd() < 0.3 ? 1.25 : undefined,
      swap: rnd() < 0.3 ? -0.75 : undefined,
      setupId: rnd() < 0.3 ? `S${Math.floor(rnd() * 5)}` : undefined,
    });
    if (rnd() < 0.4) {
      const hh = String(Math.floor(rnd() * 24)).padStart(2, '0');
      t.openTime = `${t.date}T${hh}:00:00Z`;
      t.closeTime = `${t.date}T${hh}:${String(15 + Math.floor(rnd() * 44)).padStart(2, '0')}:00Z`;
    }
    out.push(t);
  }
  return out;
}
for (let s = 1; s <= 5; s++) fixtures[`random_seed${s}`] = randomSet(1000 + s, 200);

// ---------- run comparisons ------------------------------------------------
for (const [name, trades] of Object.entries(fixtures)) {
  check(`${name}.calculateStats`, ts.calculateStats(trades), W.calculateStats(trades));
  check(`${name}.dashboardSummary`, refDashboardSummary(trades), W.dashboardSummary(trades));
  check(`${name}.currentStreak`, refCurrentStreak(trades), W.currentStreak(trades));
  check(`${name}.equityCurve`, refEquityCurve(trades), W.equityCurve(trades));
  check(`${name}.momentumStreaks`, refMomentumStreaks(trades), W.momentumStreaks(trades));
  check(`${name}.sessionBreakdown`, refSessionBreakdown(trades), W.sessionBreakdown(trades));
  check(`${name}.drawdownSeriesPct@10000`, refDrawdownSeriesPct(trades, 10000), W.drawdownSeriesPct(trades, 10000));
  check(`${name}.drawdownSeriesPct@0`, refDrawdownSeriesPct(trades, 0), W.drawdownSeriesPct(trades, 0));
  const hourlyOk = trades.every((t) => (ts.getSastHourFromTrade(t) ?? 0) < 24);
  if (hourlyOk) {
    const ref = refHourly(trades);
    check(`${name}.hourlyBreakdown`, ref.hourly, W.hourlyBreakdown(trades));
    check(`${name}.hourlyRanking`, ref.ranking, W.hourlyRanking(trades));
  }
  check(`${name}.sastHourFirst`, trades.map((t) => ts.getSastHourFromTrade(t)), trades.map((t) => W.getSastHourFromTrade(t)));
}

// trade-calculations scalars over every fixture trade + probes
const rrForms = [
  { assetType: 'Forex', pair: 'EURUSD', direction: 'Long', entryPrice: '1.1000', stopLoss: '1.0900', takeProfit: '1.1200', lots: '1' },
  { assetType: 'Commodities', pair: 'XAUUSD', direction: 'Short', entryPrice: 2300, stopLoss: 2320, takeProfit: 2260, lots: 0.5 },
  { entryPrice: 0, stopLoss: 1, takeProfit: 2 },
  { assetType: 'Forex', pair: 'USDJPY', direction: 'Long', entryPrice: '151.00', stopLoss: '150.50', exitPrice: '152.00', lots: '2' },
];
for (const [i, f] of rrForms.entries()) check(`riskReward[${i}]`, ts.calculateRiskReward(f), W.calculateRiskReward(f));
for (const [a, p] of [['Forex', 'USDJPY'], ['Forex', 'EUR/USD'], [undefined, 'EURUSD'], [undefined, 'US30'], ['Commodities', 'XAUUSD'], ['Commodities', 'WTI'], ['Indices', 'US30'], ['Crypto', 'BTCUSD'], ['', 'GBPJPY'], ['Forex', undefined]]) {
  check(`getPipSize(${a},${p})`, ts.getPipSize(a, p), W.getPipSize(a, p));
}
for (const time of ['03:15', '10:00', '16:00', '20:00', '25:00', 'xx:00', '', '00:00', '23:59']) {
  check(`getSessionFromTime(${JSON.stringify(time)})`, ts.getSessionFromTime(time), W.getSessionFromTime(time));
}
let pnlChecked = 0;
for (const [name, trades] of Object.entries(fixtures)) {
  for (const t of trades) {
    check(`${name}.calculatePnL#${pnlChecked}`, ts.calculatePnL(t), W.calculatePnL(t));
    check(`${name}.calculatePnLAtPriceSL#${pnlChecked}`, ts.calculatePnLAtPrice(t, t.stopLoss), W.calculatePnLAtPrice(t, t.stopLoss));
    pnlChecked++;
  }
}

// ---------- benchmark: 10k synthetic trades --------------------------------
const benchTrades = randomSet(424242, 10000);
function bench(fn, reps = 5) {
  fn();
  let best = Infinity;
  for (let i = 0; i < reps; i++) {
    const t0 = performance.now();
    fn();
    best = Math.min(best, performance.now() - t0);
  }
  return best;
}
const tsMs = bench(() => ts.calculateStats(benchTrades));
const wasmMs = bench(() => W.calculateStats(benchTrades));
console.log(`BENCH 10k calculateStats: TS=${tsMs.toFixed(3)}ms WASM(+JSON)=${wasmMs.toFixed(3)}ms speedup=${(tsMs / wasmMs).toFixed(2)}x`);

console.log(`parity: ${checks - failures}/${checks} checks passed, ${failures} failed, maxAbsErr=${maxAbsErr.toExponential(3)} (tol 1e-9 abs+rel)`);
process.exit(failures === 0 ? 0 : 1);
