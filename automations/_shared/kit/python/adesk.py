"""Shared runtime for the Python automations. Standard library only; the Claude helper needs `pip install anthropic`.

Default mode replays fixtures.json and prints what would be sent. Nothing leaves the machine without --live.
"""
import argparse, base64, json, math, os, subprocess, sys, time
import urllib.error, urllib.parse, urllib.request
from datetime import datetime, timezone
from email.message import EmailMessage
from pathlib import Path


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Requests that carry a credential never follow a redirect, so the credential cannot leak to another host."""
    def redirect_request(self, *_): return None


def rnd(n, digits=0):
    """Round half up, the same way as JavaScript's Math.round. Python's own round() rounds 2.5 to 2."""
    f = 10 ** digits
    r = math.floor((n + sys.float_info.epsilon) * f + 0.5) / f
    return int(r) if digits == 0 else r


def num(n):
    """Write a number the way JavaScript and Rust do: 128 rather than 128.0."""
    return str(int(n)) if n == int(n) else str(n)


def _query(q): return urllib.parse.urlencode(q, doseq=True, quote_via=urllib.parse.quote, safe="")


def _env(name):
    value = os.environ.get(name)
    if not value: raise SystemExit(f"Set the environment variable {name}")
    return value


class Kit:
    def __init__(self, folder, live=False, event=None, approved=(), rejected=()):
        self.live, self._approved, self._rejected, self._event = live, set(approved), set(rejected), event
        self.cases = json.loads((folder / "cases.json").read_text(encoding="utf-8"))
        self.fixtures = json.loads((folder / "fixtures.json").read_text(encoding="utf-8"))
        self.fetched, self.sent, self.calls, self.settings, self.dump = [], [], [], set(), False

    def now(self):
        """ISO time. The recorded sample time when not live."""
        if self.live: return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")
        return self.cases[0]["input"].get("now")

    def setting(self, name, default):
        """Configuration from an environment variable when live, converted to the default's type."""
        self.settings.add(name)
        raw = os.environ.get(name) if self.live else None
        if raw is None: return default
        return raw if isinstance(default, str) else json.loads(raw)

    def event(self, step):
        """The payload that started this run: a webhook body, a form or a message."""
        if not self.live: self.fetched.append(step); return self.fixtures[step]
        if self._event is None: raise SystemExit("This automation is event driven. Pass --event FILE, or --event - for stdin")
        return json.loads(sys.stdin.read() if self._event == "-" else Path(self._event).read_text(encoding="utf-8"))

    def _http(self, method, url, headers=None, query=None, body=None, auth=None, read=False):
        parts = urllib.parse.urlsplit(url)
        if parts.scheme != "https" and parts.hostname not in ("localhost", "127.0.0.1"): raise ValueError(f"Refusing a non-HTTPS URL: {url}")
        if query: url += ("&" if parts.query else "?") + _query(query)
        headers = {"accept": "application/json", "user-agent": "automation-desk", **(headers or {})}
        if auth:  # bearer:ENV | header:Name:ENV | basic:USER_ENV:PASSWORD_ENV
            kind, *rest = auth.split(":")
            if kind == "bearer": headers["authorization"] = "Bearer " + _env(rest[0])
            elif kind == "header": headers[rest[0]] = _env(rest[1])
            elif kind == "basic": headers["authorization"] = "Basic " + base64.b64encode(f"{_env(rest[0])}:{_env(rest[1])}".encode()).decode()
            else: raise ValueError(f"Unknown auth {auth}")
        data = None
        if body is not None:
            headers = {k.lower(): v for k, v in headers.items()}
            form = headers.setdefault("content-type", "application/json") == "application/x-www-form-urlencoded"
            data = (_query(body) if form else json.dumps(body)).encode()
        read = read or method == "GET"
        opener = urllib.request.build_opener(*([_NoRedirect] if auth else []))
        for attempt in range(3):
            try:
                with opener.open(urllib.request.Request(url, data, headers, method=method), timeout=30) as r: raw = r.read()
                try: return json.loads(raw) if raw else {}
                except ValueError: return {"data": raw.decode("utf-8", "replace")}
            except urllib.error.HTTPError as e:
                # Only a rate limit proves a write was not applied, so other write failures are not repeated.
                if attempt == 2 or not (e.code == 429 or (read and e.code >= 500)):
                    raise RuntimeError(f"{method} {url.split('?')[0]} returned {e.code}: {e.read()[:300].decode('utf-8', 'replace')}") from None
            except urllib.error.URLError:
                if attempt == 2 or not read: raise
            time.sleep(2 ** attempt)

    def _recorded(self, step, item):
        self.fetched.append(step)
        return self.fixtures[step] if item is None else self.fixtures[step][item]

    def fetch(self, step, method, url, headers=None, query=None, body=None, auth=None, item=None, soft=False):
        """Read from an API. Returns parsed JSON, or {"data": text} when the response is not JSON.

        For one call per record, pass the record's position as `item`; the fixture is then a list with one answer each.
        With `soft`, a failed request gives {"error": reason} instead of ending the run, like onError: continue in n8n."""
        self.calls.append({"step": step, "method": method, "url": url + (("&" if "?" in url else "?") + _query(query) if query else ""), "body": body})
        if not self.live: return self._recorded(step, item)
        try: return self._http(method, url, headers, query, body, auth, read=True)
        except (RuntimeError, OSError) as e:
            if not soft: raise
            print(f"{step}: {e}", file=sys.stderr)
            return {"error": str(e)[:300]}

    def send(self, step, method, url, body=None, headers=None, auth=None):
        """Change something through an API. In sample mode the request is only recorded."""
        self.sent.append({"step": step, "method": method, "url": url, "body": body})
        return self._http(method, url, headers, None, body, auth) if self.live else self.fixtures.get(step, {"ok": True})

    def slack(self, step, channel, text):
        r = self.send(step, "POST", "https://slack.com/api/chat.postMessage", {"channel": channel, "text": text}, auth="bearer:SLACK_BOT_TOKEN")
        if self.live and not r.get("ok"): raise RuntimeError(f"Slack: {r.get('error')}")
        return r

    def gmail(self, step, to, subject, text):
        self.sent.append({"step": step, "method": "GMAIL", "url": to, "body": {"subject": subject, "text": text}})
        if not self.live: return self.fixtures.get(step, {"ok": True})
        m = EmailMessage(); m["To"], m["Subject"] = to, subject; m.set_content(text)
        return self._http("POST", "https://gmail.googleapis.com/gmail/v1/users/me/messages/send", body={"raw": base64.urlsafe_b64encode(bytes(m)).decode()}, auth="bearer:GOOGLE_ACCESS_TOKEN")

    def _sheet(self, sheet_id, tab): return f"https://sheets.googleapis.com/v4/spreadsheets/{sheet_id}/values/{urllib.parse.quote(tab, safe='')}"

    def sheet_rows(self, step, sheet_id, tab):
        """Rows of a tab as objects keyed by the header row. Live values arrive as numbers or strings."""
        if not self.live: self.fetched.append(step); return self.fixtures[step]
        values = self._http("GET", self._sheet(sheet_id, tab), query={"valueRenderOption": "UNFORMATTED_VALUE"}, auth="bearer:GOOGLE_ACCESS_TOKEN").get("values", [])
        return [dict(zip(values[0], r + [""] * (len(values[0]) - len(r)))) for r in values[1:]] if values else []

    def sheet_append(self, step, sheet_id, tab, columns, rows):
        """Append rows. `columns` fixes the cell order and must match the tab's header row."""
        if not rows: return {}
        body = {"values": [["" if r.get(c) is None else r[c] for c in columns] for r in rows]}
        r = self.send(step, "POST", self._sheet(sheet_id, tab) + ":append?valueInputOption=RAW", body, auth="bearer:GOOGLE_ACCESS_TOKEN")
        self.sent[-1]["rows"] = [{c: r[c] for c in columns if r.get(c) not in (None, "")} for r in rows]
        return r

    def _psql(self, sql, params):
        env = {**os.environ, "PGCONNECT_TIMEOUT": "10"}
        script = "".join(f"\\getenv p{i} ADESK_P{i}\n" for i in range(1, len(params) + 1))
        for i in range(len(params), 0, -1):
            v = params[i - 1]
            env[f"ADESK_P{i}"] = v if isinstance(v, str) else json.dumps(v)
            sql = sql.replace(f"${i}", f":'p{i}'")
        script += f"WITH t AS ({sql.strip().rstrip(';')}) SELECT coalesce(json_agg(t), '[]'::json) FROM t;\n"
        r = subprocess.run(["psql", _env("DATABASE_URL"), "-XqAt", "-v", "ON_ERROR_STOP=1"], input=script, env=env, capture_output=True, text=True, check=False)
        if r.returncode: raise RuntimeError(r.stderr.strip())
        return json.loads(r.stdout)

    def sql_rows(self, step, sql, params=()):
        """Read from Postgres through psql. Values go in $1, $2 and are quoted by psql."""
        if not self.live: self.fetched.append(step); return self.fixtures[step]
        return self._psql(sql, params)

    def sql_write(self, step, sql, params=()):
        """Write to Postgres. The statement must end with RETURNING."""
        self.sent.append({"step": step, "method": "SQL", "url": " ".join(sql.split()), "body": list(params)})
        return self._psql(sql, params) if self.live else self.fixtures.get(step, [])

    def claude(self, step, system, prompt, schema, item=None):
        """Ask Claude for JSON that matches `schema`. A refusal, a cut-off answer or an API failure gives {"error": reason}."""
        self.calls.append({"step": step, "system": system, "prompt": prompt, "schema": schema})
        if not self.live: return self._recorded(step, item)
        import anthropic
        try: return self._claude(anthropic, system, prompt, schema)
        except (anthropic.AnthropicError, RuntimeError, ValueError) as e:
            print(f"{step}: {e}", file=sys.stderr)
            return {"error": str(e)[:300]}

    def _claude(self, anthropic, system, prompt, schema):
        r = anthropic.Anthropic().beta.messages.create(
            model=os.environ.get("CLAUDE_MODEL", "claude-opus-5-6"), max_tokens=16000, system=system, messages=[{"role": "user", "content": prompt}],
            output_config={"effort": "medium", "format": {"type": "json_schema", "schema": schema}}, betas=["server-side-fallback-2026-07-01"], fallbacks="default")
        if r.stop_reason != "end_turn": raise RuntimeError(f"Claude stopped with {r.stop_reason}")
        text = ""
        for b in r.content:
            if b.type == "fallback": text = ""  # another model took over, so drop the first one's partial answer
            elif b.type == "text": text += b.text
        return json.loads(text)

    def approval(self, step, channel, text):
        """Ask a person. No answer counts as no. Live, this posts to Slack and stops the run; repeat it with --approve STEP or --reject STEP."""
        if not self.live: self.fetched.append(step); return self.fixtures[step].get("data", {}).get("approved") is True
        if step in self._approved: return True
        if step in self._rejected: return False
        self.slack(step, channel, f'{text}\nRerun with --approve "{step}" or --reject "{step}"')
        self.stop(f'Waiting for a decision on "{step}"')

    def stop(self, reason):
        """End the run early without an error, for example because the work is already done."""
        if self.dump: print(json.dumps({"fetched": self.fetched, "sent": self.sent, "calls": self.calls}))
        else: print(reason, file=sys.stderr)
        raise SystemExit(0)


