"""Probation review reminders. See ../README.md."""
import calendar
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LOG_COLUMNS = ["key", "employeeId", "stage", "level", "sentOn"]
FIELDS = ["displayName", "department", "hireDate", "supervisorEmail", "status", "customProbationEndDate"]
EPOCH = date(1970, 1, 1)


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def day(text): return (date.fromisoformat(text[:10]) - EPOCH).days


def iso(number): return (EPOCH + timedelta(days=number)).isoformat()


def add_months(text, months):
    """Calendar months, clamped to the end of a short month."""
    d = date.fromisoformat(text)
    year, month = divmod(d.month - 1 + months, 12)
    year, month = d.year + year, month + 1
    return day(date(year, month, min(d.day, calendar.monthrange(year, month)[1])).isoformat())


# Collect

def build_input(k):
    now = k.now()
    settings = {
        "trackHiresFrom": k.setting("TRACK_HIRES_FROM", "2026-06-01"), "probationMonths": k.setting("PROBATION_MONTHS", 6), "noticeDays": k.setting("NOTICE_DAYS", 14),
        "remindDays": k.setting("REMIND_DAYS", 21), "urgentDays": k.setting("URGENT_DAYS", 7), "midpointLeadDays": k.setting("MIDPOINT_LEAD_DAYS", 7),
        "absenceFlagDays": k.setting("ABSENCE_FLAG_DAYS", 20), "repeatDays": k.setting("REPEAT_DAYS", 7),
        "hrLead": k.setting("HR_LEAD", "hr-lead@example.com"), "reviewFormUrl": k.setting("REVIEW_FORM_URL", "https://forms.example.com/probation")}
    base = f"https://{k.setting('BAMBOO_DOMAIN', 'example')}.bamboohr.com/api/v1"
    auth = "basic:BAMBOOHR_API_KEY:BAMBOOHR_PASSWORD"
    report = k.fetch("Read employees", "POST", base + "/reports/custom", query={"format": "json"}, body={"title": "Probation", "fields": FIELDS}, auth=auth)
    leave = k.fetch("Read approved leave", "GET", base + "/time_off/requests", query={"start": settings["trackHiresFrom"], "end": now[:10], "status": "approved"}, auth=auth)
    reviews = k.sheet_rows("Read review forms", sheet(k), "Reviews")
    reminders = k.sheet_rows("Read reminder log", sheet(k), "Reminders")
    partners = k.sheet_rows("Read HR partners", sheet(k), "Partners")
    employees = [{"id": str(e["id"]), "name": e.get("displayName"), "department": e.get("department") or "",
                  "hireDate": e.get("hireDate") if e.get("hireDate") not in (None, "", "0000-00-00") else None,
                  "managerEmail": e.get("supervisorEmail") or None, "status": e.get("status"), "endDateOverride": e.get("customProbationEndDate") or None} for e in report["employees"]]
    return {
        "now": now, "employees": employees,
        "leave": [{"employeeId": str(x["employeeId"]), "start": x["start"], "end": x["end"]} for x in leave if x.get("employeeId")],
        "reviews": [{"employeeId": str(r["employeeId"]), "stage": r["stage"], "outcome": r["outcome"], "submittedAt": r["submittedAt"],
                     "extendedTo": r.get("extendedTo") or None, "confirmedInWritingOn": r.get("confirmedInWritingOn") or None} for r in reviews if r.get("employeeId")],
        "reminders": [{"key": r["key"], "sentOn": r["sentOn"]} for r in reminders if r.get("key")],
        "partners": [{"department": p["department"], "email": p["email"]} for p in partners if p.get("department")],
        "settings": settings}


# Decide

