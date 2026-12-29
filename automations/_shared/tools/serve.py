#!/usr/bin/env python3
"""Serve the decision logic of every automation over HTTP, for Make, Zapier or your own code.

GET /                 list of automations
POST /run/<slug>      JSON input in, JSON decision out. Nothing is sent anywhere.

Usage: python3 automations/_shared/tools/serve.py [--host 127.0.0.1] [--port 8080]
Any host other than this machine needs ADESK_TOKEN to be set; callers then send "Authorization: Bearer <token>".
"""
import argparse, hmac, json, os, subprocess, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
PROGRAMS = {p.parent.parent.name: p for p in ROOT.glob("automations/*/*/python/main.py")}
LIMIT = 5_000_000
TOKEN = os.environ.get("ADESK_TOKEN", "")


class Handler(BaseHTTPRequestHandler):
    timeout = 30

    def reply(self, status, data):
        body = json.dumps(data, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def allowed(self):
        if not TOKEN or hmac.compare_digest(self.headers.get("Authorization", "").encode(), f"Bearer {TOKEN}".encode()): return True
        self.reply(401, {"error": "Missing or wrong bearer token"})

    def do_GET(self):
        if not self.allowed(): return
        if self.path != "/": return self.reply(404, {"error": "Not found"})
        self.reply(200, {"automations": sorted(PROGRAMS)})

    def do_POST(self):
        if not self.allowed(): return
        program = PROGRAMS.get(self.path.removeprefix("/run/")) if self.path.startswith("/run/") else None
        if not program: return self.reply(404, {"error": "No such automation"})
        size = self.headers.get("Content-Length", "")
        if not size.isdigit(): return self.reply(411, {"error": "Content-Length is required"})
        if int(size) > LIMIT: return self.reply(413, {"error": f"Body is over {LIMIT} bytes"})
        try: data = json.loads(self.rfile.read(int(size)))
        except ValueError: return self.reply(400, {"error": "Body is not valid JSON"})
        if not isinstance(data, dict): return self.reply(400, {"error": "Body must be a JSON object"})
        # shortcut: starts one Python process per request (about 0.1 s), import the module once if you need high volume
        try: r = subprocess.run([sys.executable, program, "--run", "-"], input=json.dumps(data), capture_output=True, text=True, timeout=30, check=False)
        except subprocess.TimeoutExpired: return self.reply(504, {"error": "Took longer than 30 seconds"})
        if r.returncode:
            return self.reply(422, {"error": "The input does not have the expected shape", "detail": (r.stderr.strip().splitlines() or [""])[-1], "example": f"{program.parent.parent.relative_to(ROOT)}/cases.json"})
        self.reply(200, json.loads(r.stdout))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8080)
    a = p.parse_args()
    if a.host not in ("127.0.0.1", "localhost", "::1") and not TOKEN: sys.exit("Set ADESK_TOKEN before listening on a public address")
    print(f"{len(PROGRAMS)} automations on http://{a.host}:{a.port}")
    try: ThreadingHTTPServer((a.host, a.port), Handler).serve_forever()
    except KeyboardInterrupt: pass


if __name__ == "__main__": main()
