"""DMARC report analyzer and policy rollout. See ../README.md."""
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

SEEN = "SELECT report_key FROM dmarc_reports WHERE report_key = $1"
HISTORY = ("SELECT count(DISTINCT end_at::date)::int AS days, coalesce(sum(total), 0)::int AS total, coalesce(sum(known_failed), 0)::int AS known_failed "
           "FROM dmarc_reports WHERE domain = $1 AND policy = $2 AND end_at > $3::timestamptz - interval '30 days'")
SOURCES = "SELECT coalesce(json_agg(ip), '[]'::json) AS ips FROM dmarc_sources WHERE domain = $1"
SAVE_SOURCES = ("INSERT INTO dmarc_sources (domain, ip, service, first_seen, last_seen, failed) SELECT $1, ip, service, $3::timestamptz, $3::timestamptz, failed "
                "FROM jsonb_to_recordset($2::jsonb) AS x(ip text, service text, failed int) ON CONFLICT (domain, ip) DO UPDATE SET service = excluded.service, "
                "last_seen = excluded.last_seen, failed = dmarc_sources.failed + excluded.failed RETURNING ip")
SAVE_REPORT = ("INSERT INTO dmarc_reports (report_key, domain, policy, end_at, total, known_failed) VALUES ($1, $2, $3, to_timestamp($4), $5, $6) "
               "ON CONFLICT (report_key) DO NOTHING RETURNING report_key")
DNS = "https://dns.google/resolve"


# Collect

def every(text, tag): return re.findall(rf"<{tag}>([\s\S]*?)</{tag}>", text)


def one(text, tag): return (every(text, tag) or [""])[0].strip()


def number(text): return int(text) if text.isdigit() else 0


def record(r):
    row, auth = one(r, "row"), one(r, "auth_results")
    ev = one(row, "policy_evaluated")
    return {"ip": one(row, "source_ip"), "count": number(one(row, "count")), "dkim": one(ev, "dkim"), "spf": one(ev, "spf"),
            "dkimAuth": [{"domain": one(d, "domain").lower(), "result": one(d, "result")} for d in every(auth, "dkim")],
            "spfDomain": one(one(auth, "spf"), "domain").lower()}


def parse(xml):
    meta, pol = one(xml, "report_metadata"), one(xml, "policy_published")
    span = one(meta, "date_range")
    report = {"org": one(meta, "org_name"), "reportId": one(meta, "report_id"), "domain": one(pol, "domain").lower(),
              "begin": number(one(span, "begin")), "end": number(one(span, "end")),
              "policy": {"p": one(pol, "p") or "none", "pct": number(one(pol, "pct") or "100")}, "records": [record(r) for r in every(xml, "record")]}
    ok = (len(xml) <= 2000000 and "<!DOCTYPE" not in xml and bool(report["org"] and report["reportId"] and report["end"])
          and bool(re.fullmatch(r"[a-z0-9.-]+", report["domain"])) and bool(report["records"])
          and all(re.fullmatch(r"[0-9a-fA-F.:]+", x["ip"]) and x["count"] > 0 for x in report["records"]))
    return ok, report


