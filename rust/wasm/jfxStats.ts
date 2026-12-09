/**
 * Typed TS wrapper over the `jfx_stats` WASM build (Phase 4).
 *
 * Signatures mirror the TS originals (`lib/statsUtils.ts`,
 * `lib/trade-calculations.ts`, and the Dashboard/widget inline memos).
 * Nothing in the app imports this file yet — wiring is a later decision.
 *
 * Usage:
 *   import { initJfxStats, calculateStats } from './jfxStats';
 *   await initJfxStats();            // loads ../crates/jfx_stats/pkg
 *   const stats = calculateStats(trades);
 *
 * Build the WASM with:  wasm-pack build --target web rust/crates/jfx_stats
 * (output lands in rust/crates/jfx_stats/pkg, gitignored).
 */

// The wasm-pack "web" target output. Typed structurally below so this
// wrapper compiles without the generated .d.ts being present in tree.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
import * as wasmPkg from '../crates/jfx_stats/pkg/jfx_stats.js';

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const wasm = wasmPkg as any;

/** Subset of the TS `Trade` interface the statistics maths reads. */
export interface TradeStatsInput {
  pair?: string;
  assetType?: string;
  date?: string;
  time?: string;
  session?: string;
  direction?: string;
  entryPrice?: number;
  exitPrice?: number;
  stopLoss?: number;
  takeProfit?: number;
  lots?: number;
  contractSize?: number;
  result?: string;
  pnl?: number;
  commissions?: number;
  fees?: number;
  swap?: number;
  rr?: number;
  openTime?: string;
  closeTime?: string;
  setupId?: string;
  [key: string]: unknown;
}

export interface PairStat {
  pnl: number;
  trades: number;
  wins: number;
}

export interface PairExtreme {
  symbol: string;
  pnl: number;
}

/** Return type of the original `calculateStats` — field-for-field. */
export interface TradeStats {
  netProfit: number;
  grossProfit: number;
  grossLoss: number;
  winRate: number;
  /** May be `Infinity`, exactly like the TS original. */
  profitFactor: number;
  avgWin: number;
  avgLoss: number;
  rrRatio: number;
  totalTrades: number;
  numWins: number;
  numLosses: number;
  numBE: number;
  maxConsecutiveWins: number;
  maxConsecutiveLosses: number;
  largestProfit: number;
  largestLoss: number;
  totalCommissions: number;
  totalFees: number;
  totalSwap: number;
  avgHoldTime: number;
  avgWinHoldTime: number;
  avgLossHoldTime: number;
  avgBEHoldTime: number;
  avgTradePnL: number;
  openTrades: number;
  totalTradingDays: number;
  winningDays: number;
  losingDays: number;
  breakevenDays: number;
  avgDailyPnL: number;
  avgWinningDay: number;
  avgLosingDay: number;
  largestWinDay: number;
  largestLossDay: number;
  tradeExpectancy: number;
  maxDrawdown: number;
  avgDrawdown: number;
  maxConsecutiveWinDays: number;
  maxConsecutiveLossDays: number;
  pairStats: Record<string, PairStat>;
  bestPair: PairExtreme | null;
  worstPair: PairExtreme | null;
  avgPlannedR: number;
  avgRealizedR: number;
  validRealizedRCount: number;
}

export interface DashboardSummary {
  totalPnL: number;
  numWins: number;
  numLosses: number;
  /** `toFixed(1)`-rounded in the original; 0 (number) when empty. */
  winRate: number;
  /** String in the original (`"9.9"` cap) — kept as a string here too. */
  profitFactor: string;
}

export interface CurrentStreak {
  count: number;
  type: string;
}

export interface DrawdownPoint {
  balance: number;
  drawdown: number;
}

export interface MomentumStreaks {
  longestWin: number;
  longestLoss: number;
  currentStreakType: string | null;
  currentStreakValue: number;
  recent: string[];
}

export interface SessionRow {
  name: string;
  pnl: number;
  winRate: number;
  count: number;
}

export interface HourlyRow {
  hour: number;
  label: string;
  pnl: number;
  count: number;
  avgHoldMinutes: number;
}

export interface HourlyRankingRow {
  hour: number;
  label: string;
  count: number;
  wins: number;
  winRate: number;
  avgHoldMinutes: number;
  avgPnL: number;
}

export interface RiskReward {
  risk: number;
  reward: number;
  rr: number;
}

let ready = false;

/** Load + initialise the WASM module (web target). Idempotent. */
export async function initJfxStats(
  input?: BufferSource | URL | RequestInfo,
): Promise<void> {
  if (ready) return;
  await wasm.default(input);
  ready = true;
}