def run(data):
    cfg, today = data["settings"], day(data["now"])

    def last_sent(key): return max((r["sentOn"] for r in data["reminders"] if r["key"] == key), default=None)

    out = {"today": iso(today), "managerMails": [], "bookings": [], "escalations": [], "tickets": [], "hrText": None, "absenceFlags": [], "issues": [], "logRows": []}
    hr_lines = []

    def log(key, e, stage, level): out["logRows"].append({"key": key, "employeeId": e["id"], "stage": stage, "level": level, "sentOn": iso(today)})

    for e in data["employees"]:
        if e["status"] != "Active": continue
        name = e["name"]
        if not e["hireDate"]:
            out["issues"].append(f"{name}: no hire date, so probation cannot be tracked")
            continue
        if e["hireDate"] < cfg["trackHiresFrom"]: continue
        hire = day(e["hireDate"])
        first = day(e["endDateOverride"]) if e["endDateOverride"] else add_months(e["hireDate"], cfg["probationMonths"])
        mine = sorted((r for r in data["reviews"] if r["employeeId"] == e["id"]), key=lambda r: r["submittedAt"])
        finals = [r for r in mine if r["stage"] == "final"]
        if any(r["outcome"] == "pass" for r in finals): continue

        # An extension counts only with a later date that was confirmed in writing before the old end date.
        end, notes = first, []
        for r in (x for x in finals if x["outcome"] == "extend"):
            confirmed = r["confirmedInWritingOn"]
            if r["extendedTo"] and day(r["extendedTo"]) > end and confirmed and day(confirmed) <= end: end = day(r["extendedTo"])
            else: notes.append(f" The extension recorded on {r['submittedAt'][:10]} is not valid: it needs a later date, confirmed in writing by {iso(end)}.")

        if any(r["outcome"] == "fail" for r in finals):
            key = f"{e['id']}|fail"
            if not last_sent(key):
                out["tickets"].append({"employeeId": e["id"], "summary": f"Probation not passed: {name}", "description": f"The manager recorded that {name} has not passed probation (ends {iso(end)}). HR runs the meeting, the notice and the letter. Nothing was sent to the employee."})
                log(key, e, "final", "fail")
            continue

        absent = sum(max(0, min(day(x["end"]), end) - max(day(x["start"]), hire) + 1) for x in data["leave"] if x["employeeId"] == e["id"])
        if absent > cfg["absenceFlagDays"]: out["absenceFlags"].append(e["id"])

        deadline = end - cfg["noticeDays"]
        left, middle, stage = deadline - today, hire + (first - hire) // 2, "final"
        if today > end: level = "lapsed"
        elif left < 0: level = "critical"
        elif left <= cfg["urgentDays"]: level = "urgent"
        elif left <= cfg["remindDays"]: level = "remind"
        else:
            if any(r["stage"] == "midpoint" for r in mine) or today < middle - cfg["midpointLeadDays"] or today > middle + 14: continue
            stage, level = "midpoint", "checkin"

        key = f"{e['id']}|{stage}|{iso(end)}|{level}"
        before, repeats = last_sent(key), level in ("critical", "lapsed")
        if before and not (repeats and today - day(before) >= cfg["repeatDays"]): continue

        extra = (f" {absent} days of approved leave fall inside the probation period; consider whether an extension is fair." if absent > cfg["absenceFlagDays"] else "") + "".join(notes)
        manager, sent = e["managerEmail"], False
        if level != "lapsed":
            if not manager: out["issues"].append(f"{name}: no manager email, so the {stage} reminder reached nobody")
            else:
                if stage == "midpoint": ask = f"Please hold a mid-probation check-in with {name} around {iso(middle)} and record it in the review form."
                else: ask = f"{name}'s probation ends on {iso(end)}. Record your decision (pass, extend or end) by {iso(deadline)}; later than that leaves less than {cfg['noticeDays']} days' notice. An extension must be confirmed to {name} in writing before {iso(end)}."
                late = " The decision date has passed and HR has been told." if level == "critical" else ""
                out["managerMails"].append({"employeeId": e["id"], "to": manager, "subject": f"Probation {'check-in' if stage == 'midpoint' else 'decision'}: {name} ({level})",
                                            "text": f"{ask}{late}{extra}\n\nReview form: {cfg['reviewFormUrl']}"})
                sent = True
        if level == "remind" and manager:
            out["bookings"].append({"employeeId": e["id"], "date": iso(max(today + 1, deadline - 7)), "attendee": manager, "summary": f"Probation review: {name}",
                                    "description": f"Decision due {iso(deadline)}. Probation ends {iso(end)}."})
        if level == "urgent" or repeats:
            line = f"{level.upper()}: {name} ({e['department']}), probation ends {iso(end)}, decision due {iso(deadline)}.{extra}"
            hr_lines.append(line)
            sent = True
            if repeats:
                partner = next((p["email"] for p in data["partners"] if p["department"] == e["department"]), cfg["hrLead"])
                advice = "The end date has passed with no recorded outcome. Do not assume either a pass or a fail: check the contract and take advice." if level == "lapsed" else "Please reach the manager today."
                out["escalations"].append({"employeeId": e["id"], "to": partner, "subject": f"Probation {level}: {name}", "text": f"{line}\n\n{advice}"})
        ticket_key = f"{e['id']}|ticket|{iso(end)}"
        if level == "lapsed" and not last_sent(ticket_key):
            out["tickets"].append({"employeeId": e["id"], "summary": f"Probation end date passed with no outcome: {name}",
                                   "description": f"Probation ended {iso(end)}. No pass, fail or valid extension is on record.{''.join(notes)}"})
            log(ticket_key, e, "final", "ticket")
        if sent: log(key, e, stage, level)
    lines = hr_lines + out["issues"]
    if lines: out["hrText"] = "\n".join([f"Probation reviews, {iso(today)}", *(f"- {x}" for x in lines)])
    return out


# Act

def act(k, _data, out):
    for m in out["managerMails"]: k.gmail("Email manager", m["to"], m["subject"], m["text"])
    calendar_id = k.setting("CALENDAR_ID", "hr-reviews@example.com")
    for b in out["bookings"]:
        k.send("Book review slot", "POST", f"https://www.googleapis.com/calendar/v3/calendars/{calendar_id}/events?sendUpdates=all", auth="bearer:GOOGLE_ACCESS_TOKEN", body={
            "summary": b["summary"], "description": b["description"], "start": {"dateTime": f"{b['date']}T09:00:00Z"}, "end": {"dateTime": f"{b['date']}T09:30:00Z"}, "attendees": [{"email": b["attendee"]}]})
    for m in out["escalations"]: k.gmail("Email HR partner", m["to"], m["subject"], m["text"])
    for t in out["tickets"]:
        k.send("Open HR ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": t["summary"], "description": t["description"]}})
    if out["hrText"]: k.slack("Post HR digest", k.setting("HR_CHANNEL", "#people-ops"), out["hrText"])
    k.sheet_append("Log reminders", sheet(k), "Reminders", LOG_COLUMNS, out["logRows"])  # last, so a failed run is repeated


if __name__ == "__main__":
    main(build_input, run, act)
