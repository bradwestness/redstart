#!/usr/bin/env python3
"""Minimal local demo HTTP server for Sandboxed Virtual Browser showcase screenshots."""
import http.server
import socketserver
import sys

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 19124

DASHBOARD_HTML = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>beacon-api · Rate Limiter Inspector</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  body {
    margin: 0; padding: 28px 32px;
    font-family: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", sans-serif;
    background: #0d1117; color: #e2e8f0;
  }
  .wrap { max-width: 960px; margin: 0 auto; }
  .head { display: flex; justify-content: space-between; align-items: center; margin-bottom: 22px; }
  .title { font-size: 20px; font-weight: 700; letter-spacing: -0.02em; }
  .sub { font-size: 13px; color: #858f9f; font-family: ui-monospace, monospace; margin-top: 3px; }
  .badge {
    font-size: 12px; font-weight: 600; color: #4ade80;
    background: rgba(74, 222, 128, 0.12); border: 1px solid rgba(74, 222, 128, 0.35);
    padding: 5px 12px; border-radius: 999px;
  }
  .grid { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 14px; margin-bottom: 22px; }
  .card {
    background: #141923; border: 1px solid rgba(255,255,255,0.08);
    border-radius: 12px; padding: 16px;
  }
  .label { font-size: 11px; text-transform: uppercase; letter-spacing: 0.08em; color: #858f9f; font-weight: 600; }
  .val { font-size: 24px; font-weight: 700; margin-top: 8px; }
  .val.ok { color: #4ade80; }
  .val.accent { color: #f05a28; }
  .meta { font-size: 12px; color: #858f9f; margin-top: 4px; font-family: ui-monospace, monospace; }
  .split { display: grid; grid-template-columns: 1.15fr 1fr; gap: 16px; }
  .panel-head { display: flex; justify-content: space-between; font-size: 13px; font-weight: 600; margin-bottom: 12px; }
  .probe { display: flex; justify-content: space-between; padding: 9px 0; border-top: 1px solid rgba(255,255,255,0.06); font-family: ui-monospace, monospace; font-size: 12.5px; }
  .ok-pill { color: #4ade80; }
  .warn-pill { color: #f05a28; }
  pre { margin: 0; font-family: ui-monospace, monospace; font-size: 12px; line-height: 1.55; color: #94a3b8; white-space: pre-wrap; }
  .metric-num { color: #e2e8f0; font-weight: 600; }
</style>
</head>
<body>
  <div class="wrap">
    <div class="head">
      <div>
        <div class="title">beacon-api &middot; Rate Limiter Inspector</div>
        <div class="sub">http://127.0.0.1:3000 &middot; token-bucket middleware</div>
      </div>
      <span class="badge">&bull; Healthy &middot; 16/16 checks passing</span>
    </div>
    <div class="grid">
      <div class="card">
        <div class="label">Burst Capacity</div>
        <div class="val">10 tokens</div>
        <div class="meta">per-IP TokenBucket</div>
      </div>
      <div class="card">
        <div class="label">Refill Rate</div>
        <div class="val">2.0 req/s</div>
        <div class="meta">steady-state window</div>
      </div>
      <div class="card">
        <div class="label">Allowed (200)</div>
        <div class="val ok">1,482</div>
        <div class="meta">p99 latency 1.4 ms</div>
      </div>
      <div class="card">
        <div class="label">Throttled (429)</div>
        <div class="val accent">19</div>
        <div class="meta">Retry-After attached</div>
      </div>
    </div>
    <div class="split">
      <div class="card">
        <div class="panel-head"><span>Live Endpoint Probes</span><span class="sub">POST /api/login</span></div>
        <div class="probe"><span>POST /api/login &middot; 10.24.0.18</span><span class="ok-pill">200 OK &middot; 8/10 tokens</span></div>
        <div class="probe"><span>POST /api/login &middot; 10.24.0.42</span><span class="warn-pill">429 Too Many &middot; Retry-After: 1</span></div>
        <div class="probe"><span>GET /metrics</span><span class="ok-pill">200 OK &middot; prometheus</span></div>
        <div class="probe"><span>GET /healthz</span><span class="ok-pill">200 OK &middot; 0.3 ms</span></div>
      </div>
      <div class="card">
        <div class="panel-head"><span>GET /metrics</span><span class="sub">text/plain; version=0.0.4</span></div>
        <pre># HELP beacon_rate_limit_allowed_total Allowed login requests
# TYPE beacon_rate_limit_allowed_total counter
beacon_rate_limit_allowed_total{route="/api/login"} <span class="metric-num">1482</span>

# HELP beacon_rate_limit_rejected_total Rejected login requests
# TYPE beacon_rate_limit_rejected_total counter
beacon_rate_limit_rejected_total{route="/api/login"} <span class="metric-num">19</span>

# HELP beacon_bucket_refill_per_sec Token refill rate
beacon_bucket_refill_per_sec <span class="metric-num">2.0</span>
beacon_bucket_burst_capacity <span class="metric-num">10</span></pre>
      </div>
    </div>
  </div>
</body>
</html>
"""


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = DASHBOARD_HTML.encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format, *args):
        pass


class ReuseServer(socketserver.TCPServer):
    allow_reuse_address = True


with ReuseServer(("127.0.0.1", PORT), Handler) as httpd:
    httpd.serve_forever()
