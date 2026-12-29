"""Check last week's Harvest time for problems, ask the person first and let payroll decide what to release."""
import re
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared" / "kit" / "python"))
import adesk  # pylint: disable=wrong-import-position

LOG = ["weekStart", "userId", "severity", "codes", "hours"]
WEIGHT = {"high": 0, "medium": 1, "low": 2}
SETTINGS = {"dailyMax": 12, "weeklyLimit": 40, "mealAfterHours": 5, "mealMinutes": 30, "lateDays": 3}


def shift(day, n):
    return (date.fromisoformat(day) + timedelta(days=n)).isoformat()


# Collect

def yes(value):
    return value is True or str(value).lower() == "yes"


def build_input(k):
    now = k.now()
    today = date.fromisoformat(now[:10])
    start = (today - timedelta(days=today.weekday() + 7)).isoformat()
    end, earlier = shift(start, 6), shift(start, -7)
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    settings = {name: k.setting(name, default) for name, default in SETTINGS.items()}
    history = k.sheet_rows("Read weekly log", sheet, "Checks")
    employees = k.sheet_rows("Read employees", sheet, "Employees")
    leave = k.sheet_rows("Read approved leave", sheet, "LeaveDays")
    overtime = k.sheet_rows("Read overtime approvals", sheet, "Overtime")
    headers = {"Harvest-Account-Id": k.setting("HARVEST_ACCOUNT_ID", "100000"), "user-agent": k.setting("HARVEST_USER_AGENT", "automation-desk (payroll@example.com)")}
    page = k.fetch("Fetch time entries", "GET", "https://api.harvestapp.com/v2/time_entries", headers=headers,
                   query={"from": earlier, "to": end, "per_page": "2000"}, auth="bearer:HARVEST_TOKEN")
    holidays = k.fetch("Fetch public holidays", "GET", f"https://date.nager.at/api/v3/PublicHolidays/{start[:4]}/{k.setting('COUNTRY', 'US')}")
    history = [{"weekStart": r["weekStart"], "userId": str(r["userId"]), "severity": r["severity"]} for r in history if r.get("userId")]
    return {"now": now, "week": {"start": start, "end": end}, "done": any(h["weekStart"] == start for h in history), "truncated": bool(page.get("next_page")),
            "employees": [{"userId": str(e["userId"]), "name": e["name"], "email": e["email"], "managerSlack": e["managerSlack"], "weeklyHours": float(e["weeklyHours"]),
                           "exempt": yes(e["exempt"]), "mealRule": yes(e["mealRule"])} for e in employees if e.get("userId")],
            "entries": [{"userId": str(e["user"]["id"]), "date": e["spent_date"], "hours": e["hours"], "started": e.get("started_time"), "ended": e.get("ended_time"),
                         "project": (e.get("project") or {}).get("name", ""), "notes": e.get("notes") or "", "running": e.get("is_running") is True, "createdAt": e["created_at"]}
                        for e in page["time_entries"]],
            "leave": [{"userId": str(l["userId"]), "date": l["date"]} for l in leave if l.get("userId")],
            "overtime": [{"userId": str(o["userId"]), "weekStart": o["weekStart"], "hours": float(o["hours"])} for o in overtime if o.get("userId")],
            "holidays": [h["date"] for h in holidays if h["global"] and "Public" in h["types"]], "history": history, "settings": settings}


# Decide

def clock(text):
    """Harvest sends "9:00am" or "09:00", depending on the account setting."""
    m = re.fullmatch(r"(\d{1,2}):(\d{2})\s*(am|pm)?", str(text or "").strip(), re.IGNORECASE)
    if not m:
        return None
    hour = int(m[1]) % 12 + (12 if m[3].lower() == "pm" else 0) if m[3] else int(m[1])
    return hour * 60 + int(m[2])


def stretches(spans, meal_minutes):
    out = []
    for start, end in spans:
        if out and start - out[-1][1] < meal_minutes:
            out[-1][1] = max(out[-1][1], end)
        else:
            out.append([start, end])
    return out


def timed(rows):
    spans = [(clock(e["started"]), clock(e["ended"])) for e in rows]
    return sorted((a, b) for a, b in spans if a is not None and b is not None and b > a)


