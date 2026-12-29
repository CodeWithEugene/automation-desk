"""Run a quarterly access review as a daily campaign with decisions, removals and evidence. See ../README.md."""
import re
import sys
from datetime import datetime, timedelta
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

ITEM_COLUMNS = ["campaign", "itemId", "app", "appId", "userId", "username", "role", "flags", "suggestion", "reviewer", "decision", "decidedBy"]
EVENT_COLUMNS = ["campaign", "event", "itemId", "at"]
AUTH = "header:Authorization:OKTA_AUTH_HEADER"


def okta(k): return k.setting("OKTA_URL", "https://example.okta.com")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def parse(t): return datetime.fromisoformat(t.replace("Z", "+00:00"))


# Collect

def build_input(k):
    now = k.now()
    cfg = {"serviceAccounts": k.setting("SERVICE_ACCOUNTS", ["ci-bot@example.com"]), "conflicts": k.setting("CONFLICTS", [["0oaPAYROLL", "0oaBANK"]]),
           "unusedDays": k.setting("UNUSED_DAYS", 90), "remindDay": k.setting("REMIND_DAY", 7), "escalateDay": k.setting("ESCALATE_DAY", 14),
           "closeDay": k.setting("CLOSE_DAY", 21), "auditor": k.setting("AUDITOR", "compliance@example.com")}
    since = (parse(now) - timedelta(days=cfg["unusedDays"])).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    read = lambda step, tab, field: [r for r in k.sheet_rows(step, sheet(k), tab) if r.get(field)]
    events = read("Read events", "Events", "event")
    items = read("Read items", "Items", "itemId")
    roster = read("Read roster", "Roster", "email")
    apps = [{n: a.get(n) for n in ("app", "appId", "reviewer", "backup")} for a in read("Read apps", "Apps", "appId")]
    accounts, last_use, truncated = [], [], []
    for i, app in enumerate(apps):
        app_id = quote(app["appId"], safe="")
        users = k.fetch("List app accounts", "GET", f"{okta(k)}/api/v1/apps/{app_id}/users", query={"limit": "500"}, auth=AUTH, item=i)
        users = users["body"] if isinstance(users, dict) else users
        if not isinstance(users, list) or len(users) >= 500: raise SystemExit("An app user list is missing or cut off, so nothing can be concluded")
        logs = k.fetch("List sign-ins", "GET", f"{okta(k)}/api/v1/logs", auth=AUTH, item=i,
                       query={"filter": f'eventType eq "user.authentication.sso" and target.id eq "{app["appId"]}"', "since": since, "limit": "1000"})
        logs = logs["body"] if isinstance(logs, dict) else logs
        accounts += [{"appId": app["appId"], "userId": u["id"], "username": (u.get("credentials") or {}).get("userName") or u["id"],
                      "role": (u.get("profile") or {}).get("role"), "created": u["created"]} for u in users]
        last_use += [{"appId": app["appId"], "userId": user} for user in dict.fromkeys(e["actor"]["id"] for e in logs)]
        if len(logs) >= 1000: truncated.append(app["appId"])
    return {"now": now, "apps": apps, "accounts": accounts, "lastUse": last_use, "truncated": truncated,
            "roster": [{"email": p["email"], "status": p.get("status")} for p in roster],
            "items": [{**{n: r.get(n) for n in ("campaign", "itemId", "app", "appId", "userId", "username")}, "decision": r.get("decision") or "", "decidedBy": r.get("decidedBy") or ""} for r in items],
            "events": [{"campaign": e.get("campaign"), "event": e["event"], "itemId": e.get("itemId") or "", "at": e.get("at")} for e in events], "settings": cfg}


# Decide

