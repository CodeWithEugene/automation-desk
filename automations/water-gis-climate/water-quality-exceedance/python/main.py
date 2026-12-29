"""Judge lab water results against limits, open incidents and draft notices. See ../README.md."""
import math
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

RESULT_COLUMNS = ["reportId", "pointId", "parameter", "value", "unit", "status", "sampledAt", "loggedAt"]
INCIDENT_COLUMNS = ["incidentId", "pointId", "parameter", "status", "openedAt", "detail"]
REPORT_COLUMNS = ["reportId", "severity", "loggedAt"]
SEVERITY = {"microbial": 0, "acute": 0, "health": 1, "operational": 2}
NAMES = ["urgent", "health", "operational", "clean"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def on_call(k): return k.setting("ON_CALL_CHANNEL", "#water-oncall")
def quality(k): return k.setting("QUALITY_CHANNEL", "#water-quality")
def operations(k): return k.setting("OPS_CHANNEL", "#water-ops")
def lab(k): return k.setting("LAB_EMAIL", "lab@example.com")
def low(t): return str(t if t is not None else "").strip().lower().replace("µ", "u").replace("μ", "u")
def when(t): return datetime.fromisoformat(t.replace("Z", "+00:00"))
def number(v): return None if v in ("", None) else float(v)


# Collect

def build_input(k):
    b, book = k.event("Lab report arrives"), sheet(k)
    limits = [{"parameter": r["parameter"], "aliases": [a.strip() for a in str(r.get("aliases") or "").split(";") if a.strip()], "unit": r["unit"],
               "max": number(r.get("max")), "min": number(r.get("min")), "severity": r["severity"], "group": r.get("group") or None,
               "maxAgeHours": number(r.get("maxAgeHours")) or 0} for r in k.sheet_rows("Read limits", book, "Limits") if r.get("parameter")]
    point = next((p for p in k.sheet_rows("Read sampling points", book, "Points") if p["pointId"] == b["pointId"]), None)
    past = [r for r in k.sheet_rows("Read past results", book, "Results") if r.get("reportId")]
    latest = {i["incidentId"]: i for i in k.sheet_rows("Read incidents", book, "Incidents") if i.get("incidentId")}
    incidents = [{"incidentId": i["incidentId"], "parameter": i["parameter"], "openedAt": i.get("openedAt")} for i in latest.values() if i["pointId"] == b["pointId"] and i["status"] == "open"]
    results = [{"parameter": r["parameter"], "value": r["value"] if isinstance(r.get("value"), (int, float)) and not isinstance(r.get("value"), bool) else None,
                "unit": r.get("unit"), "below": r.get("below") is True} for r in b["results"]]
    return {"now": k.now(), "report": {"id": b["reportId"], "pointId": b["pointId"], "sampledAt": b["sampledAt"], "receivedAt": b["receivedAt"], "results": results},
            "point": {key: point.get(key) for key in ("name", "type", "contactEmail")} if point else None, "limits": limits,
            "history": [{key: r[key] for key in ("parameter", "status", "sampledAt")} for r in past if r["pointId"] == b["pointId"]], "incidents": incidents,
            "settings": {"processed": any(r["reportId"] == b["reportId"] for r in past), "urgentResampleHours": k.setting("URGENT_RESAMPLE_HOURS", 24),
                         "resampleHours": k.setting("RESAMPLE_HOURS", 168), "cleanToClose": k.setting("CLEAN_TO_CLOSE", 2)}}


# Decide

def show(v): return num(v) if isinstance(v, (int, float)) else str(v)


def convert(value, source, target):
    """The value in the limit's unit, or None when the units cannot be compared."""
    a, b = low(source), low(target)
    if a == b: return value
    if a == "ug/l" and b == "mg/l": return value / 1000
    if a == "mg/l" and b == "ug/l": return value * 1000
    return None


def judge(r, limit, age):
    """(parameter, status, value, unit, text) for one result."""
    if not limit: return r["parameter"], "unknown", r["value"], r["unit"], f"{r['parameter']}: no limit is configured"
    name, value = limit["parameter"], r["value"]
    if value is None or value < 0: return name, "invalid", value, r["unit"], f"{name}: the value is missing or negative"
    value = convert(value, r["unit"], limit["unit"])
    if value is None: return name, "unit", r["value"], r["unit"], f"{name}: unit {r['unit']} cannot be compared with {limit['unit']}"
    unit, high, floor = limit["unit"], limit["max"], limit["min"]
    shown = f"{name}: {'<' if r['below'] else ''}{num(value)} {unit}"
    too_old = limit["maxAgeHours"] > 0 and age > limit["maxAgeHours"]
    stale = f"{shown}, analysed {math.floor(age)} hours after sampling; a clean result this old does not count"
    if r["below"]:
        # A non-detect only clears a sample if the method could have seen the limit.
        if high is not None and value > high: return name, "inconclusive", value, unit, f"{shown}, but the detection limit is above the limit of {num(high)}"
    else:
        over, under = high is not None and value > high, floor is not None and value < floor
        if over or under:
            # A detection in an old sample is still a warning. Only a clean result expires.
            odd = ". Check the units with the lab" if over and high > 0 and value > high * 1000 else ""
            return name, "exceed", value, unit, f"{shown} is {f'above the limit of {num(high)}' if over else f'below the minimum of {num(floor)}'}{odd}"
    return (name, "stale", value, unit, stale) if too_old else (name, "ok", value, unit, shown)


def assess(data):
    """Every result, then the substances whose ratios add up."""
    report, limits = data["report"], data["limits"]
    age = (when(report["receivedAt"]) - when(report["sampledAt"])).total_seconds() / 3600
    findings, groups = [], {}
    for r in report["results"]:
        limit = next((x for x in limits if any(low(a) == low(r["parameter"]) for a in [x["parameter"], *x["aliases"]])), None)
        name, status, value, unit, text = judge(r, limit, age)
        findings.append({"parameter": name, "status": status, "severity": limit["severity"] if limit else None, "value": value, "unit": unit, "text": text})
        if limit and limit["group"] and not r["below"] and status in ("ok", "exceed", "stale"): groups.setdefault(limit["group"], []).append((limit, value))
    for group, members in groups.items():
        if len(members) < 2 or not all(v <= m["max"] for m, v in members): continue
        total = sum(v / m["max"] for m, v in members)
        if total > 1:
            worst = min(SEVERITY[m["severity"]] for m, _ in members)
            findings.append({"parameter": group, "status": "exceed", "severity": "acute" if worst == 0 else NAMES[worst], "value": rnd(total, 2), "unit": "ratio",
                             "text": f"{group}: the ratios to the limits add to {num(rnd(total, 2))}, above 1"})
    return findings


def closures(data, findings):
    """An incident closes only after enough clean samples in a row, this one included."""
    report, need = data["report"], data["settings"]["cleanToClose"] - 1
    out = []
    for i in data["incidents"]:
        mine = [f for f in findings if f["parameter"] == i["parameter"]]
        if not mine or any(f["status"] != "ok" for f in mine): continue
        earlier = sorted((h for h in data["history"] if h["parameter"] == i["parameter"] and when(i["openedAt"]) < when(h["sampledAt"]) < when(report["sampledAt"])),
                         key=lambda h: when(h["sampledAt"]), reverse=True)[:need]
        if len(earlier) == need and all(h["status"] == "ok" for h in earlier): out.append({"incidentId": i["incidentId"], "pointId": report["pointId"], "parameter": i["parameter"]})
    return out


def run(data):
    now, report, point, cfg = data["now"], data["report"], data["point"], data["settings"]
    if cfg["processed"]:
        return {"severity": "clean", "route": 3, "findings": [], "rows": [], "toOpen": [], "repeats": [], "toClose": [], "questions": [], "advisory": None,
                "duplicate": True, "summary": f"Report {report['id']} was already processed."}
    findings = assess(data)
    questions = [] if point else [f"Sampling point {report['pointId']} is not in the register"]
    questions += [f["text"] for f in findings if f["status"] in ("unknown", "unit", "invalid", "stale", "inconclusive")]
    exceeded = [f for f in findings if f["status"] == "exceed"]
    route = min((SEVERITY[f["severity"]] for f in exceeded), default=3)
    where = point["name"] if point else report["pointId"]

    to_open, repeats = [], []
    for f in exceeded:
        found = next((i for i in data["incidents"] if i["parameter"] == f["parameter"]), None)
        if found:
            repeats.append({"incidentId": found["incidentId"], "parameter": f["parameter"], "text": f["text"]})
            continue
        hours = cfg["urgentResampleHours"] if SEVERITY[f["severity"]] == 0 else cfg["resampleHours"]
        due = (when(now).astimezone(timezone.utc) + timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
        to_open.append({"incidentId": f"{report['pointId']}:{f['parameter']}:{report['id']}", "pointId": report["pointId"], "parameter": f["parameter"], "severity": f["severity"], "dueAt": due, "detail": f["text"]})

    # A notice to the public is drafted only for water people drink, never for a raw source.
    urgent = [f["parameter"] for f in exceeded if SEVERITY[f["severity"]] == 0]
    advisory = (f"Water advisory for {where}: a test on {report['sampledAt'][:10]} found a problem ({', '.join(urgent)}). Until we confirm it is safe, do not drink this water or use it for infant feed. "
                "Boiling does not remove nitrate. We will send an update after resampling.") if urgent and point and point["type"] != "source" else None
    rows = [{"reportId": report["id"], "pointId": report["pointId"], "parameter": f["parameter"], "value": f["value"], "unit": f["unit"], "status": f["status"], "sampledAt": report["sampledAt"], "loggedAt": now}
            for f in findings if f["unit"] != "ratio"]
    lines = [f"{where}, report {report['id']}: {NAMES[route]}", *[f"• {f['text']}" for f in exceeded]]
    if repeats: lines.append(f"Already open: {', '.join(r['parameter'] for r in repeats)}")
    return {"severity": NAMES[route], "route": route, "duplicate": False, "findings": findings, "rows": rows, "toOpen": to_open, "repeats": repeats,
            "toClose": closures(data, findings), "questions": questions, "advisory": advisory, "summary": "\n".join(lines)}


# Act

def text_message(k, step, body):
    account = k.setting("TWILIO_ACCOUNT_SID", "YOUR_ACCOUNT_SID")
    k.send(step, "POST", f"https://api.twilio.com/2010-04-01/Accounts/{account}/Messages.json", auth="basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN",
           headers={"content-type": "application/x-www-form-urlencoded"}, body={"From": k.setting("SMS_FROM", "+15550100000"), "To": k.setting("ON_CALL_PHONE", "+15550100009"), "Body": body})


def alert(k, data, out):
    summary, point = out["summary"], data["point"]
    if out["route"] == 0:
        k.slack("Page on-call channel", on_call(k), f":rotating_light: {summary}")
        text_message(k, "Text the on-call engineer", summary)
    elif out["route"] == 1:
        k.slack("Tell water quality", quality(k), summary)
        k.gmail("Email the supply owner", (point or {}).get("contactEmail") or lab(k), f"Result above limit: {data['report']['id']}", summary)
    elif out["route"] == 2: k.slack("Note for operations", operations(k), summary)


def follow_up(k, data, out):
    for i in out["toOpen"]:
        k.sheet_append("Open incident", sheet(k), "Incidents", INCIDENT_COLUMNS, [{"incidentId": i["incidentId"], "pointId": i["pointId"], "parameter": i["parameter"], "status": "open",
                                                                                   "openedAt": data["report"]["sampledAt"], "detail": i["detail"]}])
        k.send("Order a resample", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
            "summary": f"Resample {i['parameter']} at {i['pointId']} by {i['dueAt'][:16]}Z", "description": i["detail"]}})
    if out["questions"]:
        listed = "\n".join(out["questions"])
        k.gmail("Ask the lab", lab(k), f"Questions on report {data['report']['id']}", f"Please check:\n{listed}")