def overlaps(spans):
    reach = 0
    for start, end in spans:
        if start < reach:
            return True
        reach = max(reach, end)
    return False


def total(rows):
    return adesk.rnd(sum(e["hours"] for e in rows), 2)


def check_day(add, person, data, day, today, leave):
    """Findings for one day. Returns True when the day ran too long without a meal break."""
    settings = data["settings"]
    off_day = date.fromisoformat(day).weekday() >= 5 or day in data["holidays"]
    if not today:
        if not off_day and day not in leave and person["weeklyHours"] >= 35:
            add("medium", "missing_day", day, "no time logged on a working day")
        return False
    hours = adesk.num(total(today))
    if any(e["running"] for e in today):
        add("high", "running_timer", day, "a timer is still running")
    if total(today) > settings["dailyMax"]:
        add("high", "long_day", day, f"{hours} hours in one day, above {settings['dailyMax']}")
    if day in leave:
        add("medium", "leave_conflict", day, f"{hours} hours logged on a day of approved leave")
    elif off_day:
        add("low", "off_day_work", day, f"{hours} hours on a weekend or holiday")
    spans = timed(today)
    if overlaps(spans):
        add("high", "overlap", day, "two entries cover the same time")
    seen = [(e["project"], e["notes"], e["hours"], e["started"] or "") for e in today]
    long = person["mealRule"] and any(b - a > settings["mealAfterHours"] * 60 for a, b in stretches(spans, settings["mealMinutes"]))
    if len(set(seen)) < len(seen):
        add("medium", "duplicate", day, "the same entry appears twice")
    return long


def check(person, data, days):
    week, settings = data["week"], data["settings"]
    every = [e for e in data["entries"] if e["userId"] == person["userId"]]
    mine = [e for e in every if week["start"] <= e["date"] <= week["end"]]
    leave = [l["date"] for l in data["leave"] if l["userId"] == person["userId"]]
    findings = []

    def add(severity, code, day, detail):
        findings.append({"severity": severity, "code": code, "date": day, "detail": detail})

    meal = sum(bool(check_day(add, person, data, d, [e for e in mine if e["date"] == d], leave)) for d in days)
    if meal:
        add("medium", "no_meal_break", "", f"{meal} day(s) with more than {settings['mealAfterHours']} hours without a {settings['mealMinutes']} minute break")
    hours = total(mine)
    approved = sum(o["hours"] for o in data["overtime"] if o["userId"] == person["userId"] and o["weekStart"] == week["start"])
    overtime = 0 if person["exempt"] else adesk.rnd(max(0, hours - settings["weeklyLimit"]), 2)
    if overtime > approved:
        add("high", "unapproved_overtime", "", f"{adesk.num(overtime)} overtime hours, {adesk.num(approved)} approved")

    def signature(rows, offset):
        return sorted(f"{shift(e['date'], offset)}|{e['project']}|{adesk.num(e['hours'])}|{e['started'] or ''}" for e in rows)

    if len(mine) >= 5 and signature(mine, 0) == signature([e for e in every if e["date"] < week["start"]], 7):
        add("low", "copied_week", "", "identical to the week before")
    late = sum((date.fromisoformat(e["createdAt"][:10]) - date.fromisoformat(e["date"])).days > settings["lateDays"] for e in mine)
    if late >= 3:
        add("low", "late_entry", "", f"{late} entries were added more than {settings['lateDays']} days after the work")
    findings.sort(key=lambda f: WEIGHT[f["severity"]])
    return hours, overtime, findings


def line(f):
    return f"- {f['date'] + ': ' if f['date'] else ''}{f['detail']}"


