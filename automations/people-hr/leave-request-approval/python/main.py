"""Check a leave request against policy, balance and team cover, get the right person's decision and book it."""
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared" / "kit" / "python"))
import adesk  # pylint: disable=wrong-import-position

LOG = ["loggedAt", "requestId", "employeeId", "type", "start", "end", "days", "status"]
COUNTED = ("approved", "recorded", "waiting")
AWAY = ("approved", "recorded")


# Collect

def yes(value):
    return value is True or str(value).lower() == "yes"


def build_input(k):
    body = k.event("Leave request")
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    country = k.setting("COUNTRY", "US")
    settings = {"maxAwayShare": k.setting("MAX_AWAY_SHARE", 0.4), "hrChannel": k.setting("HR_CHANNEL", "#people-ops")}
    employees = k.sheet_rows("Read employees", sheet, "Employees")
    policies = k.sheet_rows("Read policies", sheet, "Policies")
    blackouts = k.sheet_rows("Read blackouts", sheet, "Blackouts")
    log = k.sheet_rows("Read leave log", sheet, "Leave")
    now = k.now()
    request = {name: str(body.get(name) or "") for name in ("requestId", "employeeId", "type", "start", "end")}
    request["type"] = request["type"].lower()
    request["halfDay"] = body.get("halfDay") is True
    year = request["start"][:4] if request["start"][:4].isdigit() else now[:4]
    holidays = k.fetch("Fetch public holidays", "GET", f"https://date.nager.at/api/v3/PublicHolidays/{year}/{country}")
    return {"now": now, "today": now[:10], "request": request,
            "employees": [e for e in employees if e.get("employeeId")],
            "policies": [{"type": p["type"], "noticeDays": int(p["noticeDays"]), "maxDays": int(p["maxDays"]), "needsBalance": yes(p["needsBalance"]), "needsApproval": yes(p["needsApproval"])}
                         for p in policies if p.get("type")],
            "blackouts": [b for b in blackouts if b.get("team")], "log": [r for r in log if r.get("requestId")],
            "holidays": [h["date"] for h in holidays if h["global"] and "Public" in h["types"]], "settings": settings}


# Decide

def parse(text):
    try:
        day = date.fromisoformat(text)
    except ValueError:
        return None
    return day if day.isoformat() == text else None


def working_days(start, end, holidays):
    out = []
    while start <= end:
        if start.weekday() < 5 and start.isoformat() not in holidays:
            out.append(start.isoformat())
        start += timedelta(days=1)
    return out


def covers(row, day):
    return row["start"] <= day <= row["end"]


def is_away(log, employee_id, day):
    return any(row["employeeId"] == employee_id and row["status"] in AWAY and covers(row, day) for row in log)


def policy_checks(data, employee, policy, working, days, mine):
    r, flags, remaining, needs_hr = data["request"], [], None, False
    if policy["needsBalance"]:
        used = sum(float(row["days"]) for row in mine if row["type"] == r["type"] and row["start"][:4] == r["start"][:4])
        remaining = float(employee.get(f"{r['type']}Days") or 0) - used
        if days > remaining:
            flags.append(f"needs {adesk.num(days)} day(s) but {adesk.num(remaining)} remain")
            needs_hr = True
    if not policy["needsApproval"]:
        return flags, remaining, needs_hr
    notice = (parse(r["start"]) - parse(data["today"])).days
    if notice < policy["noticeDays"]:
        flags.append(f"{notice} day(s) of notice, the policy asks for {policy['noticeDays']}")
    if days > policy["maxDays"]:
        flags.append(f"{adesk.num(days)} working days in one block, above the usual {policy['maxDays']}")
    team = [e for e in data["employees"] if e["team"] == employee["team"]]
    limit = data["settings"]["maxAwayShare"]
    short = [d for d in working if (sum(e["employeeId"] != r["employeeId"] and is_away(data["log"], e["employeeId"], d) for e in team) + 1) / len(team) > limit]
    if short:
        flags.append(f"more than {adesk.rnd(limit * 100)}% of {employee['team']} would be away on {', '.join(short)}")
    black = next((b for b in data["blackouts"] if b["team"] in (employee["team"], "*") and b["start"] <= r["end"] and b["end"] >= r["start"]), None)
    if black:
        flags.append(f"falls in a blackout period: {black['reason']}")
        needs_hr = True
    return flags, remaining, needs_hr


def find_approver(data, employee):
    """The manager decides. If the manager is away today, their own manager does; with nobody, HR."""
    if not employee:
        return None
    me, today, log = data["request"]["employeeId"], data["today"], data["log"]

    def person(pid):
        return next((e for e in data["employees"] if e["employeeId"] == pid and pid != me), None)

    approver = person(employee.get("managerId"))
    if approver and is_away(log, approver["employeeId"], today):
        approver = person(approver.get("managerId"))
        if approver and is_away(log, approver["employeeId"], today):
            approver = None
    return approver


