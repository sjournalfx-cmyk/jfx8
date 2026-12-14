import json, sys, datetime as dt
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import Rectangle

BG, PANEL, GRID, TXT = "#0d1117", "#131a24", "#222b38", "#c9d1d9"
UP, DN = "#26a69a", "#ef5350"


def swings(bars, lb):
    hs, ls = [], []
    for i in range(lb, len(bars) - lb):
        w = bars[i - lb:i + lb + 1]
        if bars[i]["high"] == max(b["high"] for b in w):
            hs.append(i)
        if bars[i]["low"] == min(b["low"] for b in w):
            ls.append(i)
    return hs, ls


def lower_highs(bars, hs, n=3):
    # walk back from the latest swing high, keep each older high that is higher
    seq = []
    for i in reversed(hs):
        if not seq or bars[i]["high"] > bars[seq[-1]]["high"]:
            seq.append(i)
        if len(seq) == n:
            break
    return list(reversed(seq))


def main(sym, bars_file, out, entry, sl, tp, title, dec, pip, n_show=110, lb=3):
    bars = json.load(open(bars_file))["bars"][-n_show:]
    hs, ls = swings(bars, lb)
    lh = lower_highs(bars, hs)
    # BOS: latest swing low (after first LH) that a later close broke
    bos = None
    for j in reversed(ls):
        if j < lh[0]:
            break
        brk = next((k for k in range(j + 1, len(bars)) if bars[k]["close"] < bars[j]["low"]), None)
        if brk is not None:
            bos = (j, brk)
            break

    fig, ax = plt.subplots(figsize=(12, 7), dpi=110)
    fig.patch.set_facecolor(BG); ax.set_facecolor(PANEL)
    for i, b in enumerate(bars):
        c = UP if b["close"] >= b["open"] else DN
        ax.vlines(i, b["low"], b["high"], color=c, lw=0.9)
        lo, hi = sorted((b["open"], b["close"]))
        ax.add_patch(Rectangle((i - 0.35, lo), 0.7, max(hi - lo, 1e-9), color=c))
    n = len(bars)

    # supply zone: body-to-high of the last lower-high candle, extended right
    z = bars[lh[-1]]
    ztop, zbot = z["high"], max(z["open"], z["close"])
    ax.add_patch(Rectangle((lh[-1] - 0.5, zbot), n + 6 - lh[-1], ztop - zbot, color=DN, alpha=0.18))
    ax.text(lh[-1] + 1, ztop, "Supply", color=DN, fontsize=8, va="bottom")

    # trendline through lower highs, extended a few bars
    x0, x1 = lh[0], lh[-1]
    y0, y1 = bars[x0]["high"], bars[x1]["high"]
    slope = (y1 - y0) / (x1 - x0)
    xe = min(n + 3, x1 + 12)
    ax.plot([x0, xe], [y0, y0 + slope * (xe - x0)], color="#b39ddb", lw=1.4)
    for k, i in enumerate(lh):
        ax.annotate(f"LH{k+1}", (i, bars[i]["high"]), xytext=(0, 8), textcoords="offset points",
                    ha="center", color="#ffb74d", fontsize=8, weight="bold")

    if bos:
        j, k = bos
        lvl = bars[j]["low"]
        ax.hlines(lvl, j, k + 3, color="#ff9800", ls="--", lw=1.2)
        ax.text(k + 3.5, lvl, f"BOS {lvl:.{dec}f}", color="#ff9800", fontsize=8, va="center")

    # trade box over the last stretch
    s = n - 18; e = n + 8
    ax.add_patch(Rectangle((s, entry), e - s, sl - entry, color=DN, alpha=0.15))
    ax.add_patch(Rectangle((s, tp), e - s, entry - tp, color=UP, alpha=0.13))
    rr = abs(entry - tp) / abs(sl - entry)
    for p, lab, c, ls_ in [(entry, f"Entry {entry:.{dec}f}", "#64b5f6", "-"),
                           (sl, f"SL {sl:.{dec}f} ({abs(sl-entry)/pip:.0f} pips)", DN, "--"),
                           (tp, f"TP {tp:.{dec}f} ({abs(entry-tp)/pip:.0f} pips)  1:{rr:.1f}R", UP, "--")]:
        ax.hlines(p, s, e, color=c, ls=ls_, lw=1.2)
        ax.text(e + 0.5, p, lab, color=c, fontsize=8.5, va="center",
                bbox=dict(fc=BG, ec=c, lw=0.6, pad=2))

    lows = min(min(b["low"] for b in bars), tp); highs = max(max(b["high"] for b in bars), sl)
    pad = (highs - lows) * 0.05
    ax.set_ylim(lows - pad, highs + pad); ax.set_xlim(-1, e + 16)
    ticks = list(range(0, n, 18))
    ax.set_xticks(ticks)
    ax.set_xticklabels([dt.datetime.utcfromtimestamp(bars[i]["time"]).strftime("%d %b %H:%M") for i in ticks])
    ax.yaxis.tick_right(); ax.yaxis.set_major_formatter(matplotlib.ticker.FormatStrFormatter(f"%.{dec}f"))
    ax.tick_params(colors=TXT, labelsize=8)
    ax.grid(color=GRID, lw=0.5)
    for sp in ax.spines.values(): sp.set_color(GRID)
    ax.set_title(title, color=TXT, loc="left", fontsize=12, weight="bold")
    fig.text(0.125, 0.905, "H1 · times UTC · Hark analysis, not advice", color="#8b949e", fontsize=8)
    fig.tight_layout(rect=(0, 0, 1, 0.97))
    fig.savefig(out, facecolor=BG)
    print(sym, "LH", [round(bars[i]["high"], dec) for i in lh], "BOS", bos and round(bars[bos[0]]["low"], dec))


if __name__ == "__main__":
    a = sys.argv
    main(a[1], a[2], a[3], float(a[4]), float(a[5]), float(a[6]), a[7], int(a[8]), float(a[9]))
