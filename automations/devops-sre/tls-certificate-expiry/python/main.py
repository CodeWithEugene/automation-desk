"""Find TLS certificates that will expire, and say why they were not replaced. See ../README.md."""
import json
import os
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

QUERY = '{__name__=~"probe_success|probe_ssl_earliest_cert_expiry|probe_ssl_last_chain_info",job="tls"}'
RANK = {"ok": 0, "watch": 1, "warning": 2, "critical": 3}
ICON = {"ok": ":white_check_mark:", "watch": ":eyes:", "warning": ":warning:", "critical": ":red_circle:"}
HISTORY = ["key", "stage", "cause", "ticket", "since", "notifiedOn"]
ADVICE = {
    "unreachable": "No probe could read a certificate. Check the endpoint, or remove it from the list if it is retired.",
    "wrong name": "The certificate served in {where} is for {names}. Browsers reject it. Install the right certificate.",
    "chain": "The certificate itself is valid until {leafExpires}, but an intermediate in the chain ends first. Install the current chain from the issuer.",
    "not deployed": "A new certificate was issued on {issued} but the old one is still served. Reload or restart the server and check its deploy hook.",
    "manual renewal": "This certificate is renewed by hand. Order the new one now.",
    "renewal failed": "Automatic renewal should have happened by now and no new certificate is in the public logs. Read the ACME client log.",
    "renewal unconfirmed": "The public logs could not be used, so it is unknown whether a new certificate exists. Check the renewal by hand.",
    "split": "Probes see different certificates ({where}). At least one server still has an old one."}


# Collect

def text(v): return "" if v is None else str(v).strip()
def serial(v): return text(v).lower().lstrip("0")
def names(v, by): return [n.strip() for n in text(v).lower().split(by) if n.strip()]


def check_list(rows):
    endpoints, problems = [], []
    for i, r in enumerate(rows):
        host, port = text(r.get("host")).lower(), text(r.get("port")) or "443"
        ident = f"{host}:{port}"
        if not re.fullmatch(r"[a-z0-9-]+(\.[a-z0-9-]+)+", host) or not re.fullmatch(r"[0-9]+", port): problems.append(f"row {i + 2} has no valid host and port")
        elif any(e["id"] == ident for e in endpoints): problems.append(f"{ident} is listed twice")
        else:
            endpoints.append({"id": ident, "host": host, "domain": text(r.get("domain")).lower(), "owner": text(r.get("owner")) or "nobody", "ownerEmail": text(r.get("ownerEmail")),
                              "channel": text(r.get("channel")), "renewal": "manual" if text(r.get("renewal")) == "manual" else "automatic"})
    return endpoints, problems


