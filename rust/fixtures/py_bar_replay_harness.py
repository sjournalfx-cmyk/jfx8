"""Offline parity harness for the legacy ``bar_replay.py`` engine.

Stubs ``MetaTrader5`` with bars loaded from a CSV fixture so the unmodified
Python engine can be exercised deterministically without a terminal or broker.
This file is new migration scaffolding; the legacy script is never edited.
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import io
import json
import sys
import types
from pathlib import Path

import numpy as np

_FIXTURES = Path(__file__).resolve().parent
_REPO_ROOT = _FIXTURES.parents[1]


def _load_bars(path: Path):
    with path.open(newline="", encoding="utf-8") as handle:
        rows = list(csv.DictReader(handle))
    dtype = [
        ("time", "<i8"),
        ("open", "<f8"),
        ("high", "<f8"),
        ("low", "<f8"),
        ("close", "<f8"),
        ("tick_volume", "<i8"),
        ("spread", "<i8"),
        ("real_volume", "<i8"),
    ]
    bars = np.zeros(len(rows), dtype=dtype)
    for index, row in enumerate(rows):
        bars[index]["time"] = int(row["time"])
        for key in ("open", "high", "low", "close"):
            bars[index][key] = float(row[key])
        for key in ("tick_volume", "spread", "real_volume"):
            bars[index][key] = int(row[key])
    return bars


def _install_mt5_stub(bars):
    module = types.ModuleType("MetaTrader5")
    module.TIMEFRAME_H1 = 1
    module.initialize = lambda *args, **kwargs: True
    module.shutdown = lambda *args, **kwargs: None
    module.copy_rates_from_pos = lambda *args, **kwargs: bars
    sys.modules["MetaTrader5"] = module


def _bar_time(engine, index):
    return engine.data.iloc[index]["time"].strftime("%Y-%m-%dT%H:%M:%S")


def _money(value):
    return f"{value:.2f}"


def run(bars_path: Path, commands: str, initial_balance: float, lots: float) -> dict:
    bars = _load_bars(bars_path)
    _install_mt5_stub(bars)
    sys.path.insert(0, str(_REPO_ROOT))
    import bar_replay  # noqa: E402  (import after the MT5 stub is installed)

    with contextlib.redirect_stdout(io.StringIO()):
        engine = bar_replay.BarReplayEngine(
            symbol="EURUSD",
            timeframe=1,
            bars_to_fetch=len(bars),
            initial_balance=initial_balance,
        )
        if not engine.initialize_data():
            raise SystemExit("legacy engine failed to initialize")
        engine.position = None
        for raw in commands.split(","):
            command = raw.strip().lower()
            if command in {"n", ""}:
                if not engine.next_bar():
                    break
            elif command == "b":
                engine.open_trade("BUY", lots=lots)
            elif command == "s":
                engine.open_trade("SELL", lots=lots)
            elif command == "c":
                engine.close_trade()
            elif command == "q":
                break
    trades = []
    for trade in engine.trade_history:
        trades.append(
            {
                "type": trade["type"],
                "entry_price": round(float(trade["entry_price"]), 5),
                "lots": float(trade["lots"]),
                "entry_time": str(trade["entry_time"]),
                "exit_price": round(float(trade["exit_price"]), 5),
                "exit_time": str(trade["exit_time"]),
                "pnl": round(float(trade["pnl"]), 2),
            }
        )
    position = None
    if engine.position is not None:
        position = {
            "type": engine.position["type"],
            "entry_price": round(float(engine.position["entry_price"]), 5),
            "lots": float(engine.position["lots"]),
            "entry_time": str(engine.position["entry_time"]),
        }
    return {
        "initial_balance": round(float(initial_balance), 2),
        "final_balance": round(float(engine.balance), 2),
        "equity": round(float(engine.equity), 2),
        "trades": trades,
        "open_position": position,
    }


def render_text(result: dict) -> str:
    lines = [
        f"initial_balance={_money(result['initial_balance'])}",
        f"final_balance={_money(result['final_balance'])}",
        f"equity={_money(result['equity'])}",
        f"trades={len(result['trades'])}",
    ]
    for trade in result["trades"]:
        lines.append(
            "trade={type}|entry={entry_price:.5f}|lots={lots:.2f}|"
            "entry_time={entry_time}|exit={exit_price:.5f}|"
            "exit_time={exit_time}|pnl={pnl:.2f}".format(**trade)
        )
    position = result["open_position"]
    if position is None:
        lines.append("open=NONE")
    else:
        lines.append(
            "open={type}|entry={entry_price:.5f}|lots={lots:.2f}|entry_time={entry_time}".format(
                **position
            )
        )
    return "\n".join(lines) + "\n"


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bars", default=str(_FIXTURES / "bars.csv"))
    parser.add_argument("--commands", default="n,n,b,n,n,n,c,n,s,n,n,c,q")
    parser.add_argument("--initial-balance", type=float, default=10000.0)
    parser.add_argument("--lots", type=float, default=0.1)
    parser.add_argument("--format", choices=["text", "json"], default="text")
    args = parser.parse_args(argv)
    result = run(Path(args.bars), args.commands, args.initial_balance, args.lots)
    if args.format == "json":
        print(json.dumps(result, indent=2, sort_keys=True))
    else:
        sys.stdout.write(render_text(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
