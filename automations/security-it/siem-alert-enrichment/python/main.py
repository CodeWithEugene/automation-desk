"""SIEM alert enrichment and triage. See ../README.md."""
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

CLAIM = ("INSERT INTO siem_alerts (alert_id, received_at, host, srcip, rule_id) VALUES ($1, $2::timestamptz, $3, $4, $5) "
         "ON CONFLICT (alert_id) DO NOTHING RETURNING alert_id")
ASSET = ("SELECT coalesce((SELECT criticality FROM assets WHERE hostname = $1), 'unknown') AS criticality, "
         "coalesce((SELECT owner FROM assets WHERE hostname = $1), '') AS owner")
IDENTITY = "SELECT coalesce((SELECT privileged FROM identities WHERE username = $1), false) AS privileged"
HISTORY = ("SELECT count(*) FILTER (WHERE srcip = $1 AND srcip <> '')::int AS same_source, count(DISTINCT rule_id) FILTER (WHERE host = $2)::int AS host_rules "
           "FROM siem_alerts WHERE received_at > $3::timestamptz - interval '24 hours' AND alert_id <> $4")
ALLOW = "SELECT EXISTS (SELECT 1 FROM siem_allowlist WHERE ip = $1 AND expires_at > $2::timestamptz) AS allowlisted"
SAVE = "UPDATE siem_alerts SET priority = $2, score = $3 WHERE alert_id = $1 RETURNING alert_id"
BASE = {"informational": 0, "low": 10, "medium": 30, "high": 50, "critical": 70}
WEIGHT = {"crown": 20, "high": 10, "unknown": 5}
COLUMNS = ["alertId", "priority", "score", "summary", "reasons", "loggedAt"]


# Collect

def is_inside(ip):
    """Private, loopback, link-local, carrier NAT and multicast addresses are never sent to outside services."""
    if ":" in ip: return ip in ("::1", "::") or bool(re.match(r"f[cd]|fe[89ab]|ff|::ffff:", ip))
    x, y = (int(p) for p in ip.split(".")[:2])
    return (x in (0, 10, 127) or x >= 224 or (x == 172 and 16 <= y < 32) or (x, y) in ((192, 168), (169, 254)) or (x == 100 and 64 <= y < 128))


def normalise(body):
    def text(v): return str(v).strip() if isinstance(v, (str, int)) and not isinstance(v, bool) else ""
    rule = body.get("rule") or {}
    raw = text(body.get("srcip")).lower()
    v4 = bool(re.fullmatch(r"([0-9]{1,3}\.){3}[0-9]{1,3}", raw)) and all(int(x) < 256 for x in raw.split("."))
    ip = raw if v4 or (":" in raw and re.fullmatch(r"[0-9a-f:]+", raw)) else ""
    alert = {"id": text(body.get("id")), "ruleId": text(rule.get("id")), "title": text(rule.get("title"))[:200], "level": text(rule.get("level")).lower(),
             "host": text(body.get("host")).lower(), "user": text(body.get("user")).lower(), "srcip": ip, "isPublic": ip != "" and not is_inside(ip)}
    return bool(alert["id"] and alert["ruleId"] and alert["host"]) and alert["level"] in BASE, alert


def build_input(k):
    body, now = k.event("SIEM alert webhook"), k.now()
    ok, alert = normalise(body)
    if not ok:
        k.slack("Report broken feed", k.setting("SOC_CHANNEL", "#soc"), ":warning: The SIEM sent an alert without id, rule, host or a known level. It was not triaged.")
        k.stop("Unusable alert")
    if not k.sql_write("Claim alert", CLAIM, [alert["id"], now, alert["host"], alert["srcip"], alert["ruleId"]]): k.stop("Already triaged")
    asset = k.sql_rows("Read asset", ASSET, [alert["host"]])[0]
    identity = k.sql_rows("Read identity", IDENTITY, [alert["user"]])[0]
    history = k.sql_rows("Read 24 hour history", HISTORY, [alert["srcip"], alert["host"], now, alert["id"]])[0]
    allow = k.sql_rows("Read allowlist", ALLOW, [alert["srcip"], now])[0]
    vt = abuse = None
    if alert["isPublic"]:
        v = k.fetch("Check VirusTotal", "GET", "https://www.virustotal.com/api/v3/ip_addresses/" + alert["srcip"].replace(":", "%3A"), auth="header:x-apikey:VIRUSTOTAL_API_KEY", soft=True)
        a = k.fetch("Check AbuseIPDB", "GET", "https://api.abuseipdb.com/api/v2/check", query={"ipAddress": alert["srcip"], "maxAgeInDays": "90"}, auth="header:Key:ABUSEIPDB_API_KEY", soft=True)
        stats = ((v.get("data") or {}).get("attributes") or {}).get("last_analysis_stats")
        if stats: vt = {"malicious": stats.get("malicious", 0)}
        found = a.get("data") or {}
        if isinstance(found.get("abuseConfidenceScore"), int):
            abuse = {"score": found["abuseConfidenceScore"], "whitelisted": found.get("isWhitelisted") is True, "usage": found.get("usageType") or ""}
    return {"now": now, "alert": alert, "asset": {"criticality": asset["criticality"], "owner": asset["owner"]}, "privileged": identity["privileged"] is True,
            "history": {"sameSource": history["same_source"], "hostRules": history["host_rules"]}, "allowlisted": allow["allowlisted"] is True, "vt": vt, "abuse": abuse}


# Decide

