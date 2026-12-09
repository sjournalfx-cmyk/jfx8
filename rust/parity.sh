#!/usr/bin/env bash
# Phase 1 parity gate: run the legacy Python entry points and the Rust ports on
# offline fixtures, then byte-diff their outputs. No network, no secrets.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUST_DIR="$ROOT/rust"
FIXTURES="$RUST_DIR/fixtures"
PYTHON="${PYTHON:-/tmp/jfxvenv/bin/python}"

if [[ ! -x "$PYTHON" ]]; then
  PYTHON="$(command -v python3)"
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "[parity] building Rust binaries"
(cd "$RUST_DIR" && cargo build --quiet)

echo "[parity] ForexFactory saved-HTML -> CSV"
PYTHONPATH="$ROOT/scripts" "$PYTHON" -m forexfactory.main \
  --provider saved-html \
  --input "$FIXTURES/ff_calendar_sample.html" \
  --start 2024-12-23 --end 2024-12-24 --tz UTC \
  --csv "$TMP/py_ff.csv" >/dev/null
"$RUST_DIR/target/debug/ff-calendar" scrape \
  --provider saved-html \
  --input "$FIXTURES/ff_calendar_sample.html" \
  --start 2024-12-23 --end 2024-12-24 --tz UTC \
  --csv "$TMP/rs_ff.csv" >/dev/null
diff -u "$TMP/py_ff.csv" "$TMP/rs_ff.csv"

echo "[parity] ForexFactory saved-HTML -> JSON rows"
"$PYTHON" "$FIXTURES/py_ff_json_harness.py" \
  --input "$FIXTURES/ff_calendar_sample.html" \
  --start 2024-12-23 --end 2024-12-24 --tz UTC >"$TMP/py_ff.json"
"$RUST_DIR/target/debug/ff-calendar" fetch \
  --input "$FIXTURES/ff_calendar_sample.html" \
  --start 2024-12-23 --end 2024-12-24 --tz UTC \
  --cache "$TMP/rs_cache.json" >"$TMP/rs_ff.json"
"$PYTHON" - "$TMP/py_ff.json" "$TMP/rs_ff.json" <<'PY'
import json
import sys

py = json.load(open(sys.argv[1], encoding="utf-8"))["data"]
rs = json.load(open(sys.argv[2], encoding="utf-8"))["data"]
if py != rs:
    for index, (left, right) in enumerate(zip(py, rs)):
        if left != right:
            print(f"row {index} differs:\n  py={left}\n  rs={right}")
    if len(py) != len(rs):
        print(f"row count differs: py={len(py)} rs={len(rs)}")
    raise SystemExit(1)
print(f"JSON rows match ({len(py)} events)")
PY

echo "[parity] bar replay batch -> text summary"
"$PYTHON" "$FIXTURES/py_bar_replay_harness.py" \
  --bars "$FIXTURES/bars.csv" \
  --commands "n,n,b,n,n,n,c,n,s,n,n,c,q" \
  --format text >"$TMP/py_bar.txt"
"$RUST_DIR/target/debug/bar_replay" \
  --bars "$FIXTURES/bars.csv" \
  --batch "n,n,b,n,n,n,c,n,s,n,n,c,q" \
  --summary text >"$TMP/rs_bar.txt"
diff -u "$TMP/py_bar.txt" "$TMP/rs_bar.txt"

echo "[parity] PASS"