def run(data):
    week, settings = data["week"], data["settings"]
    days = [shift(week["start"], i) for i in range(7)]
    out = {"weekStart": week["start"], "weekEnd": week["end"], **{name: [] for name in ["people", "asks", "managerDigests", "repeats", "ready", "held", "logRows"]}}
    if data["truncated"] or not data["employees"]:
        why = "Harvest returned more than one page of entries" if data["truncated"] else "the employee list is empty"
        return {**out, "status": "blocked", "summary": f"Timesheet check for {week['start']} did not run: {why}.", "repeatText": "", "readyText": ""}
    for person in data["employees"]:
        hours, overtime, findings = check(person, data, days)
        worst = findings[0]["severity"] if findings else None
        route = {"high": "review", "medium": "ask", "low": "note", None: "clean"}[worst]
        out["people"].append({"userId": person["userId"], "name": person["name"], "email": person["email"], "managerSlack": person["managerSlack"],
                              "route": route, "hours": hours, "overtime": overtime, "findings": findings})
        if route in ("review", "ask"):
            listed = [line(f) for f in findings if f["severity"] != "low"]
            out["asks"].append({"email": person["email"], "subject": f"Please check your timesheet for {week['start']}", "text": "\n".join(
                [f"Hello {person['name']},", "", f"Please look at these points in your time for {week['start']} to {week['end']}:", *listed, "",
                 "Correct the entries, or reply to say why they are right. Nothing has been changed, and hours you worked will be paid."])})
        past = {h["weekStart"] for h in data["history"] if h["userId"] == person["userId"] and h["severity"] == "high" and shift(week["start"], -21) <= h["weekStart"] < week["start"]}
        if route == "review" and len(past) >= 2:
            out["repeats"].append(person["name"])
        out["held" if route == "review" else "ready"].append(person["name"])
        out["logRows"].append({"weekStart": week["start"], "userId": person["userId"], "severity": worst or "none", "codes": ", ".join(f["code"] for f in findings), "hours": hours})
    for manager in dict.fromkeys(p["managerSlack"] for p in out["people"]):
        team = [p for p in out["people"] if p["managerSlack"] == manager and p["route"] != "clean"]
        if team:
            listed = [f"{p['name']}, {adesk.num(p['hours'])} h ({p['route']}): {'; '.join(f['detail'] for f in p['findings'])}" for p in team]
            out["managerDigests"].append({"channel": manager, "text": "\n".join([f"Timesheets for week of {week['start']}:", *listed])})
    out["status"] = "findings" if any(p["route"] != "clean" for p in out["people"]) else "clean"
    out["summary"] = f"Week of {week['start']}: {len(out['ready'])} ready for payroll, {len(out['held'])} to review ({settings['weeklyLimit']} h overtime line)."
    out["repeatText"] = f"Serious timesheet findings in at least 3 of the last 4 weeks: {', '.join(out['repeats'])}."
    out["readyText"] = (f"Ready for payroll, week of {week['start']}: {', '.join(out['ready']) or 'nobody'}.\n"
                        f"Needs review first: {', '.join(out['held']) or 'nobody'}.\nRelease the ready list to payroll?")
    return out


# Act

def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    payroll = k.setting("PAYROLL_CHANNEL", "#payroll")
    if data["done"]:
        k.slack("Say it was checked", payroll, f"The week of {data['week']['start']} was already checked. Remove its rows from the Checks tab to run it again.")
        return
    if out["status"] == "blocked":
        k.slack("Report blocked check", payroll, f":warning: {out['summary']}")
        return
    for a in out["asks"]:
        k.gmail("Ask to check entries", a["email"], a["subject"], a["text"])
    for d in out["managerDigests"]:
        k.slack("Send manager digest", d["channel"], d["text"])
    if out["repeats"]:
        k.slack("Tell HR about repeats", k.setting("HR_CHANNEL", "#people-ops"), out["repeatText"])
    k.sheet_append("Append weekly log", sheet, "Checks", LOG, out["logRows"])
    if k.approval("Ask payroll to release", payroll, out["readyText"]):
        k.gmail("Email payroll list", k.setting("PAYROLL_EMAIL", "payroll@example.com"), f"Timesheets ready, week of {out['weekStart']}",
                f"{out['summary']}\nReady: {', '.join(out['ready']) or 'nobody'}\nHeld for review: {', '.join(out['held']) or 'nobody'}")
    else:
        k.slack("Say payroll is not released", payroll, f"The list for {out['weekStart']} was not released. Run payroll checks by hand before the deadline.")


if __name__ == "__main__":
    adesk.main(build_input, run, act)