def build_input(k):
    body, now = k.event("Report webhook"), k.now()
    ok, report = parse(str(body.get("xml") or ""))
    channel = k.setting("EMAIL_CHANNEL", "#email-ops")
    if not ok:
        k.slack("Warn about bad report", channel, ":warning: A DMARC report could not be read and was not counted. Check the mail rule that forwards reports.")
        k.stop("Unreadable report")
    key, domain = f"{report['org']}!{report['reportId']}", report["domain"]
    if k.sql_rows("Look for this report", SEEN, [key]): k.stop("Already counted")
    history = k.sql_rows("Read stage history", HISTORY, [domain, f"{report['policy']['p']}:{report['policy']['pct']}", now])
    history = history[0] if history else {}
    seen = k.sql_rows("Read seen sources", SOURCES, [domain])
    published = k.fetch("Fetch published record", "GET", DNS, query={"name": f"_dmarc.{domain}", "type": "TXT"})
    senders = k.sheet_rows("Read known senders", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Senders")
    failing = [r["ip"] for r in report["records"] if r["dkim"] != "pass" and r["spf"] != "pass" and "." in r["ip"] and ":" not in r["ip"]]
    ptr = {}
    for i, ip in enumerate(list(dict.fromkeys(failing))[:10]):
        answer = k.fetch("Look up reverse DNS", "GET", DNS, item=i, query={"name": ".".join(reversed(ip.split("."))) + ".in-addr.arpa", "type": "PTR"})
        ptr[ip] = re.sub(r"\.$", "", (answer.get("Answer") or [{}])[0].get("data", ""))
    txt = next((d for a in published.get("Answer") or [] if (d := a["data"].replace('"', "")).startswith("v=DMARC1")), None)
    return {"now": now, "key": key, "report": report, "dnsRecord": txt, "ptr": ptr,
            "senders": [{"cidr": r["cidr"], "service": r["service"], "owner": r["owner"]} for r in senders if r.get("cidr")],
            "history": {"days": history.get("days", 0), "total": history.get("total", 0), "knownFailed": history.get("known_failed", 0)},
            "seen": seen[0]["ips"] if seen else [],
            "settings": {"spoofThreshold": k.setting("SPOOF_THRESHOLD", 20), "readyDays": k.setting("READY_DAYS", 14), "readyMessages": k.setting("READY_MESSAGES", 100)}}


# Decide

def ipv4(text):
    parts = text.split(".")
    if len(parts) != 4 or not all(re.fullmatch(r"[0-9]{1,3}", p) and int(p) < 256 for p in parts): return None
    return sum(int(p) << (24 - 8 * i) for i, p in enumerate(parts))


def in_range(ip, cidr):
    base, _, bits = cidr.partition("/")
    a, b = ipv4(ip), ipv4(base)
    if a is None or b is None: return ip == cidr
    shift = 32 - (int(bits) if bits else 32)
    return a >> shift == b >> shift


def next_stage(policy):
    if policy["p"] == "none": return ("quarantine", 10)
    if policy["p"] != "quarantine": return None
    up = next((x for x in (25, 50, 100) if x > policy["pct"]), None)
    return ("quarantine", up) if up else ("reject", 100)


def tags_of(text):
    return {t.split("=")[0].strip(): t[t.find("=") + 1:].strip() for t in (x.strip() for x in text.split(";")) if t}


def line(s):
    host, first = f" ({s['host']})" if s["host"] else "", ", first seen" if s["isNew"] else ""
    return f"- {s['ip']}{host}: {s['failed']} of {s['count']} failed{first}"


def classify(data):
    report = data["report"]
    domain, by_ip = report["domain"], {}
    for r in report["records"]:
        s = by_ip.setdefault(r["ip"], {"count": 0, "failed": 0, "own": False})
        s["count"] += r["count"]
        if r["dkim"] != "pass" and r["spf"] != "pass": s["failed"] += r["count"]
        if any(d["domain"] == domain or d["domain"].endswith("." + domain) for d in r["dkimAuth"]): s["own"] = True
    sources = []
    for ip, s in by_ip.items():
        sender = next((x for x in data["senders"] if in_range(ip, x["cidr"])), None)
        if sender: kind = "broken" if s["failed"] else "aligned"
        elif not s["failed"]: kind = "unlisted"
        else: kind = "forwarded" if s["own"] else "unknown"
        sources.append({"ip": ip, "service": sender["service"] if sender else "", "owner": sender["owner"] if sender else "", "kind": kind,
                        "count": s["count"], "failed": s["failed"], "host": data["ptr"].get(ip, ""), "isNew": ip not in data["seen"]})
    return sorted(sources, key=lambda s: (-s["failed"], s["ip"]))


def run(data):
    report, history, cfg = data["report"], data["history"], data["settings"]
    domain, policy = report["domain"], report["policy"]
    sources = classify(data)
    total_of = lambda kind, field: sum(s[field] for s in sources if not kind or s["kind"] == kind)
    total, failed = total_of(None, "count"), total_of(None, "failed")
    known, unknown = total_of("broken", "failed"), total_of("unknown", "failed")

    broken_text = spoof_text = ""
    if known:
        rows = [f"{line(s)} [{s['service']}, owner {s['owner']}]" for s in sources if s["kind"] == "broken"]
        broken_text = "\n".join([f"{domain}: {known} messages from your own senders fail DMARC. Fix DKIM signing or SPF before tightening.", *rows])
    if unknown >= cfg["spoofThreshold"]:
        head = f":rotating_light: {domain}: {unknown} messages from senders not in your list failed DMARC ({report['org']}, policy {policy['p']})."
        spoof_text = "\n".join([head, *[line(s) for s in sources if s["kind"] == "unknown"][:5]])

    days, volume = history["days"] + 1, history["total"] + total
    tags = tags_of(data["dnsRecord"]) if data["dnsRecord"] else None
    in_sync = bool(tags) and tags.get("p") == policy["p"] and int(tags.get("pct", 100)) == policy["pct"]
    stage = next_stage(policy)
    hold = ""
    if not stage: hold = "already at p=reject"
    elif not in_sync: hold = "the record in DNS differs from the one this report was judged under"
    elif history["knownFailed"] + known > 0: hold = "a known sender failed during this stage"
    elif days < cfg["readyDays"]: hold = f"only {days} of {cfg['readyDays']} days at this stage"
    elif volume < cfg["readyMessages"]: hold = f"only {volume} of {cfg['readyMessages']} messages at this stage"
    proposal = proposal_text = ""
    if not hold:
        rest = "".join(f"; {k}={v}" for k, v in tags.items() if k not in ("v", "p", "pct"))
        proposal = f"v=DMARC1; p={stage[0]}; pct={stage[1]}{rest}"
        proposal_text = (f"{domain} has had {days} days and {volume} messages at p={policy['p']} pct={policy['pct']} with no failure from a known sender. "
                         f"Move to p={stage[0]} pct={stage[1]}?\n\n{proposal}")
    return {"key": data["key"], "domain": domain, "policy": f"{policy['p']}:{policy['pct']}", "end": report["end"], "total": total, "failed": failed,
            "knownFailed": known, "unknownFailed": unknown, "sources": sources, "brokenText": broken_text, "spoofText": spoof_text,
            "hold": hold, "proposal": proposal, "proposalText": proposal_text}


# Act

def act(k, data, out):
    security, domain = k.setting("SECURITY_CHANNEL", "#security"), out["domain"]
    if out["brokenText"]:
        k.send("Open alignment ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
            "summary": f"DMARC: a known sender fails alignment for {domain}", "description": out["brokenText"]}})
        k.slack("Tell email team", k.setting("EMAIL_CHANNEL", "#email-ops"), out["brokenText"])
    if out["spoofText"]: k.slack("Warn security", security, out["spoofText"])
    if out["proposalText"]:
        if k.approval("Ask to tighten", security, out["proposalText"]):
            k.gmail("Send record to DNS owner", k.setting("DNS_OWNER", "dns-admin@example.com"), f"DMARC change for {domain}",
                    f"Please set the TXT record at _dmarc.{domain} to:\n\n{out['proposal']}")
        else:
            k.slack("Note that policy stays", security, f"DMARC policy for {domain} stays as it is.")
    rows = json.dumps([{"ip": s["ip"], "service": s["service"], "failed": s["failed"]} for s in out["sources"]], separators=(",", ":"), ensure_ascii=False)
    k.sql_write("Save sources", SAVE_SOURCES, [domain, rows, data["now"]])
    k.sql_write("Save report", SAVE_REPORT, [out["key"], domain, out["policy"], out["end"], out["total"], out["knownFailed"]])


if __name__ == "__main__":
    main(build_input, run, act)
