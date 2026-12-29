"""Give each inbound lead to the right rep and check that somebody calls. See ../README.md."""
import re
import sys
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

HUBSPOT, HUBSPOT_AUTH = "https://api.hubapi.com/crm/v3", "bearer:HUBSPOT_ACCESS_TOKEN"
COLUMNS = ["loggedAt", "outcome", "email", "contactId", "ownerId", "dueAt", "reason"]
FREE_DOMAINS = ["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "icloud.com", "proton.me"]
HOUR = 3_600_000
DAY = 24 * HOUR


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def ms(when): return (datetime.fromisoformat(when.replace("Z", "+00:00")) - datetime(1970, 1, 1, tzinfo=timezone.utc)) // timedelta(milliseconds=1)
def iso(t): return (datetime(1970, 1, 1) + timedelta(milliseconds=t)).isoformat(timespec="milliseconds") + "Z"
def whole(v): return int(v) if re.fullmatch(r"[0-9]+", str("" if v is None else v).strip()) else None
def link(kind, to): return {"to": {"id": to}, "types": [{"associationCategory": "HUBSPOT_DEFINED", "associationTypeId": kind}]}


# Collect

def clean(form, own, free):
    """(lead, reason to reject it or None)"""
    text = lambda key: str("" if form.get(key) is None else form[key]).strip()
    email = text("email").lower()
    domain = (email.split("@") + [""])[1]
    reject = "hidden field filled in" if text("fax") else "invalid email" if not re.fullmatch(r"[^\s@]+@[^\s@]+\.[^\s@]+", email) else "our own domain" if domain in own else None
    return {"email": email, "domain": domain, "freeMail": domain in free, "firstName": text("firstname"), "lastName": text("lastname"), "company": text("company"),
            "country": text("country").upper(), "employees": whole(form.get("employees")), "interest": text("interest").lower() or "general", "message": text("message")}, reject


def build_input(k):
    now = k.now()
    lead, reject = clean(k.event("Form submitted"), k.setting("OWN_DOMAINS", ["ourcompany.example"]), k.setting("FREE_DOMAINS", FREE_DOMAINS))
    if reject:
        k.sheet_append("Log rejected", sheet(k), "Rejected", ["loggedAt", "email", "reason"], [{"loggedAt": now, "email": lead["email"], "reason": reject}])
        k.stop(f"Lead rejected: {reject}")

    find = lambda step, kind, prop, value, props, limit: k.fetch(step, "POST", f"{HUBSPOT}/objects/{kind}/search", auth=HUBSPOT_AUTH, body={
        "filterGroups": [{"filters": [{"propertyName": prop, "operator": "EQ", "value": value}]}], "properties": props, "limit": limit})["results"]
    contacts = find("Find contact", "contacts", "email", lead["email"], ["email", "hubspot_owner_id", "lifecyclestage"], 1)
    companies = find("Find company", "companies", "domain", lead["domain"], ["name", "hubspot_owner_id", "numberofemployees", "lifecyclestage"], 10)
    owners = k.fetch("List owners", "GET", f"{HUBSPOT}/owners?limit=100", auth=HUBSPOT_AUTH)
    if (owners.get("paging") or {}).get("next"): raise SystemExit("More than 100 HubSpot owners: add paging, or active owners look as if they had left")
    reps, log = k.sheet_rows("Read reps", sheet(k), "Reps"), k.sheet_rows("Read assignments", sheet(k), "Assignments")
    calendar = quote(k.setting("AWAY_CALENDAR_ID", "sales-away@example.com"), safe="")
    events = k.fetch("Read away calendar", "GET", f"https://www.googleapis.com/calendar/v3/calendars/{calendar}/events", auth="bearer:GOOGLE_ACCESS_TOKEN",
                     query={"timeMin": now, "timeMax": iso(ms(now) + 60000), "singleEvents": "true"})["items"]

    emails = {str(o["id"]): o["email"].lower() for o in owners["results"]}
    away = {e.get("creator", {}).get("email", "").lower() for e in events}
    contact = contacts[0] if contacts else None
    company = next((c for c in companies if c["properties"].get("hubspot_owner_id")), companies[0] if companies else None)
    prop = lambda record, name: record["properties"].get(name) or None
    return {
        "now": now, "lead": lead,
        "contact": contact and {"id": contact["id"], "ownerId": prop(contact, "hubspot_owner_id"), "stage": prop(contact, "lifecyclestage")},
        "company": company and {"id": company["id"], "ownerId": prop(company, "hubspot_owner_id"), "employees": whole(prop(company, "numberofemployees")), "stage": prop(company, "lifecyclestage")},
        "reps": [{"ownerId": str(r["ownerId"]), "name": r["name"], "slackId": r["slackId"], "segment": r["segment"], "countries": [c.strip().upper() for c in r["countries"].split(",")],
                  "weight": float(r["weight"]), "maxLeads": int(r["maxLeads"]), "active": str(r["ownerId"]) in emails, "away": emails.get(str(r["ownerId"]), None) in away} for r in reps],
        "activeOwnerIds": list(emails),
        "assignments": [{"email": a["email"], "contactId": str(a["contactId"]), "ownerId": str(a["ownerId"]), "assignedAt": a["loggedAt"]} for a in log if a["outcome"] in ("assigned", "moved")],
        "settings": {"hotInterests": k.setting("HOT_INTERESTS", ["demo", "pricing"]), "hotMinutes": k.setting("HOT_MINUTES", 15), "normalMinutes": k.setting("NORMAL_MINUTES", 60),
                     "enterpriseEmployees": k.setting("ENTERPRISE_EMPLOYEES", 200), "windowDays": k.setting("WINDOW_DAYS", 14), "repeatHours": k.setting("REPEAT_HOURS", 24),
                     "utcOffsetMinutes": k.setting("UTC_OFFSET_MINUTES", 180), "openHour": k.setting("OPEN_HOUR", 8), "closeHour": k.setting("CLOSE_HOUR", 17)}}


# Decide

def slack_safe(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def due_at(now, minutes, cfg):
    """Counts response minutes only while the office is open, Monday to Friday, in a fixed offset from UTC."""
    def opening(t):
        while True:
            day = t // DAY
            weekday = (day + 4) % 7  # 1970-01-01 was a Thursday, and 0 is Sunday
            if weekday not in (0, 6) and t < day * DAY + cfg["closeHour"] * HOUR: return max(t, day * DAY + cfg["openHour"] * HOUR)
            t = (day + 1) * DAY
    offset = cfg["utcOffsetMinutes"] * 60000
    t, left = opening(ms(now) + offset), minutes * 60000
    while True:
        close = t // DAY * DAY + cfg["closeHour"] * HOUR
        if t + left <= close: return iso(t + left - offset)
        left -= close - t
        t = opening(close)


def run(data):
    now, lead, contact, reps, log, cfg = ms(data["now"]), data["lead"], data["contact"], data["reps"], data["assignments"], data["settings"]
    company = None if lead["freeMail"] else data["company"]  # gmail.com is not an employer
    by_id = {r["ownerId"]: r for r in reversed(reps)}
    age = lambda a: now - ms(a["assignedAt"])
    employees = lead["employees"] if lead["employees"] is not None else company["employees"] if company else None
    segment = "enterprise" if employees is not None and employees >= cfg["enterpriseEmployees"] else "smb"

    # Least loaded first. Equal load goes to whoever has waited longest.
    load = lambda r: sum(a["ownerId"] == r["ownerId"] and 0 <= age(a) <= cfg["windowDays"] * DAY for a in log)
    last = lambda r: max([0, *(ms(a["assignedAt"]) for a in log if a["ownerId"] == r["ownerId"])])
    suited = [r for r in reps if r["active"] and r["weight"] > 0 and r["segment"] in ("all", segment) and ("*" in r["countries"] or lead["country"] in r["countries"])]
    pool = sorted((r for r in suited if not r["away"] and load(r) < r["maxLeads"]), key=lambda r: ((load(r) + 1) / r["weight"], last(r), r["ownerId"]))

    available = lambda i: i in by_id and by_id[i]["active"] and not by_id[i]["away"]
    # A moved lead has two rows with the same time, and the later row names who has it now.
    repeats = sorted((a for a in reversed(log) if a["email"] == lead["email"] and 0 <= age(a) <= cfg["repeatHours"] * HOUR and available(a["ownerId"])), key=age)
    repeat = repeats[0] if repeats else None
    owned = "contact" if contact and contact["ownerId"] else "company"
    owner_id = (contact and contact["ownerId"]) or (company and company["ownerId"]) or None
    owner = by_id.get(owner_id)

    route, keep_owner, record_owner, worker = "assign", False, None, None
    nobody = f"no free {segment} rep for {lead['country'] or 'an unknown country'} ({sum(r['away'] for r in suited)} away, {sum(not r['away'] and load(r) >= r['maxLeads'] for r in suited)} at their limit)"
    if repeat:
        route, worker, record_owner, reason = "repeat", by_id[repeat["ownerId"]], repeat["ownerId"], "the same person wrote again"
    elif owner and owner["active"]:
        keep_owner, record_owner = True, owner_id
        cover = next((r for r in pool if r["ownerId"] != owner_id), None)
        if not owner["away"]: worker, reason = owner, f"{owner['name']} already owns this {owned}"
        elif cover: worker, reason = cover, f"{owner['name']} owns this {owned} but is away, so {cover['name']} covers and {owner['name']} stays the owner"
        else: route, reason = "manager", f"{owner['name']} owns this {owned} but is away, and there is {nobody}"
    elif owner_id and owner_id in data["activeOwnerIds"]:
        route, keep_owner, record_owner, reason = "manager", True, owner_id, f"HubSpot owner {owner_id} has this {owned} but is not on the Reps tab"
    else:
        left = "the previous owner has left, and " if owner_id else ""
        if pool:
            worker = pool[0]
            record_owner = worker["ownerId"]
            reason = f"{left}{worker['name']} is the least loaded {segment} rep for {lead['country'] or 'any country'} ({load(worker)} of {worker['maxLeads']} leads in {cfg['windowDays']} days)"
        else: route, reason = "manager", f"{left}there is {nobody}"

    backup = next((r for r in pool if r is not worker and r["ownerId"] != record_owner), None) if route == "assign" else None
    hot = lead["interest"] in cfg["hotInterests"]
    due = due_at(data["now"], cfg["hotMinutes"] if hot else cfg["normalMinutes"], cfg)
    name = " ".join(filter(None, (lead["firstName"], lead["lastName"]))) or lead["email"]
    facts = [lead["email"], lead["country"] or "country unknown", "size unknown" if employees is None else f"{employees} employees"]
    if "customer" in (contact and contact["stage"], company and company["stage"]): facts.append("existing customer")
    about = slack_safe(name) + (f" at {slack_safe(lead['company'])}" if lead["company"] else "") + f" ({slack_safe(', '.join(facts))})"
    if lead["message"]: about += "\n> " + slack_safe(" ".join(lead["message"].split())[:300])
    until = f"{due[:16].replace('T', ' ')} UTC"
    if route == "repeat": message = f"<@{worker['slackId']}> your lead wrote again: {about}"
    elif route == "manager": message = f":raising_hand: This {lead['interest']} request has no rep: {about}\nWhy: {slack_safe(reason)}"
    else: message = f"<@{worker['slackId']}> new {lead['interest']} request: {about}\nWhy you: {slack_safe(reason)}\nPlease make contact before {until}"
    return {
        "route": route, "segment": segment, "reason": reason, "ownerId": record_owner, "workerId": worker and worker["ownerId"], "backupId": backup and backup["ownerId"], "keepOwner": keep_owner,
        "contactId": contact["id"] if contact else repeat["contactId"] if repeat else None, "companyId": company["id"] if company else None, "dueAt": due, "priority": "HIGH" if hot else "MEDIUM",
        "taskSubject": f"Contact {name}" + (f" ({lead['company']})" if lead["company"] else "") + f" about {lead['interest']}", "message": message,
        "lateMessage": worker and f"{slack_safe(worker['name'])} has not finished the first contact that was due {until}: {about}",
        "backupMessage": backup and f"<@{backup['slackId']}> please take over this {lead['interest']} request from {slack_safe(worker['name'])}: {about}", "backupName": backup and backup["name"]}


# Act

def act(k, data, out):
    lead, contact_id = data["lead"], out["contactId"]
    leads, managers = k.setting("LEADS_CHANNEL", "#inbound-leads"), k.setting("MANAGER_CHANNEL", "#sales-managers")
    hubspot = lambda step, method, path, body: k.send(step, method, f"{HUBSPOT}/objects/{path}", body, auth=HUBSPOT_AUTH)
    log = lambda step, outcome, owner, reason, **more: k.sheet_append(step, sheet(k), "Assignments", COLUMNS, [
        {"loggedAt": data["now"], "outcome": outcome, "email": lead["email"], "contactId": contact_id, "ownerId": owner, "reason": reason, **more}])

    if out["route"] == "repeat":
        hubspot("Add note to contact", "POST", "notes", {"properties": {
            "hs_timestamp": data["now"], "hs_note_body": "Wrote again through the website form: " + (lead["message"] or "no message"), "hubspot_owner_id": out["workerId"]}, "associations": [link(202, contact_id)]})
        k.slack("Tell the same rep", leads, out["message"])
        return log("Log repeat", "repeat", out["workerId"], out["reason"])

    if contact_id is None:
        props = {"email": lead["email"], "firstname": lead["firstName"], "lastname": lead["lastName"], "company": lead["company"], "country": lead["country"], "message": lead["message"]}
        if out["ownerId"]: props["hubspot_owner_id"] = out["ownerId"]
        contact_id = hubspot("Create contact", "POST", "contacts", {"properties": props, "associations": [link(279, out["companyId"])] if out["companyId"] else []})["id"]
    elif out["ownerId"] is not None:  # other fields are left as they are
        hubspot("Update contact owner", "PATCH", f"contacts/{contact_id}", {"properties": {"hubspot_owner_id": out["ownerId"]}})
    if out["workerId"] is None:
        k.slack("Alert manager", managers, out["message"])
        return log("Log without rep", "no rep", None, out["reason"])

    log("Log assignment", "assigned", out["workerId"], out["reason"], dueAt=out["dueAt"])  # first, so the next lead sees it
    task = hubspot("Create task", "POST", "tasks", {"properties": {
        "hs_timestamp": out["dueAt"], "hs_task_subject": out["taskSubject"], "hs_task_body": lead["message"], "hs_task_priority": out["priority"], "hs_task_status": "NOT_STARTED", "hubspot_owner_id": out["workerId"]},
        "associations": [link(204, contact_id)]})["id"]
    k.slack("Tell the rep", leads, out["message"])

    if k.live: time.sleep(max(0, (ms(out["dueAt"]) - ms(k.now())) / 1000))
    if k.fetch("Read task", "GET", f"{HUBSPOT}/objects/tasks/{task}?properties=hs_task_status", auth=HUBSPOT_AUTH)["properties"]["hs_task_status"] == "COMPLETED": return
    if out["backupId"] is None:
        k.slack("Tell manager nobody is free", managers, f"{out['lateMessage']}\n\nNo other rep is free. Please decide.")
        return
    # shortcut: a live approval rerun would route again, so this version only tells the manager; use n8n for one-click moves.
    if k.live: return k.slack("Ask manager to move it", managers, f"{out['lateMessage']}\n\nMove it to {out['backupName']} in HubSpot if you agree.")
    if not k.approval("Ask manager to move it", managers, f"{out['lateMessage']}\n\nMove it to {out['backupName']}?"):
        return log("Log left in place", "left", out["workerId"], "Overdue but the manager left it")
    hubspot("Move task", "PATCH", f"tasks/{task}", {"properties": {"hubspot_owner_id": out["backupId"]}})
    k.slack("Tell the backup", leads, out["backupMessage"])
    log("Log move", "moved", out["backupId"], "First contact was overdue")
    if not out["keepOwner"]: hubspot("Move contact", "PATCH", f"contacts/{contact_id}", {"properties": {"hubspot_owner_id": out["backupId"]}})


if __name__ == "__main__":
    main(build_input, run, act)