def read_probes(result):
    """One probe is one endpoint seen from one region. Its three metrics arrive as separate series."""
    probes = {}
    for series in result:
        metric, value = series["metric"], series["value"][1]
        host, port = re.match(r"(?:https?://)?([^/:]+)(?::(\d+))?", metric["instance"]).groups()
        endpoint, region = f"{host.lower()}:{port or 443}", metric.get("region", "default")
        p = probes.setdefault((endpoint, region), {"endpoint": endpoint, "region": region, "up": False, "serial": "", "names": [], "expires": None})
        if metric["__name__"] == "probe_success": p["up"] = float(value) == 1
        elif metric["__name__"] == "probe_ssl_earliest_cert_expiry": p["expires"] = datetime.fromtimestamp(float(value), timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        else: p.update(serial=serial(metric.get("serialnumber")), names=names(metric.get("subjectalternative"), ","))
    return list(probes.values())


def read_log(k, i, domain):
    reply = k.fetch("Fetch issued certificates", "GET", "https://crt.sh/", query={"q": domain, "output": "json", "exclude": "expired", "deduplicate": "Y"}, item=i, soft=True)
    if isinstance(reply, dict):
        try: reply = json.loads(reply.get("data") or "")
        except ValueError: reply = None  # an error page or a failed request
    if not isinstance(reply, list): return {"domain": domain, "ok": False, "certs": []}
    return {"domain": domain, "ok": True, "certs": [{"serial": serial(c["serial_number"]), "names": names(c["name_value"], "\n"), "notBefore": c["not_before"][:19] + "Z", "notAfter": c["not_after"][:19] + "Z"} for c in reply]}


def build_input(k):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    endpoints, problems = check_list(k.sheet_rows("Read endpoints", sheet, "Endpoints"))
    history = [{c: text(r.get(c)) for c in HISTORY} for r in k.sheet_rows("Read earlier alerts", sheet, "Alerts") if r.get("key")]
    served = k.fetch("Read served certificates", "GET", k.setting("PROMETHEUS_URL", "https://prometheus.example.com") + "/api/v1/query", query={"query": QUERY}, auth="header:Authorization:PROMETHEUS_AUTH")
    domains = list(dict.fromkeys(e["domain"] for e in endpoints if e["domain"]))
    return {"now": k.now(), "endpoints": endpoints, "problems": problems, "probes": read_probes(served["data"]["result"]), "logs": [read_log(k, i, d) for i, d in enumerate(domains)], "history": history,
            "settings": {"deployHours": k.setting("DEPLOY_HOURS", 24), "remindDays": k.setting("REMIND_DAYS", 7), "maxNames": k.setting("MAX_NAMES", 20),
                         "platformChannel": k.setting("PLATFORM_CHANNEL", "#platform"), "escalationChannel": k.setting("ESCALATION_CHANNEL", "#platform-leads")}}


# Decide

def days(start, end):
    parse = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00") if "T" in s else s + "T00:00:00+00:00")
    return (parse(end) - parse(start)).total_seconds() / 86400


def covers(certificate, host): return any(n == host or (n.startswith("*.") and host.partition(".")[2] == n[2:]) for n in certificate)


def limits(life, manual):
    """Limits follow the certificate's lifetime. A fixed 30 days is far too late for a yearly purchase and constant noise on a 47-day certificate."""
    if life is None: return 30, 7
    return (min(45, life / 3), min(14, life / 6)) if manual else (min(30, life / 4), min(10, life / 10))


def inspect(e, data):
    now, manual = data["now"], e["renewal"] == "manual"
    served = [p for p in data["probes"] if p["endpoint"] == e["id"] and p["up"] and p["expires"]]
    if not served: return {"stage": "warning", "cause": "unreachable", "daysLeft": None, "expires": None}
    worst = min(served, key=lambda p: p["expires"])
    log = next((l for l in data["logs"] if l["domain"] == e["domain"] and l["ok"]), None)
    issued = [c for c in (log["certs"] if log else []) if covers(c["names"], e["host"])]
    leaf = next((c for c in issued if c["serial"] == worst["serial"]), None)
    left = days(now, worst["expires"])
    warn, critical = limits(days(leaf["notBefore"], leaf["notAfter"]) if leaf else None, manual)
    settled = lambda c: days(c["notBefore"], now) * 24 >= data["settings"]["deployHours"]
    # A renewal repeats a name of the old certificate. A wildcard bought for another service only happens to match.
    fresh = [c for c in issued if settled(c) and set(c["names"]) & set(worst["names"]) and c["notAfter"] > (leaf["notAfter"] if leaf else worst["expires"]) and days(worst["expires"], c["notAfter"]) > 1]
    newer = max(fresh, key=lambda c: c["notBefore"], default=None)
    base = {"daysLeft": int(left // 1), "expires": worst["expires"][:10]}

    wrong = next((p for p in served if p["names"] and not covers(p["names"], e["host"])), None)
    if wrong and left > 0: return {**base, "stage": "critical", "cause": "wrong name", "where": wrong["region"], "names": ", ".join(wrong["names"][:3])}
    if left < warn:
        stage = "critical" if left < critical else "warning"
        if leaf and days(worst["expires"], leaf["notAfter"]) > 1: return {**base, "stage": stage, "cause": "chain", "leafExpires": leaf["notAfter"][:10]}
        if newer: return {**base, "stage": stage, "cause": "not deployed", "issued": newer["notBefore"][:10]}
        return {**base, "stage": stage, "cause": "manual renewal" if manual else "renewal failed" if log else "renewal unconfirmed"}
    serials = {p["serial"] for p in served}
    rolling = any(c["serial"] in serials and not settled(c) for c in issued)  # two certificates side by side are normal while a new one is being rolled out
    if len(serials) > 1 and not rolling: return {**base, "stage": "warning", "cause": "split", "where": ", ".join(f"{p['region']}: {p['expires'][:10]}" for p in served)}
    if newer: return {**base, "stage": "watch", "cause": "not deployed", "issued": newer["notBefore"][:10]}
    return {**base, "stage": "ok", "cause": ""}


def when(f):
    if f["daysLeft"] is None: return "could not be checked"
    if f["daysLeft"] < 0: return f"expired on {f['expires']}"
    return f"expires in {f['daysLeft']} day{'' if f['daysLeft'] == 1 else 's'} ({f['expires']})"


def judge(e, f, last, today, cfg, out, say):
    """Compare one finding with the last alert for the endpoint and add what has to be said and done."""
    stage, rank, before = f["stage"], RANK[f["stage"]], RANK[last["stage"]]
    age = days(last["notifiedOn"], today) if last["notifiedOn"] else 0
    due = rank == before and (stage == "critical" and age >= 1 or stage == "warning" and age >= cfg["remindDays"])
    if rank == before and f["cause"] == last["cause"] and not due: return

    since = last["since"] if before else today
    what = f"is fine again, {when(f)}" if stage == "ok" else when(f)
    advice = "" if stage == "ok" else " " + ADVICE[f["cause"]].format(**f)
    line = f"{ICON[stage]} *{e['id']}* {what}.{advice}"
    say(e["channel"] or cfg["platformChannel"], rank, f["daysLeft"], f"{line} Owner: {e['owner']}.")
    if due: say(cfg["escalationChannel"], rank, f["daysLeft"], f"{line} Open since {since}. Owner: {e['owner']}.")
    if stage == "critical" and before < 3:
        out["pages"].append({"event_action": "trigger", "dedup_key": f"tls-{e['id']}", "payload": {
            "summary": f"TLS certificate {e['id']} {when(f)}", "source": e["id"], "severity": "critical", "component": e["owner"], "class": f["cause"], "custom_details": {"advice": advice.strip()}}})
    if stage != "critical" and before == 3: out["pages"].append({"event_action": "resolve", "dedup_key": f"tls-{e['id']}"})
    new_ticket = rank >= 2 and not last["ticket"]
    if new_ticket: out["tickets"].append({"key": e["id"], "summary": f"TLS certificate {e['id']} {when(f)}", "description": f"{advice.strip()}\nOwner: {e['owner']}"})
    elif last["ticket"]: out["comments"].append({"ticket": last["ticket"], "text": f"{e['id']} {what}.{advice}"})
    if e["renewal"] == "manual" and e["ownerEmail"] and rank > before and rank >= 2:
        out["emails"].append({"to": e["ownerEmail"], "subject": f"Renew the TLS certificate for {e['host']}", "text": f"{e['id']} {when(f)}.{advice}\n\nA ticket tracks this until the new certificate is served."})
    out["rows"].append({"key": e["id"], "stage": stage, "cause": f["cause"], "ticket": "" if stage == "ok" else last["ticket"], "since": since, "notifiedOn": today, "newTicket": new_ticket})


def run(data):
    endpoints, history, cfg, today = data["endpoints"], data["history"], data["settings"], data["now"][:10]
    counts = {"ok": 0, "watch": 0, "warning": 0, "critical": 0}
    out = {"status": "quiet", "message": "", "pages": [], "tickets": [], "comments": [], "posts": [], "emails": [], "rows": [], "counts": counts}
    # Without any probe data every endpoint would look unreachable. That is one monitoring fault, not many certificate faults.
    if not endpoints or not any(p["up"] for p in data["probes"]):
        return {**out, "status": "blocked", "message": "Prometheus returned no successful TLS probe, so no certificate was checked." if endpoints else "The endpoint list is empty, so no certificate was checked."}
    lines = []
    say = lambda channel, rank, left, line: lines.append((channel, rank, left or 0, line))

    latest = {h["key"]: h for h in history}
    for e in endpoints:
        f, last = inspect(e, data), latest.get(e["id"], {"stage": "ok", "cause": "", "ticket": "", "since": today, "notifiedOn": ""})
        if f["cause"] == "unreachable" and last["stage"] == "critical": f["stage"] = "critical"  # losing sight of it is not an improvement
        counts[f["stage"]] += 1
        judge(e, f, last, today, cfg, out, say)

    # Names with a valid certificate that nobody listed. Each one is reported once.
    known = {e["host"] for e in endpoints} | {h["key"].removeprefix("name:") for h in history}
    found = sorted({n for l in data["logs"] if l["ok"] for c in l["certs"] if c["notAfter"] > data["now"] for n in c["names"] if not n.startswith("*.") and n not in known})[:cfg["maxNames"]]
    if found: say(cfg["platformChannel"], 1, 0, f":mag: Certificates exist for names that are not in the list: {', '.join(found)}. Add them, or find out who requested them.")
    out["rows"] += [{"key": f"name:{n}", "stage": "listed", "cause": "", "ticket": "", "since": today, "notifiedOn": today, "newTicket": False} for n in found]
    for p in data["problems"]: say(cfg["platformChannel"], 1, 1, f":pencil2: Endpoint list: {p}")

    lines.sort(key=lambda l: (-l[1], l[2]))
    out["posts"] = [{"channel": c, "text": "\n".join(["*TLS certificates*", *(l[3] for l in lines if l[0] == c)])} for c in dict.fromkeys(l[0] for l in lines)]
    failed = [l["domain"] for l in data["logs"] if not l["ok"]]
    out["status"] = "changes" if lines else "quiet"
    out["message"] = (f"{len(endpoints)} endpoint(s): {counts['critical']} critical, {counts['warning']} warning, {counts['watch']} to watch, {counts['ok']} fine."
                      + (f" No public log data for {', '.join(failed)}." if failed else ""))
    return out


# Act

def jira(k, step, path, body):
    return k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue" + path, body, auth="basic:JIRA_EMAIL:JIRA_API_TOKEN")


def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    k.sheet_append("Log run", sheet, "Runs", ["ranAt", "status", "summary"], [{"ranAt": data["now"], "status": out["status"], "summary": out["message"]}])
    if out["status"] == "blocked": k.slack("Report blind spot", data["settings"]["platformChannel"], f":warning: TLS check did not run. {out['message']}")
    for page in out["pages"]:
        k.send("Page or resolve", "POST", "https://events.pagerduty.com/v2/enqueue", {**page, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else page)
    for post in out["posts"]: k.slack("Post to owners", post["channel"], post["text"])
    for mail in out["emails"]: k.gmail("Email buyer", mail["to"], mail["subject"], mail["text"])
    created = [jira(k, "Open ticket", "", {"fields": {"project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                                                      "summary": t["summary"], "description": t["description"]}})["key"] for t in out["tickets"]]
    for c in out["comments"]: jira(k, "Comment on ticket", f"/{c['ticket']}/comment", {"body": c["text"]})
    rows = [{**r, "ticket": created.pop(0) if r["newTicket"] else r["ticket"]} for r in out["rows"]]
    k.sheet_append("Save alert state", sheet, "Alerts", HISTORY, rows)  # last, so that people were told first


if __name__ == "__main__":
    main(build_input, run, act)
