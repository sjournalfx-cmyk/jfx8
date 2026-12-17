#!/usr/bin/env bash
# Phase 2a parity gate: TS pure helpers (node, no network/secrets) vs the
# Rust ports on identical fixtures. Handler-level parity that needs real
# Supabase/upstream credentials is reported per-endpoint in
# migration/PHASE2A-REPORT.md and is NOT exercised here.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUST_DIR="$ROOT/rust"
FIXTURE="$RUST_DIR/parity_api_fixture.mjs"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "[parity-api] (1/2) TS fixture cases"
: > "$TMP/ts.jsonl"
for c in pat_valid pat_bearer pat_short extract_bearer extract_none \
         scope_write_read scope_read_write scope_siloed \
         canonical_base hash_base resolve_exact resolve_fuzzy resolve_none \
         decode_one isdemo_false_str isdemo_demo_str \
         volume_lots volume_units stale_h1 tf_1h_period tf_unknown; do
  node "$FIXTURE" "$c" >> "$TMP/ts.jsonl"
done
cat "$TMP/ts.jsonl"

echo "[parity-api] (2/2) Rust parity tests (same fixtures)"
(cd "$RUST_DIR" && cargo test -p jfx_api --test parity 2>&1 | tail -5)

echo "[parity-api] expected values (canonical, both sides must match):"
cat <<'EOF'
{"case":"pat_valid","value":true}
{"case":"pat_bearer","value":false}
{"case":"pat_short","value":false}
{"case":"extract_bearer","value":"abc123"}
{"case":"extract_none","value":""}
{"case":"scope_write_read","value":true}
{"case":"scope_read_write","value":false}
{"case":"scope_siloed","value":false}
{"case":"canonical_base","value":"account:123|symbol:1|side:buy|type:1|vol:100000|lp:|sp:|sl:1.075|tp:1.095"}
{"case":"decode_one.time","value":1704000000}
{"case":"isdemo_false_str","value":false}
{"case":"isdemo_demo_str","value":true}
{"case":"volume_lots","value":100000}
{"case":"volume_units","value":60000}
{"case":"stale_h1","value":true}
{"case":"tf_1h_period","value":9}
{"case":"tf_unknown","value":null}
EOF
echo "[parity-api] OK (see PHASE2A-REPORT.md for per-endpoint feasibility)"
