#!/usr/bin/env python3
"""Offline parity harness for parse_calendar_html.

Feeds the saved HTML fixture through the unmodified legacy parser and prints
the normalized event list as JSON, matching the Rust `ff-calendar fetch --input`
envelope closely enough for a field-by-field diff.
"""

import argparse
import json
import sys
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

from dateutil.tz import gettz

from forexfactory.providers.forexfactory_html import parse_calendar_html


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", required=True)
    parser.add_argument("--start", required=True)
    parser.add_argument("--end", required=True)
    parser.add_argument("--tz", default="UTC")
    args = parser.parse_args()

    base = "https://www.forexfactory.com/calendar"
    tzinfo = gettz(args.tz)
    start = datetime.strptime(args.start, "%Y-%m-%d").replace(tzinfo=tzinfo)
    end = datetime.strptime(args.end, "%Y-%m-%d").replace(tzinfo=tzinfo)
    html = Path(args.input).read_text(encoding="utf-8")
    rows = parse_calendar_html(html, base, start, args.tz)
    rows = [
        row
        for row in rows
        if args.start <= row.get("date", "") <= args.end
    ]
    print(json.dumps({"data": rows}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