def review(data, campaign):
    """Every account becomes one line with what is known about it and a suggested decision."""
    now, apps, cfg = parse(data["now"]), data["apps"], data["settings"]
    people = {p["email"].lower(): p for p in data["roster"]}
    service = [s.lower() for s in cfg["serviceAccounts"]]
    used = {(u["appId"], u["userId"]) for u in data["lastUse"]}
    holds = {(a["appId"], a["username"].lower()) for a in data["accounts"]}
    lines = []
    for a in data["accounts"]:
        app = next(x for x in apps if x["appId"] == a["appId"])
        user, flags, role = a["username"].lower(), [], a["role"] or ""
        person = people.get(user)
        if user in service: flags.append("service account")
        elif not person: flags.append("no HR record")
        elif person["status"] != "active": flags.append("has left")
        if re.search("admin|owner", role, re.I): flags.append("privileged role")
        if now - parse(a["created"]) > timedelta(days=cfg["unusedDays"]) and (a["appId"], a["userId"]) not in used:
            flags.append("usage unknown" if a["appId"] in data["truncated"] else f"no sign-in for {cfg['unusedDays']} days")
        for x, y in cfg["conflicts"]:
            other = y if a["appId"] == x else x if a["appId"] == y else None
            if other and (other, user) in holds: flags.append(f"also has {next((p['app'] for p in apps if p['appId'] == other), other)}")
        gone = "has left" in flags or "no HR record" in flags or any(f.startswith("no sign-in") for f in flags)
        suggestion = "revoke" if gone else "check" if flags else "keep"
        # Nobody reviews their own access.
        reviewer = app["backup"].lower() if app["reviewer"].lower() == user else app["reviewer"].lower()
        lines.append({"campaign": campaign, "itemId": f"{campaign}:{a['appId']}:{a['userId']}", "app": app["app"], "appId": a["appId"], "userId": a["userId"], "username": user,
                      "role": role, "flags": ", ".join(flags), "suggestion": suggestion, "reviewer": reviewer, "decision": "", "decidedBy": ""})
    return sorted(lines, key=lambda i: i["itemId"])


def line(i):
    role = f" ({i['role']})" if i.get("role") else ""
    flags = f". {i['flags']}" if i.get("flags") else ""
    return f"- {i['username']} in {i['app']}{role}: suggested {i.get('suggestion') or 'check'}{flags} [{i['itemId']}]"


def pending_line(i):
    """Stored items carry no suggestion, so the chaser names only the account."""
    return f"- {i['username']} in {i['app']} [{i['itemId']}]"


def per_person(items, address, subject, intro, describe):
    groups = {}
    for i in items: groups.setdefault(address(i), []).append(i)
    return [{"to": to, "subject": subject, "text": "\n".join([intro, *map(describe, found)])} for to, found in sorted(groups.items())]


