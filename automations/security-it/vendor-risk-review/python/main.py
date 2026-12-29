"""Vendor security risk review. See ../README.md."""
import math
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

FIELDS = ["vendor", "domain", "kevName", "contact", "owner", "dataClass", "access", "criticality", "assurance", "periodEnd", "bridgeTo", "exceptions", "dpa", "mfa", "encryption", "incidentPlan"]
COLUMNS = ["vendor", "status", "tier", "residual", "detail", "at"]
DONE = ("reviewed", "accepted", "rejected")
KEV = "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json"


def text(v): return "" if v is None else str(v).strip()


# Collect

def probeable(domain):
    """Only public host names are probed: the register must not point the program at internal services."""
    return bool(re.fullmatch(r"([a-z0-9-]+\.)+[a-z]{2,}", domain)) and not re.search(r"\.(local|internal|lan|home|corp)$", domain)


def dmarc_state(answer):
    if "error" in answer: return "unknown"
    record = next((d for a in answer.get("Answer") or [] if (d := str(a["data"]).replace('"', "")).startswith("v=DMARC1")), "")
    return "enforced" if re.search(r"(^|;)\s*p\s*=\s*(quarantine|reject)", record) else "weak"


def build_input(k):
    sheet, now = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.now()
    register = k.sheet_rows("Read vendor register", sheet, "Vendors")
    reviews = k.sheet_rows("Read review log", sheet, "Reviews")
    catalog = k.fetch("Fetch exploited list", "GET", KEV, soft=True)
    vendors = [{f: text(r.get(f)) for f in FIELDS} for r in register]
    vendors = [v for v in vendors if v["vendor"] and probeable(v["domain"])]
    if not vendors: k.stop("No vendors")
    for i, v in enumerate(vendors):
        answer = k.fetch("Check DMARC record", "GET", "https://dns.google/resolve", query={"name": f"_dmarc.{v['domain']}", "type": "TXT"}, item=i, soft=True)
        page = k.fetch("Check security contact", "GET", f"https://{v['domain']}/.well-known/security.txt", item=i, soft=True)
        v["dmarc"] = dmarc_state(answer)
        v["securityTxt"] = bool(re.search(r"^contact:", str(page.get("data") or ""), re.I | re.M))
    wanted = {v["kevName"].lower() for v in vendors if v["kevName"]}
    listed = catalog.get("vulnerabilities")
    kev = None if listed is None else [{"vendor": x["vendorProject"].lower(), "cve": x["cveID"], "added": x["dateAdded"]} for x in listed if str(x["vendorProject"]).lower() in wanted]
    log = [{f: str(r.get(f)) for f in ("vendor", "status", "at")} for r in reviews if r.get("vendor")]
    return {"now": now, "vendors": vendors, "kev": kev, "log": log}


# Decide

def stamp(value):
    try: t = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError: return None
    return t if t.tzinfo else t.replace(tzinfo=timezone.utc)


def age(value, now):
    t = stamp(value)
    return None if t is None else math.floor((stamp(now) - t).total_seconds() / 86400)


def yes(v): return v.lower() == "yes"


def tier_of(v):
    """Inherent risk: what the vendor can touch, before looking at any of its controls."""
    data, access, crit = v["dataClass"].lower(), v["access"].lower(), v["criticality"].lower()
    sensitive, deep = data in ("personal", "restricted"), access in ("production", "admin")
    if (sensitive and deep) or crit == "critical": return 1
    if sensitive or deep or crit == "high": return 2
    return 3 if data == "internal" or access == "limited" else 4


def gaps_of(v, tier, now):
    gaps = []
    if tier <= 2:
        old, bridge = age(v["periodEnd"], now), age(v["bridgeTo"], now)
        if not v["assurance"] or old is None: gaps.append("a SOC 2 Type II or ISO 27001 report")
        elif old > 365 and not (bridge is not None and bridge <= 90): gaps.append("a current assurance report or bridge letter")
    if v["dataClass"].lower() == "personal" and not yes(v["dpa"]): gaps.append("a signed data processing agreement")
    if not yes(v["mfa"]): gaps.append("confirmation that staff access uses multi-factor authentication")
    if not yes(v["encryption"]): gaps.append("confirmation of encryption at rest and in transit")
    if tier == 1 and not yes(v["incidentPlan"]): gaps.append("your incident notification procedure")
    return gaps


def count_of(value):
    try: return float(value or 0)
    except ValueError: return 0.0


