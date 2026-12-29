"""Lost or stolen device response. See ../README.md."""
import math
import re
import sys
import time
from datetime import datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

GRAPH = "https://graph.microsoft.com/v1.0/deviceManagement/managedDevices"
GRAPH_AUTH, OKTA_AUTH = "bearer:GRAPH_ACCESS_TOKEN", "header:authorization:OKTA_AUTHORIZATION"
LOCKABLE = ("ios", "android", "macos")


def text(v): return "" if v is None else str(v).strip()


def stamp(value):
    """A timezone-aware time, or None."""
    try: t = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError: return None
    return t if t.tzinfo else None


# Collect

def build_input(k):
    body, now = k.event("Loss report webhook"), k.now()
    report = {"reporter": text(body.get("reporter")).lower(), "device": text(body.get("device")), "what": text(body.get("what")).lower(),
              "lastSeen": text(body.get("lastSeen")), "place": text(body.get("place"))[:200]}
    if not (re.fullmatch(r"[a-z0-9._+-]+@[a-z0-9.-]+", report["reporter"]) and report["what"] in ("lost", "stolen") and stamp(report["lastSeen"])):
        k.slack("Flag bad report", k.setting("SECURITY_CHANNEL", "#security"), ":warning: A lost device report was incomplete and was not processed. Contact the sender directly.")
        k.stop("Unusable report")
    graph = k.fetch("List managed devices", "GET", GRAPH, query={"$filter": f"userPrincipalName eq '{report['reporter']}'"}, auth=GRAPH_AUTH, soft=True)
    okta = k.fetch("Find Okta user", "GET", k.setting("OKTA_URL", "https://example.okta.com") + "/api/v1/users/" + report["reporter"].replace("@", "%40").replace("+", "%2B"), auth=OKTA_AUTH, soft=True)
    register = k.sheet_rows("Read data register", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Register")
    entry = next((r for r in register if text(r.get("email")).lower() == report["reporter"]), None)
    devices = [{"id": d["id"], "name": d.get("deviceName") or "", "serial": d.get("serialNumber") or "", "os": d.get("operatingSystem") or "", "model": d.get("model") or "",
                "owner": d.get("managedDeviceOwnerType") or "unknown", "encrypted": d.get("isEncrypted") is True, "compliance": d.get("complianceState") or "unknown",
                "lastSync": d.get("lastSyncDateTime") or ""} for d in graph.get("value") or []]
    return {"now": now, "report": report, "devices": devices, "mdmAnswered": "error" not in graph, "oktaId": okta.get("id"),
            "sensitive": not entry or text(entry.get("dataClass")).lower() == "restricted", "settings": {"holdHours": k.setting("HOLD_HOURS", 24)}}


# Decide

def match(devices, hint):
    """Serial first, then device name, then operating system or model. Exactly one match or nothing."""
    h = hint.lower()
    if not h: return devices[0] if len(devices) == 1 else None
    for test in (lambda d: d["serial"].lower() == h, lambda d: d["name"].lower() == h, lambda d: d["os"].lower() == h or h in d["model"].lower()):
        hits = [d for d in devices if test(d)]
        if hits: return hits[0] if len(hits) == 1 else None
    return None


def run(data):
    report, devices, sensitive = data["report"], data["devices"], data["sensitive"]
    device = match(devices, report["device"])
    hours = math.floor((stamp(data["now"]) - stamp(report["lastSeen"])).total_seconds() / 3600)
    stolen = report["what"] == "stolen"
    why, exposure = [], "low"

    def raise_to(level, reason):
        nonlocal exposure
        why.append(reason)
        if level == "high" or exposure == "low": exposure = level

    if not device: raise_to("high", "the device could not be identified" if data["mdmAnswered"] else "Intune did not answer")
    else:
        if not device["encrypted"]: raise_to("high", "the disk is not reported as encrypted")
        if stolen and sensitive: raise_to("high", "stolen from someone who handles restricted data")
        if stolen: raise_to("medium", "reported stolen")
        if sensitive: raise_to("medium", "the owner handles restricted data")
        if device["compliance"] != "compliant": raise_to("medium", f"compliance state is {device['compliance']}")
        if hours >= 24: raise_to("medium", f"missing for {hours} hours")

    removal = "none" if not device or exposure == "low" else "wipe" if device["owner"] == "company" else "retire"
    hold = 0 if device and (stolen or not device["encrypted"]) else data["settings"]["holdHours"]
    lockable = bool(device) and device["os"].lower() in LOCKABLE
    serial = device["serial"] if device else ""
    label = f"{device['model'] or device['os']} {device['serial']}" if device else "unidentified device"
    title = f"{report['what']} {label} ({report['reporter']})"
    listed = ", ".join(f"{d['name']} {d['serial']}" for d in devices) or "none"
    last = f"Owner type {device['owner']}, last sync {device['lastSync'] or 'unknown'}" if device else f"Enrolled devices for this person: {listed}"
    case = "\n".join([f":iphone: {title}", f"Exposure {exposure}: {'; '.join(why) or 'encrypted, compliant and recently seen'}",
                      f"Last seen {report['lastSeen']} at {report['place'] or 'an unknown place'}", last])
    review = not device["encrypted"] if device else sensitive
    deadline = (stamp(data["now"]) + timedelta(hours=72)).strftime("%Y-%m-%d %H:%M")
    steps = " and ".join(s for s in ["lock the device" if lockable else "", "sign the user out of all sessions" if data["oktaId"] else ""] if s)
    action = "Wipe the whole device" if removal == "wipe" else "Retire it (removes company data only)"
    police = "Please report the theft to the police and send us the reference. " if stolen else ""
    return {"exposure": exposure, "reasons": why, "title": title, "caseText": case, "serial": serial, "removal": removal, "holdHours": hold,
            "lockUrl": f"{GRAPH}/{device['id']}/remoteLock" if lockable else "",
            "removeUrl": "" if removal == "none" else f"{GRAPH}/{device['id']}/{removal}",
            "containQuestion": f"{title}. Exposure {exposure}. Approve containment: {steps or 'nothing can be done automatically, act by hand'}?",
            "removeQuestion": "" if removal == "none" else f"{label} is still missing. {action}? This cannot be undone.",
            "reporterText": f"We have your report about the {report['what']} device ({label}). Security will contact you. {police}You may be signed out of company applications. If you find the device, tell us before you use it.",
            "privacyText": f"{title}: assess whether personal data is at risk. If this is a notifiable breach under GDPR, the authority should be told by {deadline} UTC (72 hours from this report)." if review else ""}


# Act

def jira(k, step, summary, description):
    k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": description}})


def act(k, data, out):
    security = k.setting("SECURITY_CHANNEL", "#security")
    k.slack("Post case", security, out["caseText"])
    k.gmail("Tell reporter", data["report"]["reporter"], "Your lost device report", out["reporterText"])
    jira(k, "Open incident", out["title"], out["caseText"])
    if out["privacyText"]:
        jira(k, "Open privacy task", f"Privacy assessment: {out['title']}", out["privacyText"])
        k.slack("Tell privacy lead", k.setting("PRIVACY_CHANNEL", "#privacy"), out["privacyText"])
    if not k.approval("Ask to contain", security, out["containQuestion"]):
        k.slack("Warn nothing contained", security, f":rotating_light: No decision or refused: nothing was locked or signed out for {out['title']}.")
        return
    if out["lockUrl"]: k.send("Lock device", "POST", out["lockUrl"], auth=GRAPH_AUTH)
    if data["oktaId"]:
        k.send("Revoke sessions", "DELETE", f"{k.setting('OKTA_URL', 'https://example.okta.com')}/api/v1/users/{data['oktaId']}/sessions?oauthTokens=true", auth=OKTA_AUTH)
    if out["removal"] == "none": return
    if k.live: time.sleep(out["holdHours"] * 3600)
    since = stamp(data["report"]["lastSeen"])
    rows = k.sheet_rows("Read found list", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Found")
    serial = out["serial"]
    if any(text(r.get("serial")).upper() == serial.upper() and (at := stamp(text(r.get("foundAt")))) and at >= since for r in rows if r.get("serial")):
        k.slack("Note device recovered", security, f"Device {serial} is on the found list. No data was removed. Unlock it and check it.")
    elif not k.approval("Ask to remove data", security, out["removeQuestion"]):
        k.slack("Note data kept", security, f"No data was removed from {serial}. The incident stays open.")
    else:
        k.send("Remove data", "POST", out["removeUrl"], auth=GRAPH_AUTH)
        k.slack("Confirm removal sent", security, f"Intune accepted the {out['removal']} command for {serial}. It runs when the device next connects.")


if __name__ == "__main__":
    main(build_input, run, act)