def main(build_input, run, act):
    folder = Path(sys.argv[0]).resolve().parent.parent
    p = argparse.ArgumentParser(description=f"Automation {folder.name}. Replays recorded data unless --live is given.")
    p.add_argument("--live", action="store_true", help="call real services")
    p.add_argument("--event", help="JSON file with the triggering event, or - for stdin")
    p.add_argument("--approve", action="append", default=[], metavar="STEP", help="approve a step that waits for a person")
    p.add_argument("--reject", action="append", default=[], metavar="STEP", help="reject a step that waits for a person")
    p.add_argument("--run", metavar="FILE", help="run only the decision logic on a JSON input file, or - for stdin")
    p.add_argument("--dump", action="store_true", help=argparse.SUPPRESS)
    p.add_argument("--fixtures", help=argparse.SUPPRESS)
    a = p.parse_args()
    show = lambda o: print(json.dumps(o, indent=2, ensure_ascii=False))
    if a.run: return show(run(json.loads(sys.stdin.read() if a.run == "-" else Path(a.run).read_text(encoding="utf-8"))))
    k = Kit(folder, a.live, a.event, a.approve, a.reject)
    k.dump = a.dump
    if a.fixtures: k.fixtures = json.loads(Path(a.fixtures).read_text(encoding="utf-8"))
    data = build_input(k)
    out = run(data)
    act(k, data, out)
    if a.dump: return print(json.dumps({"cases": [run(c["input"]) for c in k.cases], "input": data, "fetched": k.fetched, "sent": k.sent, "calls": k.calls, "settings": sorted(k.settings)}))
    show(out)
    print(f"\n{'Sent' if a.live else 'Would send'} {len(k.sent)} request(s):", file=sys.stderr)
    for s in k.sent: print(f"  {s['step']}: {s['method']} {s['url']}", file=sys.stderr)