function ensureReady(): void {
  if (!ready) {
    throw new Error('jfxStats: call await initJfxStats() before use');
  }
}

/** Revive Rust's non-finite sentinels to real JS numbers, deeply. */
function revive(value: unknown): unknown {
  if (value === '__INF__') return Infinity;
  if (value === '__NEG_INF__') return -Infinity;
  if (value === '__NAN__') return NaN;
  if (Array.isArray(value)) return value.map(revive);
  if (value !== null && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      out[k] = revive(v);
    }
    return out;
  }
  return value;
}

function parse<T>(json: string): T {
  return revive(JSON.parse(json)) as T;
}

/** `lib/statsUtils.ts::calculateStats` */
export function calculateStats(trades: TradeStatsInput[]): TradeStats {
  ensureReady();
  return parse<TradeStats>(wasm.calculate_stats_json(JSON.stringify(trades ?? [])));
}

/** `components/Dashboard.tsx` quick-stats memo */
export function dashboardSummary(trades: TradeStatsInput[]): DashboardSummary {
  ensureReady();
  return parse<DashboardSummary>(wasm.dashboard_summary_json(JSON.stringify(trades ?? [])));
}

/** `components/Dashboard.tsx` current streak (null when none) */
export function currentStreak(trades: TradeStatsInput[]): CurrentStreak | null {
  ensureReady();
  return parse<CurrentStreak | null>(wasm.current_streak_json(JSON.stringify(trades ?? [])));
}

/** `components/Dashboard.tsx` equity curve (starts at 0) */
export function equityCurve(trades: TradeStatsInput[]): number[] {
  ensureReady();
  return parse<number[]>(wasm.equity_curve_json(JSON.stringify(trades ?? [])));
}

/** `DrawdownOverTimeWidget` %-drawdown series */
export function drawdownSeriesPct(
  trades: TradeStatsInput[],
  startingBalance: number,
): DrawdownPoint[] {
  ensureReady();
  return parse<DrawdownPoint[]>(
    wasm.drawdown_series_pct_json(JSON.stringify(trades ?? []), startingBalance),
  );
}

/** `MomentumStreakWidget` streak computation */
export function momentumStreaks(trades: TradeStatsInput[]): MomentumStreaks {
  ensureReady();
  return parse<MomentumStreaks>(wasm.momentum_streaks_json(JSON.stringify(trades ?? [])));
}

/** `MarketSessionWidget` aggregation */
export function sessionBreakdown(trades: TradeStatsInput[]): SessionRow[] {
  ensureReady();
  return parse<SessionRow[]>(wasm.session_breakdown_json(JSON.stringify(trades ?? [])));
}

/** `HourlyPerformanceWidget` main hourly rows */
export function hourlyBreakdown(trades: TradeStatsInput[]): HourlyRow[] {
  ensureReady();
  return parse<HourlyRow[]>(wasm.hourly_breakdown_json(JSON.stringify(trades ?? [])));
}

/** `HourlyPerformanceWidget` ranking rows (best first) */
export function hourlyRanking(trades: TradeStatsInput[]): HourlyRankingRow[] {
  ensureReady();
  return parse<HourlyRankingRow[]>(wasm.hourly_ranking_json(JSON.stringify(trades ?? [])));
}

/** `lib/trade-calculations.ts::calculatePnL` */
export function calculatePnL(trade: TradeStatsInput): number {
  ensureReady();
  return wasm.calculate_pnl_json(JSON.stringify(trade)) as number;
}

/** `lib/trade-calculations.ts::calculatePnLAtPrice` */
export function calculatePnLAtPrice(trade: TradeStatsInput, exitPrice: number): number {
  ensureReady();
  return wasm.calculate_pnl_at_price_json(JSON.stringify(trade), exitPrice) as number;
}

/** `lib/trade-calculations.ts::calculateRiskReward` */
export function calculateRiskReward(
  formData: Record<string, unknown>,
): RiskReward {
  ensureReady();
  return parse<RiskReward>(wasm.calculate_risk_reward_json(JSON.stringify(formData)));
}

/** `lib/trade-calculations.ts::getPipSize` */
export function getPipSize(assetType?: string, pair?: string): number {
  ensureReady();
  return wasm.get_pip_size(assetType, pair) as number;
}

/** `lib/trade-calculations.ts::getSessionFromTime` */
export function getSessionFromTime(time: string): string {
  ensureReady();
  return wasm.get_session_from_time(time) as string;
}

/** `lib/timeUtils.ts::getSastHourFromTrade` (default SAST timezone) */
export function getSastHourFromTrade(trade: TradeStatsInput): number | null {
  ensureReady();
  return parse<number | null>(wasm.sast_hour_from_trade_json(JSON.stringify(trade)));
}