def run(data):
    alert, asset, history, vt, abuse = data["alert"], data["asset"], data["history"], data["vt"], data["abuse"]
    score, reasons = BASE[alert["level"]], [f"rule level {alert['level']}"]

    def add(points, why):
        nonlocal score
        score += points
        reasons.append(f"+{points} {why}")

    public = alert["isPublic"]
    bad = (abuse is not None and abuse["score"] >= 75) or (vt is not None and vt["malicious"] >= 5)
    doubtful = (abuse is not None and abuse["score"] >= 25) or (vt is not None and vt["malicious"] >= 1)
    verdict = "internal"
    if public: verdict = "malicious" if bad else "suspicious" if doubtful else "no reports" if vt is not None or abuse is not None else "not checked"
    if verdict == "malicious": add(25, "source reported as malicious")
    if verdict == "suspicious": add(10, "source has some reports")
    missing = public and (vt is None or abuse is None)
    if missing: reasons.append("a reputation service did not answer")
    if WEIGHT.get(asset["criticality"]): add(WEIGHT[asset["criticality"]], f"asset criticality {asset['criticality']}")
    if data["privileged"]: add(15, "privileged account")
    if history["sameSource"] >= 5: add(10, f"{history['sameSource']} other alerts from this source in 24 hours")
    if history["hostRules"] >= 3: add(10, f"{history['hostRules']} different rules fired on this host in 24 hours")
    score = min(score, 100)

    priority = "p1" if score >= 80 else "p2" if score >= 55 else "p3" if score >= 30 else "closed"
    if priority == "closed" and missing:
        priority = "p3"
        reasons.append("kept for review because the source could not be checked")
    if data["allowlisted"]:
        if alert["level"] == "critical":
            priority = "p2"
            reasons.append("source is allowlisted, but the rule is critical")
        else:
            priority = "closed"
            reasons.append("source is on the allowlist")

    offer = priority == "p1" and verdict == "malicious" and not data["allowlisted"] and not (abuse and abuse["whitelisted"])
    summary = f"{priority.upper()} {alert['title'] or alert['ruleId']} on {alert['host']}"
    if public:
        usage = f", {abuse['usage']}" if abuse and abuse["usage"] else ""
        first = f"{abuse['score']}/100{usage}" if abuse else "no answer"
        second = f"{vt['malicious']} engines" if vt else "no answer"
        rep = f"AbuseIPDB {first}; VirusTotal {second}"
    else:
        rep = "not a public address"
    evidence = "\n".join([f"{summary} (score {score})", f"Alert {alert['id']}, rule {alert['ruleId']}, user {alert['user'] or 'none'}",
                          f"Source {alert['srcip'] or 'none'}: {verdict}. {rep}", f"Asset: {asset['criticality']}, owner {asset['owner'] or 'unknown'}", f"Why: {'; '.join(reasons)}"])
    page = {"event_action": "trigger", "dedup_key": f"siem|{alert['host']}|{alert['ruleId']}",
            "payload": {"summary": summary, "source": alert["host"], "severity": "critical", "timestamp": data["now"]}} if priority == "p1" else None
    block = {"mode": "block", "configuration": {"target": "ip6" if ":" in alert["srcip"] else "ip", "value": alert["srcip"]}, "notes": f"SIEM alert {alert['id']}"} if offer else None
    return {"alertId": alert["id"], "priority": priority, "score": score, "verdict": verdict, "reasons": reasons, "summary": summary, "evidence": evidence,
            "offerBlock": offer, "ip": alert["srcip"], "page": page, "block": block}


# Act

def act(k, data, out):
    channel, priority = k.setting("SOC_CHANNEL", "#soc"), out["priority"]
    k.sql_write("Save score", SAVE, [out["alertId"], priority, out["score"]])
    if priority in ("p3", "closed"):
        step, tab = ("Queue for review", "Queue") if priority == "p3" else ("Log closed alert", "Closed")
        row = {"alertId": out["alertId"], "priority": priority, "score": out["score"], "summary": out["summary"], "reasons": "; ".join(out["reasons"]), "loggedAt": data["now"]}
        k.sheet_append(step, k.setting("SHEET_ID", "YOUR_SHEET_ID"), tab, COLUMNS, [row])
        return
    if priority == "p1":
        # As in n8n, the credential adds the key last. The recorded request leaves it out.
        body = {**out["page"], "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else out["page"]
        k.send("Page on-call", "POST", "https://events.pagerduty.com/v2/enqueue", body)
    k.send("Open incident ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": out["summary"], "description": out["evidence"]}})
    k.slack("Post evidence", channel, out["evidence"])
    if not out["offerBlock"]: return
    ip = out["ip"]
    if not k.approval("Ask to block address", channel, f"Block {ip} at the edge for all zones? {out['summary']}"):
        k.slack("Note no block", channel, f"No block was placed for {ip}. Declined or not answered in 30 minutes.")
        return
    url = f"https://api.cloudflare.com/client/v4/accounts/{k.setting('CLOUDFLARE_ACCOUNT_ID', 'YOUR_ACCOUNT_ID')}/firewall/access_rules/rules"
    done = k.send("Block at Cloudflare", "POST", url, out["block"], auth="bearer:CLOUDFLARE_API_TOKEN")
    k.slack("Confirm block", channel, f"Blocked {ip}. Remove the rule when the incident closes." if done.get("success") is True else f":warning: The block for {ip} failed. Block it by hand.")


if __name__ == "__main__":
    main(build_input, run, act)
