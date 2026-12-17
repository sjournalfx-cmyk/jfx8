#!/usr/bin/env bash
# Phase 4 parity gate: original TS pure functions (bundled with esbuild)
# vs the jfx_stats WASM build, on shared fixtures. Float tol 1e-9.
# Also runs the native 10k-trade benchmark example.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUST_DIR="$ROOT/rust"
PKG="$RUST_DIR/crates/jfx_stats/pkg"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

export PATH="$HOME/.local/bin:$PATH"

echo "[parity-stats] building WASM (wasm-pack --target web)"
if command -v wasm-pack >/dev/null 2>&1; then
  (cd "$RUST_DIR" && wasm-pack build --target web crates/jfx_stats >/dev/null)
else
  echo "[parity-stats] wasm-pack not found; using existing $PKG" >&2
fi
test -f "$PKG/jfx_stats_bg.wasm"

echo "[parity-stats] bundling original TS functions with esbuild"
if [ -x "$ROOT/node_modules/.bin/esbuild" ]; then
  ESBUILD="$ROOT/node_modules/.bin/esbuild"
else
  ESBUILD="npx -y esbuild"
fi
# shellcheck disable=SC2086
$ESBUILD "$RUST_DIR/parity_stats_entry.ts" --bundle --format=esm --platform=node \
  --outfile="$TMP/ts_bundle.mjs" --log-level=error

echo "[parity-stats] running differential harness"
node "$RUST_DIR/parity_stats_harness.mjs" "$TMP/ts_bundle.mjs" "$PKG"

echo "[parity-stats] native 10k bench (release)"
(cd "$RUST_DIR" && cargo run --quiet --release -p jfx_stats --example bench_stats -- 10000)
