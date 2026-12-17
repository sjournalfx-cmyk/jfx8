"""A/B parity driver for Phase 3 (vps-manager).

Runs the identical ordered fixture request list against:
  (a) the Python app via FastAPI TestClient with mocked bridge/subprocess/
      edge-function (the only external effects), and
  (b) the Rust mock-backed server over real HTTP (RUST_BASE_URL).

Compares status codes, parsed JSON bodies (ISO timestamps normalised;
Python numeric equality so 0 == 0.0), and selected headers. Two
security-hardening cases are labelled EXPECTED-DIVERGENCE: Python proxies
hostile values into the bridge URL, Rust rejects them with 422 — asserted
as divergence, never hidden.
"""
import http.client
import importlib.util
import json
import os
import re
import sys
from pathlib import Path
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parents[2]
KEY = "parity-key"
os.environ["VPS_API_KEY"] = KEY
os.environ.setdefault("SUPABASE_URL", "https://sb.example")

# ---------------------------------------------------------------- mocks (py)
spec = importlib.util.spec_from_file_location("vpsmgr", ROOT / "vps-manager-main.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)


async def fake_proxy(path, method="GET", body=None):
    if path == "/health":
        return {"bridge_ok": True}
    if path == "/account":
        return {"login": 12345, "server": "Broker-Demo", "name": "Tester",
                "company": "BrokerCo", "balance": 999.5}
    if path == "/positions":
        return {"positions": [{"ticket": 7, "symbol": "EURUSD"}]}
    if path == "/history/all":
        return [{"ticket": 1, "symbol": "EURUSD"}]
    if path.startswith("/history/") or path.startswith("/rates/") or path.startswith("/tick/"):
        return {"proxied": path}
    if path in ("/order", "/close"):
        return {"proxied": path, "body": body}
    raise AssertionError(f"unmocked proxy path {path!r}")


def fake_run(cmd):
    if cmd[0] == "pgrep":
        return "4242"
    if cmd[0] == "uptime":
        return "up 3 days"
    if cmd[0] == "free":
        return "               total        used        free\nMem:            8062        1234        5000"
    return ""


class FakeResp:
    status_code = 200


class FakeClient:
    def __init__(self, *args, **kwargs):
        pass

    async def __aenter__(self):
        return self

    async def __aexit__(self, *args):
        return False

    async def post(self, url, json=None, headers=None):
        return FakeResp()


mod.proxy_to_bridge = fake_proxy
mod.run_cmd = fake_run
mod.check_bridge_health = lambda: {"reachable": True, "status_code": 200}
mod.httpx.AsyncClient = FakeClient

from fastapi.testclient import TestClient  # noqa: E402

# ------------------------------------------------------------------- cases
# body: None = no body at all; dict/list = JSON body.
CASES = [
    {"name": "health_ok", "method": "GET", "path": "/health"},
    {"name": "health_origin_cors", "method": "GET", "path": "/health",
     "headers": {"Origin": "https://example.com"},
     "cmp_headers": ["access-control-allow-origin", "access-control-allow-credentials", "vary"]},
    {"name": "preflight", "method": "OPTIONS", "path": "/api/mt5/account",
     "headers": {"Origin": "https://example.com", "Access-Control-Request-Method": "GET",
                 "Access-Control-Request-Headers": "X-API-Key"},
     "cmp_headers": ["access-control-allow-origin", "access-control-allow-credentials",
                     "access-control-allow-methods", "access-control-allow-headers",
                     "access-control-max-age", "vary"]},
    {"name": "diag_no_key", "method": "GET", "path": "/api/broker/diagnostics"},
    {"name": "diag_bad_key", "method": "GET", "path": "/api/broker/diagnostics",
     "headers": {"X-API-Key": "wrong"}},
    {"name": "diag_ok", "method": "GET", "path": "/api/broker/diagnostics", "auth": True},
    {"name": "account_first", "method": "GET", "path": "/api/mt5/account", "auth": True},
    {"name": "positions", "method": "GET", "path": "/api/mt5/positions", "auth": True},
    {"name": "history", "method": "GET", "path": "/api/mt5/history/EURUSD", "auth": True},
    {"name": "rates_default", "method": "GET", "path": "/api/mt5/rates/EURUSD", "auth": True},
    {"name": "rates_custom", "method": "GET", "path": "/api/mt5/rates/EURUSD?timeframe=H1&count=5", "auth": True},
    {"name": "tick", "method": "GET", "path": "/api/mt5/tick/XAUUSD", "auth": True},
    {"name": "order_defaults", "method": "POST", "path": "/api/mt5/order", "auth": True,
     "body": {"symbol": "EURUSD"}},
    {"name": "order_coercions", "method": "POST", "path": "/api/mt5/order", "auth": True,
     "body": {"symbol": "EURUSD", "volume": "0.5", "sl": None, "tp": 2}},
    {"name": "order_missing_symbol", "method": "POST", "path": "/api/mt5/order", "auth": True, "body": {}},
    {"name": "order_no_body", "method": "POST", "path": "/api/mt5/order", "auth": True},
    {"name": "order_bad_volume", "method": "POST", "path": "/api/mt5/order", "auth": True,
     "body": {"symbol": "EURUSD", "volume": "lots"}},
    {"name": "close_ok", "method": "POST", "path": "/api/mt5/close", "auth": True, "body": {"ticket": "42"}},
    {"name": "close_fractional", "method": "POST", "path": "/api/mt5/close", "auth": True, "body": {"ticket": 42.5}},
    {"name": "creds_no_user", "method": "POST", "path": "/api/broker/credentials", "auth": True,
     "body": {"server": "S", "login": "1", "password": "p"}},
    {"name": "creds_no_body", "method": "POST", "path": "/api/broker/credentials?user_id=u1", "auth": True},
    {"name": "creds_ok", "method": "POST", "path": "/api/broker/credentials?user_id=u1", "auth": True,
     "body": {"server": "S", "login": "12345", "password": "pw", "id_token": "jwt123"}},
    {"name": "status_after_creds", "method": "GET", "path": "/api/broker/status/u1", "auth": True},
    {"name": "account_after_creds", "method": "GET", "path": "/api/mt5/account", "auth": True},
    {"name": "sync_unknown_user", "method": "POST", "path": "/api/broker/sync", "auth": True,
     "body": {"user_id": "nobody", "sync_key": "k"}},
    {"name": "sync_no_body", "method": "POST", "path": "/api/broker/sync", "auth": True},
    {"name": "sync_missing_field", "method": "POST", "path": "/api/broker/sync", "auth": True,
     "body": {"user_id": "u1"}},
    {"name": "sync_ok", "method": "POST", "path": "/api/broker/sync", "auth": True,
     "body": {"user_id": "u1", "sync_key": "k"}},
    {"name": "status_after_sync", "method": "GET", "path": "/api/broker/status/u1", "auth": True},
    {"name": "diag_after_sync", "method": "GET", "path": "/api/broker/diagnostics", "auth": True},
    {"name": "disconnect", "method": "POST", "path": "/api/broker/disconnect/u1", "auth": True},
    {"name": "disconnect_unknown", "method": "POST", "path": "/api/broker/disconnect/nobody", "auth": True},
    {"name": "status_after_disconnect", "method": "GET", "path": "/api/broker/status/u1", "auth": True},
    {"name": "legacy_sync", "method": "POST", "path": "/api/mt5/sync", "auth": True},
    {"name": "unknown_route", "method": "GET", "path": "/nope", "auth": True},
    {"name": "method_not_allowed", "method": "POST", "path": "/health", "auth": True,
     "cmp_headers": ["allow"]},
    {"name": "trailing_slash", "method": "GET", "path": "/health/", "cmp_headers": ["location"]},
    {"name": "rates_bad_count", "method": "GET", "path": "/api/mt5/rates/EURUSD?count=abc", "auth": True},
    {"name": "status_unknown_shape", "method": "GET", "path": "/api/broker/status/nobody", "auth": True},
    # Security hardening: Python proxies these raw; Rust must 422.
    {"name": "history_hostile_symbol", "method": "GET",
     "path": "/api/mt5/history/EUR%2FUSD%3Fx%3D1", "auth": True, "expect": "security-divergence"},
    {"name": "rates_bad_timeframe", "method": "GET",
     "path": "/api/mt5/rates/EURUSD?timeframe=EVIL&count=5", "auth": True, "expect": "security-divergence"},
]

TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?\+00:00$")


def normalize(value):
    if isinstance(value, str) and TS_RE.match(value):
        return "<ts>"
    if isinstance(value, dict):
        return {k: normalize(v) for k, v in value.items()}
    if isinstance(value, list):
        return [normalize(v) for v in value]
    return value


def parse_body_text(text):
    try:
        return normalize(json.loads(text))
    except Exception:
        return text.strip()


def normalize_headers(hdrs, wanted):
    out = {}
    for name in wanted:
        value = hdrs.get(name)
        if name == "location" and value:
            # Compare redirect targets by path (authorities differ by
            # construction: testserver vs 127.0.0.1:<port>).
            value = urlparse(value).path
        out[name] = value
    return out


def run_python():
    client = TestClient(mod.app, raise_server_exceptions=False)
    results = {}
    for case in CASES:
        headers = dict(case.get("headers", {}))
        if case.get("auth"):
            headers["X-API-Key"] = KEY
        kwargs = {"headers": headers, "follow_redirects": False}
        if "body" in case:
            kwargs["json"] = case["body"]
        resp = client.request(case["method"], case["path"], **kwargs)
        hdrs = {k.lower(): v for k, v in resp.headers.items()}
        results[case["name"]] = {
            "status": resp.status_code,
            "body": parse_body_text(resp.text),
            "headers": normalize_headers(hdrs, case.get("cmp_headers", [])),
        }
    return results


def run_http(base):
    parsed = urlparse(base)
    results = {}
    for case in CASES:
        headers = dict(case.get("headers", {}))
        if case.get("auth"):
            headers["X-API-Key"] = KEY
        body_bytes = None
        if "body" in case:
            body_bytes = json.dumps(case["body"]).encode()
            headers["Content-Type"] = "application/json"
        conn = http.client.HTTPConnection(parsed.hostname, parsed.port, timeout=10)
        try:
            conn.request(case["method"], case["path"], body=body_bytes, headers=headers)
            resp = conn.getresponse()
            text = resp.read().decode("utf-8", "replace")
            hdrs = {k.lower(): v for k, v in resp.getheaders()}
            results[case["name"]] = {
                "status": resp.status,
                "body": parse_body_text(text),
                "headers": normalize_headers(hdrs, case.get("cmp_headers", [])),
            }
        finally:
            conn.close()
    return results


def main():
    base = os.environ.get("RUST_BASE_URL")
    if not base:
        print("RUST_BASE_URL not set", file=sys.stderr)
        return 2
    py_results = run_python()
    rs_results = run_http(base)
    passed = diverged = failed = 0
    for case in CASES:
        name = case["name"]
        py_r, rs_r = py_results[name], rs_results[name]
        same = py_r == rs_r
        if case.get("expect") == "security-divergence":
            ok = rs_r["status"] == 422
            tag = "EXPECTED-DIVERGENCE" if ok else "FAIL"
            print(f"[{tag}] {name}: python={py_r['status']} rust={rs_r['status']} "
                  f"(rust must 422 for hostile bridge-URL input)")
            divergent = ok and not same
            if ok:
                diverged += 1
            else:
                failed += 1
            continue
        if same:
            passed += 1
            print(f"[PASS] {name} ({py_r['status']})")
        else:
            failed += 1
            print(f"[FAIL] {name}\n  python: {json.dumps(py_r, default=str)[:400]}\n"
                  f"  rust:   {json.dumps(rs_r, default=str)[:400]}")
    total = len(CASES)
    print(f"\nparity-vps: {passed} exact-match, {diverged} expected-divergence (security), "
          f"{failed} failed, {total} cases")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
