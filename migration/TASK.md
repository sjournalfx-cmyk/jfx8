# Task: Explained analysis — Price Action vs SMC, tested on GBPUSD and USDJPY

Branch: `rust-migration`. Only touch `rust/crates/jfx_chart` (+ tests, CLI), `rust/crates/jfx_api` chart route if needed, `docs/CHARTS-API.md`, and `migration/`. Nothing else (no workflows, secrets, MODEL/VARIANT, vercel.json, trade/order endpoints). Analysis only: never place orders.

Goal: every object the engine draws (trendline, swing label, zone, order block, BOS/CHoCH, trade box) must come with a **valid, data-backed reason**, and the trade direction must be justified. Two methods.

## 1. Spec: `method`
Add `"method": "price_action" | "smc"` to ChartSpec (default keeps current behaviour = smc-lite). Response (JSON route + CLI `--explain out.json`) returns `analysis`:
```
{ method, bias: "buy"|"sell"|"none", bias_reason,
  objects: [{ id, kind, price(s), bar_times, reason }],
  trade: { side, entry, stop_loss, take_profit, rr, entry_reason, sl_reason, tp_reason } | null,
  invalidation }
```
Each `reason` must cite the actual bars (UTC time + price) it rests on, e.g. "Trendline joins swing highs 1.28910 (12 Dec 09:00) and 1.28650 (13 Dec 14:00); third touch 1.28590 (14 Dec 08:00) rejected". No generic text.

## 2. Price action rules (`price_action`)
- Swings: fractal highs/lows (lookback configurable, default 3).
- Trend: HH/HL = up, LH/LL = down, else range. State which swings prove it.
- Trendline: only through ≥2 swing points of the trend side, with a 3rd touch or explicit "unconfirmed" flag. Report touches and violations.
- Support/resistance: horizontal levels with ≥2 reactions (list them).
- Entry trigger: a candle pattern at a level/trendline (pin bar, engulfing, inside-bar break) — name the bar.
- Direction: with the trend only; SL beyond the swing that invalidates the idea; TP at the next opposite level, min 1:1.5 RR, else `trade: null` with reason.

## 3. SMC rules (`smc`)
- Structure: BOS (close beyond last swing in trend direction) and CHoCH (first break against it). Cite the swing broken and the closing bar.
- Order block: the **last opposite-colour candle before the impulsive leg that caused the BOS** (bearish OB = last up-candle before the down-impulse). Zone = that candle's body→wick. Valid only if the leg also left an imbalance (FVG) and the OB is unmitigated; explain why this OB was picked over others.
- FVG: 3-candle gaps, show unfilled ones.
- Liquidity: equal highs/lows or the swing that was swept, if any.
- Premium/discount: sells only from premium (>50% of the dealing range), buys from discount; say the range used.
- Trade: entry at OB edge/50%, SL beyond OB, TP at the opposite liquidity/swing, min 1:2, else `trade: null` with reason.

## 4. Render
Draw the reasons compactly: number every object on the chart (①②③…) and add a legend panel under the plot listing number → short reason (≤ 90 chars each, full text stays in JSON). Keep the "hark" style and the no-overlap guarantees/test from the last task.

## 5. Test on live data (already in repo)
- `migration/charts/live-GBPUSD.json` → `method: price_action`
- `migration/charts/live-USDJPY.json` → `method: smc`
NOTE: USDJPY bars come back ~16179.3 with digits 3; real price is ~161.793. This looks like a scaling bug in the candles endpoint (`/api/ctrader/candles`). For the test, divide by 100 in the fixture loader only for this file, and write the bug (with evidence) in the report. Do not change the endpoint in this task.
- Do NOT hard-code levels: the engine must find them. Let the detector decide bias; if no valid setup, `trade: null` is a valid result.
- Write `migration/charts/explain-GBPUSD.json`, `explain-USDJPY.json`, and PNGs `pa-GBPUSD.png`, `smc-USDJPY.png` (`git add -f`). Open the PNGs and iterate until clean.
- Unit tests: OB picker on a synthetic series (pick the correct last opposite candle; reject a mitigated one), BOS vs CHoCH, trendline needs ≥2 swings, RR filter returns `trade: null`, every object has a non-empty reason citing a bar time.
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` in `rust/` must pass.
- Append "Explained analysis" to `migration/CHARTS-REPORT.md`: test summary, both analyses in plain English (bias, each object + reason, trade or why none), and the USDJPY scaling bug.
