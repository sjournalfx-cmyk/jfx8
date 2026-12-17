#!/usr/bin/env bash
# Phase 3 parity gate: vps-manager-main.py (FastAPI TestClient with mocks)
# vs the Rust vps_manager crate (mock-backed server over real HTTP) on the
# identical ordered fixture list (rust/fixtures/py_vps_parity.py).
#
# Compared: status codes, parsed JSON bodies (timestamps normalised,
# numeric equality), and selected headers. Two security-hardening cases
# (hostile symbol / timeframe) are expected divergences: Python proxies
# them raw into the bridge URL, Rust rejects with 422.
#
# Requires: fastapi+httpx for the system python (a venv under ${TMPDIR:-/tmp}
# is created if missing), and a working cargo build. No network calls are
# made by either app under test (all externals mocked); pip may use the
# network once to install fastapi/httpx into the throwaway venv.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUST_DIR="$ROOT/rust"
PY="${PYTHON:-python3}"
PORT="${VPS_PARITY_PORT:-18099}"

pick_python() {
  if "$PY" -c "import fastapi, httpx" >/dev/null 2>&1; then
    echo "$PY"
  elif [ -x /tmp/opencode/vps-venv/bin/python ]; then
    echo /tmp/opencode/vps-venv/bin/python
  else
    local venv="${TMPDIR:-/tmp}/jfx-vps-parity-venv"
    if [ ! -x "$venv/bin/python" ]; then
      echo "[parity-vps] creating throwaway venv at $venv (pip install fastapi httpx)" >&2
      "$PY" -m venv --system-site-packages "$venv"
      "$venv/bin/pip" install -q fastapi httpx
    fi
    echo "$venv/bin/python"
  fi
}
PY="$(pick_python)"
echo "[parity-vps] python: $PY"

echo "[parity-vps] building Rust mock server + real binary"
(cd "$RUST_DIR" && cargo build -p vps_manager --example mock_server --bin vps-manager 2>&1 | tail -2)

SERVER_LOG="$(mktemp)"
VPS_API_KEY=parity-key HOST=127.0.0.1 PORT="$PORT" \
  "$RUST_DIR/target/debug/examples/mock_server" >"$SERVER_LOG" 2>&1 &
SERVER_PID=$!
cleanup() { kill "$SERVER_PID" 2>/dev/null || true; wait "$SERVER_PID" 2>/dev/null || true; }
trap cleanup EXIT

echo "[parity-vps] waiting for mock server on 127.0.0.1:$PORT"
for _ in $(seq 1 50); do
  if "$PY" -c "
import socket, sys
s = socket.socket()
s.settimeout(0.3)
sys.exit(0 if s.connect_ex(('127.0.0.1', $PORT)) == 0 else 1)
" 2>/dev/null; then
    break
  fi
  sleep 0.2
done
if ! kill -0 "$SERVER_PID" 2>/dev/null; then
  echo "[parity-vps] mock server died; log:" >&2
  cat "$SERVER_LOG" >&2
  exit 1
fi

echo "[parity-vps] running fixture comparison"
RUST_BASE_URL="http://127.0.0.1:$PORT" VPS_API_KEY=parity-key "$PY" "$RUST_DIR/fixtures/py_vps_parity.py"
echo "[parity-vps] OK"