def run(data):
    now, cfg, events = data["now"], data["settings"], data["events"]
    out = {"phase": "idle", "campaign": None, "day": 0, "newItems": [], "emails": [], "revocations": [], "events": [], "leavers": "", "summary": ""}
    closed = {e["campaign"] for e in events if e["event"] == "closed"}
    opened = [e for e in events if e["event"] == "opened" and e["campaign"] not in closed]

    def stamp(campaign, event, item=""): return {"campaign": campaign, "event": event, "itemId": item, "at": now}

    if not opened:
        campaign = f"{now[:4]}-Q{(int(now[5:7]) - 1) // 3 + 1}"
        out["campaign"] = campaign
        if campaign in closed: return {**out, "summary": f"{campaign} is already closed."}
        lines = review(data, campaign)
        leavers = [i for i in lines if "has left" in i["flags"]]
        return {**out, "phase": "open", "newItems": lines,
                "emails": per_person(lines, lambda i: i["reviewer"], f"Access review {campaign}", f"Set decision (keep or revoke) and decidedBy (your address) in the Items tab within {cfg['remindDay']} days.", line),
                "leavers": "\n".join(["People who have left still hold access:", *map(line, leavers)]) if leavers else "",
                "events": [stamp(campaign, "opened")], "summary": f"{campaign} opened: {len(lines)} account(s), {sum(i['suggestion'] != 'keep' for i in lines)} need attention."}

    campaign = opened[-1]["campaign"]
    day = (parse(now) - parse(opened[-1]["at"])).days
    mine = [i for i in data["items"] if i["campaign"] == campaign]
    present = {(a["appId"], a["userId"]) for a in data["accounts"]}

    def exists(i): return (i["appId"], i["userId"]) in present

    def valid(i):
        by = i["decidedBy"].lower()
        return i["decision"].lower() in ("keep", "revoke") and by != "" and by != i["username"].lower()

    def says(i, what): return valid(i) and i["decision"].lower() == what

    # An account that is already gone needs no decision.
    pending = [i for i in mine if exists(i) and not valid(i)]
    to_revoke = [i for i in mine if exists(i) and says(i, "revoke")]
    revocations = [{n: i[n] for n in ("appId", "userId", "app", "username")} for i in to_revoke]
    logged = {(e["event"], e["itemId"] or "") for e in events if e["campaign"] == campaign}
    verified = [i for i in mine if not exists(i) and says(i, "revoke") and ("verified", i["itemId"]) not in logged]
    new_events = [stamp(campaign, "verified", i["itemId"]) for i in verified]
    base = {**out, "campaign": campaign, "day": day, "revocations": revocations}

    if (not pending and not to_revoke) or day >= cfg["closeDay"]:
        removed = sum(says(i, "revoke") and not exists(i) for i in mine)
        exceptions = [f"No decision: {i['username']} in {i['app']}" for i in pending] + [f"Revocation not yet confirmed: {i['username']} in {i['app']}" for i in to_revoke]
        text = "\n".join([f"Access review {campaign} closed on day {day}.",
                          f"Accounts reviewed: {len(mine)}. Kept: {sum(says(i, 'keep') for i in mine)}. Removed and confirmed: {removed}. Exceptions: {len(exceptions)}.", *exceptions])
        return {**base, "phase": "close", "emails": [{"to": cfg["auditor"], "subject": f"Access review {campaign} evidence", "text": text}],
                "events": [*new_events, stamp(campaign, "closed")], "summary": text}

    emails = []
    if pending and day >= cfg["escalateDay"] and ("escalated", "") not in logged:
        backup = lambda i: next((a["backup"] for a in data["apps"] if a["appId"] == i["appId"]), cfg["auditor"]).lower()
        emails = per_person(pending, backup, f"Overdue access review {campaign}", f"These have had no valid decision for {day} days. You are the backup reviewer.", pending_line)
        new_events.append(stamp(campaign, "escalated"))
    elif pending and cfg["remindDay"] <= day < cfg["escalateDay"] and ("reminded", "") not in logged:
        reviewer = {a["appId"]: a for a in data["apps"]}
        chase = lambda i: (reviewer[i["appId"]]["backup"] if reviewer[i["appId"]]["reviewer"].lower() == i["username"].lower() else reviewer[i["appId"]]["reviewer"]).lower()
        emails = per_person(pending, chase, f"Reminder: access review {campaign}", "These still need a decision and your address in decidedBy. Deciding on your own access does not count.", pending_line)
        new_events.append(stamp(campaign, "reminded"))
    return {**base, "phase": "followup", "emails": emails, "events": new_events,
            "summary": f"{campaign} day {day}: {len(pending)} undecided, {len(revocations)} to remove, {len(verified)} newly confirmed."}


# Act

def act(k, _data, out):
    def record(step, events): k.sheet_append(step, sheet(k), "Events", EVENT_COLUMNS, events)

    def mail(step):
        for m in out["emails"]: k.gmail(step, m["to"], m["subject"], m["text"])

    channel = k.setting("SLACK_CHANNEL", "#security")
    if out["phase"] == "open":
        k.sheet_append("Add review items", sheet(k), "Items", ITEM_COLUMNS, out["newItems"])
        mail("Ask reviewers")
        if out["leavers"]: k.slack("Alert security", channel, out["leavers"])
        record("Record opening", out["events"])
    elif out["phase"] == "followup":
        for r in out["revocations"]:
            k.send("Remove app access", "DELETE", f"{okta(k)}/api/v1/apps/{quote(r['appId'], safe='')}/users/{quote(r['userId'], safe='')}", auth=AUTH)
        mail("Chase reviewers")
        record("Record follow-up", out["events"])
    elif out["phase"] == "close":
        mail("Send the evidence")
        k.slack("Announce closure", channel, out["summary"])
        record("Record closure", out["events"])


if __name__ == "__main__":
    main(build_input, run, act)