def run(data):
    now, kev = data["now"], data["kev"]
    actions, waiting, counts = [], [], {"request": 0, "chase": 0, "accept": 0, "clear": 0}
    for v in data["vendors"]:
        tier = tier_of(v)
        if tier == 4: continue
        history = [r for r in data["log"] if r["vendor"] == v["vendor"]]
        at = max((i for i, r in enumerate(history) if r["status"] in DONE), default=None)
        done = None if at is None else history[at]
        since = history[0 if at is None else at + 1:]
        asked = next((r for r in since if r["status"] == "requested"), None)
        mine = [x for x in kev or [] if x["vendor"] == v["kevName"].lower()]
        fresh = [x for x in mine if stamp(x["added"]) > stamp(done["at"])] if done else []
        cadence = 730 if tier == 3 else 365
        if done and age(done["at"], now) < cadence and not fresh and not asked: continue

        gaps, findings = gaps_of(v, tier, now), []
        points = len(gaps) * 2
        number = count_of(v["exceptions"])
        if number > 0:
            points += 2
            findings.append(f"{number:g} exception(s) in the assurance report")
        recent = [x for x in mine if age(x["added"], now) <= 365]
        if recent:
            points += 2
            findings.append(f"{len(recent)} known exploited vulnerabilities in 12 months, latest {max(x['cve'] for x in recent)}")
        if v["dmarc"] == "weak":
            points += 1
            findings.append("DMARC is not enforced")
        if not v["securityTxt"]:
            points += 1
            findings.append("no security.txt contact")
        if kev is None: findings.append("the exploited vulnerability list could not be read")
        residual = "high" if points >= (4 if tier == 1 else 6) else "medium" if points >= 2 else "low"

        if gaps:
            if not asked: action = "request"
            elif age(asked["at"], now) >= 30 and not any(r["status"] == "chased" for r in since): action = "chase"
            else:
                waiting.append(f"{v['vendor']}: waiting for evidence since {asked['at'][:10]}")
                continue
        else:
            action = "accept" if residual == "high" else "clear"
        counts[action] += 1

        detail = "; ".join([f"missing {g}" for g in gaps] + findings) or "no gaps or findings"
        head = f"{v['vendor']} (tier {tier}, residual {residual}, owner {v['owner'] or 'unknown'})"
        wanted = "\n".join(f"- {g}" for g in gaps)
        period = "two yearly" if tier == 3 else "annual"
        email = f"Hello,\n\nAs part of our {period} security review of {v['vendor']}, please send us:\n{wanted}\n\nA reply within 30 days is appreciated.\n\nThank you."
        question = subject = body = ""
        if action == "request":
            question = f"{head} is missing evidence. Send this to {v['contact'] or 'nobody: add a contact'}?\n\n{email}"
            subject, body = f"Security review: evidence needed from {v['vendor']}", email
        elif action == "chase":
            subject, body = f"Vendor has not sent evidence: {v['vendor']}", f"{head} has not answered since {asked['at'][:10]}. Still open: {detail}."
        elif action == "accept":
            question = f"{head} has no missing evidence but stays high risk: {detail}. Accept the risk for a year?"
            subject, body = f"Reduce risk from {v['vendor']}", f"{head} was not accepted. Findings: {detail}."
        actions.append({"action": action, "vendor": v["vendor"], "contact": v["contact"], "tier": tier, "residual": residual, "detail": detail,
                        "question": question, "subject": subject, "text": body})
    summary = ""
    if actions or waiting:
        head = f"Vendor reviews: {counts['request']} need evidence, {counts['chase']} to chase, {counts['accept']} need a risk decision, {counts['clear']} clean."
        summary = "\n".join([head, *[f"- {w}" for w in waiting]])
    return {"actions": actions, "summary": summary}


# Act

def act(k, data, out):
    sheet, channel = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("RISK_CHANNEL", "#vendor-risk")

    def log(step, a, status):
        k.sheet_append(step, sheet, "Reviews", COLUMNS, [{"vendor": a["vendor"], "status": status, "tier": a["tier"], "residual": a["residual"], "detail": a["detail"], "at": data["now"]}])

    def task(step, a):
        k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": a["subject"], "description": a["text"]}})

    if out["summary"]: k.slack("Post weekly summary", channel, out["summary"])
    for a in out["actions"]:
        if a["action"] == "request":
            if k.approval("Ask owner to send request", channel, a["question"]):
                k.gmail("Email vendor", a["contact"], a["subject"], a["text"])
                log("Log request", a, "requested")
            else: log("Log request not sent", a, "held")
        elif a["action"] == "chase":
            task("Open chase task", a)
            log("Log chase", a, "chased")
        elif a["action"] == "accept":
            if k.approval("Ask security to accept", channel, a["question"]): log("Log acceptance", a, "accepted")
            else:
                task("Open remediation task", a)
                log("Log rejection", a, "rejected")
        else: log("Log clean review", a, "reviewed")


if __name__ == "__main__":
    main(build_input, run, act)