def run(data):
    r, log = data["request"], data["log"]
    employee = next((e for e in data["employees"] if e["employeeId"] == r["employeeId"]), None)
    policy = next((p for p in data["policies"] if p["type"] == r["type"]), None)
    start, end = parse(r["start"]), parse(r["end"])
    dates_ok = bool(start and end and start <= end)
    one_year = dates_ok and start.year == end.year
    working = working_days(start, end, data["holidays"]) if one_year else []
    days = 0.5 if r["halfDay"] and working else len(working)
    mine = [row for row in log if row["employeeId"] == r["employeeId"] and row["status"] in COUNTED]
    problems = []
    if not employee:
        problems.append(f"no employee with id {r['employeeId']}")
    if not policy:
        problems.append(f"there is no policy for leave type \"{r['type']}\"")
    if not dates_ok:
        problems.append("the dates are not valid or end before they start")
    elif not one_year:
        problems.append("the request spans two years, so send one request for each year")
    elif not working:
        problems.append("there are no working days in that range")
    if r["halfDay"] and r["start"] != r["end"]:
        problems.append("a half day must start and end on the same date")
    clash = next((row for row in mine if dates_ok and row["start"] <= r["end"] and row["end"] >= r["start"]), None)
    if clash:
        problems.append(f"it overlaps your request {clash['requestId']} ({clash['start']} to {clash['end']})")
    duplicate = any(row["requestId"] == r["requestId"] and row["status"] != "invalid" for row in log)
    flags, remaining, needs_hr = [], None, False
    if not duplicate and not problems:
        flags, remaining, needs_hr = policy_checks(data, employee, policy, working, days, mine)
    if remaining is not None and remaining == int(remaining):
        remaining = int(remaining)
    approver = find_approver(data, employee)
    status = "duplicate" if duplicate else "invalid" if problems else "decide" if policy["needsApproval"] else "record"
    name = employee["name"] if employee else r["employeeId"]
    span = r["start"] if r["start"] == r["end"] else f"{r['start']} to {r['end']}"
    message = [f"{name}: {r['type']} leave, {span} ({adesk.num(days)} working day(s))",
               *([] if remaining is None else [f"Balance before this request: {adesk.num(remaining)} day(s)"]),
               *(["Check:", *[f"- {f}" for f in flags]] if flags else ["No policy checks were raised."])]
    return {"status": status, "requestId": r["requestId"], "employeeId": r["employeeId"], "type": r["type"], "start": r["start"], "end": r["end"], "days": days,
            "remaining": remaining, "needsHr": needs_hr, "problems": problems, "flags": flags, "approver": approver["name"] if approver else "HR",
            "approverSlack": (approver or {}).get("slack") or data["settings"]["hrChannel"], "email": employee.get("email") if employee else None, "name": name,
            "endExclusive": (end + timedelta(days=1)).isoformat() if dates_ok else None, "message": "\n".join(message),
            "problemText": f"Your leave request {r['requestId']} could not be processed:\n" + "\n".join(f"- {p}" for p in problems)}


# Act

def check_again(out, rows, before):
    mine = [r for r in rows if r.get("requestId") and r["requestId"] != out["requestId"] and r.get("employeeId") == out["employeeId"] and r.get("status") in COUNTED]
    if any(r["start"] <= out["end"] and r["end"] >= out["start"] for r in mine):
        return "another request now covers some of these dates"
    known = {b["requestId"] for b in before}
    new = sum(float(r["days"]) for r in mine if r["type"] == out["type"] and r["start"][:4] == out["start"][:4] and r["requestId"] not in known)
    if out["remaining"] is not None and new > 0 and out["days"] > out["remaining"] - new:
        return "the balance was used by another request"
    return ""


def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    hr = data["settings"]["hrChannel"]
    calendar = k.setting("CALENDAR_ID", "team-leave@example.com")
    url = f"https://www.googleapis.com/calendar/v3/calendars/{adesk.urllib.parse.quote(calendar, safe='')}/events"
    event = {"id": "lv" + "".join(f"{ord(c):02x}" for c in out["requestId"]), "summary": f"{out['name']} away", "start": {"date": out["start"]},
             "end": {"date": out["endExclusive"]}, "transparency": "transparent"}

    def log(step, status):
        k.sheet_append(step, sheet, "Leave", LOG, [{**{name: out.get(name) for name in LOG}, "loggedAt": data["now"], "status": status}])

    def book(step):
        k.send(step, "POST", url, event, auth="bearer:GOOGLE_ACCESS_TOKEN")

    if out["status"] == "invalid":
        k.gmail("Explain the problem", out["email"] or hr, "Your leave request", out["problemText"])
        log("Log invalid", "invalid")
        return
    if out["status"] == "duplicate":
        k.slack("Say it is a repeat", hr, f"Leave request {out['requestId']} was sent again. It was already handled, so nothing changed.")
        return
    if out["status"] == "record":
        k.slack("Tell manager about absence", out["approverSlack"], f"{out['name']} is away {out['start']} to {out['end']}. Recorded, no approval needed.")
        book("Mark absence on calendar")
        log("Log recorded", "recorded")
        return
    approved = k.approval("Ask approver", out["approverSlack"], f"{out['message']}\n\nApprove? Anything else keeps the request open and passes it to HR.")
    if approved and out["needsHr"]:
        approved = k.approval("Ask HR", hr, f"{out['message']}\n\nThe manager approved. Approve the exception?")
    if not approved:
        k.slack("Pass to HR", hr, f"Not approved yet, please take it from here:\n{out['message']}")
        log("Log waiting", "waiting")
        k.gmail("Tell employee it waits", out["email"], "Your leave request is still open",
                f"Your request {out['requestId']} is not approved yet. HR will follow up. Please do not book travel until you hear back.")
        return
    why = check_again(out, k.sheet_rows("Read leave log again", sheet, "Leave"), data["log"])
    if why:
        k.slack("Report conflict", hr, f"Leave request {out['requestId']} was approved but not booked: {why}.")
        log("Log held", "held")
        return
    book("Add to team calendar")
    log("Log approved", "approved")
    k.gmail("Confirm to employee", out["email"], "Your leave is approved", f"Your {out['type']} leave from {out['start']} to {out['end']} is approved.")
    k.slack("Tell the team", k.setting("TEAM_CHANNEL", "#team-availability"), f"{out['name']} is away {out['start']} to {out['end']}.")


if __name__ == "__main__":
    adesk.main(build_input, run, act)
