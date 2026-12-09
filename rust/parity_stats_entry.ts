// Parity harness entry: re-export the ORIGINAL TS pure functions so
// esbuild can bundle them for Node-side comparison against the WASM build.
// This file is never imported by the app.
export { calculateStats } from '../lib/statsUtils';
export {
  calculatePnL,
  calculatePnLAtPrice,
  calculateRiskReward,
  getPipSize,
  getSessionFromTime,
} from '../lib/trade-calculations';
export {
  getCompletedTrades,
  sortTradesChronologically,
} from '../lib/analyticsUtils';
export { getSastHourFromTrade } from '../lib/timeUtils';