def act(k, data, out):
    if out["duplicate"]: return k.slack("Note repeat delivery", operations(k), out["summary"])
    k.sheet_append("Save results", sheet(k), "Results", RESULT_COLUMNS, out["rows"])
    alert(k, data, out)
    follow_up(k, data, out)
    if out["advisory"]:
        people = k.setting("ADVISORY_LIST", "notices@example.com")
        if k.approval("Ask to publish notice", on_call(k), f"Send this notice to {people}?\n\n{out['advisory']}"):
            k.gmail("Send the notice", people, "Water advisory", out["advisory"])
        else: k.slack("Record notice held", on_call(k), f"The notice for report {data['report']['id']} was not sent. Record why.")
    if out["toClose"]:
        listed = "\n".join(f"{c['parameter']} at {c['pointId']}" for c in out["toClose"])
        if k.approval("Ask to close", quality(k), f"Clean samples in a row. Close these incidents?\n{listed}"):
            for c in out["toClose"]:
                k.sheet_append("Close incident", sheet(k), "Incidents", INCIDENT_COLUMNS, [{**c, "status": "closed", "detail": f"closed after report {data['report']['id']}"}])
    return k.sheet_append("Log report", sheet(k), "Reports", REPORT_COLUMNS, [{"reportId": data["report"]["id"], "severity": out["severity"], "loggedAt": data["now"]}])


if __name__ == "__main__":
    main(build_input, run, act)
