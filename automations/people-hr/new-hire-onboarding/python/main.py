"""Plan each new hire's tasks against working days, open the work, ask before access and chase what is late."""
import re
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared" / "kit" / "python"))
import adesk  # pylint: disable=wrong-import-position

LOG = ["loggedAt", "hireId", "taskId", "status", "due"]
LISTS = ["tickets", "approvals", "managerTasks", "welcome", "reminders", "escalations", "cancel", "revoke", "problems"]


# Collect

def build_input(k):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    country = k.setting("COUNTRY", "US")
    settings = {"leadDays": k.setting("LEAD_DAYS", 5), "soonDays": k.setting("SOON_DAYS", 2)}
    hires = k.sheet_rows("Read new hires", sheet, "Hires")
    tasks = k.sheet_rows("Read task template", sheet, "Template")
    log = k.sheet_rows("Read task log", sheet, "Tasks")
    now = k.now()
    url = "https://date.nager.at/api/v3/PublicHolidays"
    this_year = k.fetch("Fetch holidays this year", "GET", f"{url}/{now[:4]}/{country}")
    next_year = k.fetch("Fetch holidays next year", "GET", f"{url}/{int(now[:4]) + 1}/{country}")
    holidays = [h["date"] for h in [*this_year, *next_year] if h["global"] and "Public" in h["types"]]
    return {"now": now, "today": now[:10], "hires": [h for h in hires if h.get("hireId")], "tasks": [t for t in tasks if t.get("taskId")],
            "log": [r for r in log if r.get("hireId")], "holidays": holidays, "settings": settings}


# Decide

def split(value):
    return [s for s in (x.strip() for x in str(value or "").split(",")) if s]


def yes(value):
    return value is True or str(value).lower() == "yes"


def parse(text):
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(text)):
        return None
    try:
        return date.fromisoformat(text)
    except ValueError:
        return None


class Calendar:
    def __init__(self, holidays):
        self.holidays = set(holidays)

    def working(self, day):
        return day.weekday() < 5 and day.isoformat() not in self.holidays

    def add(self, day, n):
        left = abs(n)
        while left:
            day += timedelta(days=1 if n > 0 else -1)
            left -= self.working(day)
        return day


def valid_email(email):
    return bool(re.fullmatch(r'[^\s,;<>"]+@[^\s,;<>"]+\.[^\s,;<>"]+', email))


def entry(hire, task, due):
    return {"hireId": hire["hireId"], "name": hire["name"], "taskId": task["taskId"], "title": task["title"], "owner": task["owner"], "due": due}


def withdraw(out, hire, tasks, state, today):
    for t in tasks:
        s = state.get((hire["hireId"], t["taskId"]))
        if yes(t.get("sensitive")) and s in ("open", "done"):
            out["revoke"].append(entry(hire, t, today))
        elif s == "open":
            out["cancel"].append(entry(hire, t, today))


def plan_hire(out, hire, data, state, calendar):
    start = parse(hire.get("startDate"))
    if not start:
        out["problems"].append(f"{hire['hireId']}: start date \"{hire.get('startDate')}\" is not a YYYY-MM-DD date")
        return
    today, tasks, settings = date.fromisoformat(data["today"]), data["tasks"], data["settings"]
    mine = [t for t in tasks if t["appliesTo"] == "*" or any(a in (hire.get("role"), hire.get("employment")) for a in split(t["appliesTo"]))]
    soon = today >= calendar.add(start, -settings["soonDays"])
    welcome = []
    for t in mine:
        due = calendar.add(start, int(t["offsetDays"]))
        s, depends = state.get((hire["hireId"], t["taskId"])), t.get("dependsOn")
        if s in ("done", "cancelled", "revoke_requested"):
            continue
        if depends and not any(x["taskId"] == depends for x in tasks):
            out["problems"].append(f"{t['taskId']}: depends on unknown task {depends}")
            continue
        waiting = bool(depends) and any(x["taskId"] == depends for x in mine) and state.get((hire["hireId"], depends)) != "done"
        item = entry(hire, t, due.isoformat())
        if yes(t.get("blocking")) and soon and due <= today:
            why = "not done" if s == "open" else f"waiting for {depends}" if waiting else "not started"
            out["escalations"].append({**item, "why": why})
        elif s == "open" and due < today:
            out["reminders"].append(item)
        if s == "open" or waiting or today < calendar.add(due, -settings["leadDays"]):
            continue
        if yes(t.get("sensitive")):
            out["approvals"].append(item)
        elif t["owner"] == "hire":
            welcome.append(item)
        else:
            out["managerTasks" if t["owner"] == "manager" else "tickets"].append(item)
    if not welcome:
        return
    email = str(hire.get("personalEmail") or "").strip()
    if not valid_email(email):
        out["problems"].append(f"{hire['hireId']}: no usable personal email, so {len(welcome)} task(s) were not sent")
        return
    listed = [f"- {w['title']} (by {w['due']})" for w in welcome]
    out["welcome"].append({"hireId": hire["hireId"], "email": email, "subject": f"Before your first day on {hire['startDate']}",
                           "text": "\n".join([f"Hello {hire['name']},", "", "Please do the following:", *listed, "", "Reply to this email if anything is unclear."])})
    out["welcomeRows"].extend(welcome)


def run(data):
    calendar = Calendar(data["holidays"])
    out = {"status": "closed_day", "loggedAt": data["now"], **{name: [] for name in [*LISTS, "welcomeRows"]}}
    is_open = calendar.working(date.fromisoformat(data["today"]))
    state = {(r["hireId"], r["taskId"]): r["status"] for r in data["log"]}
    for hire in data["hires"] if is_open else []:
        if hire.get("status") == "withdrawn":
            withdraw(out, hire, data["tasks"], state, data["today"])
        elif hire.get("status") == "active":
            plan_hire(out, hire, data, state, calendar)

    def lines(items, tail):
        return "\n".join(f"- {i['name']} ({i['hireId']}): {i['title']}{tail(i)}" for i in items)

    out["status"] = "closed_day" if not is_open else "work" if any(out[name] for name in LISTS) else "nothing"
    out["approvalText"] = f"Access requests for new hires:\n{lines(out['approvals'], lambda i: f', needed by {i['due']}')}\nOpen these tickets?"
    out["managerText"] = f"Manager tasks for new hires:\n{lines(out['managerTasks'], lambda i: f', by {i['due']}')}"
    out["reminderText"] = f"Overdue onboarding tasks:\n{lines(out['reminders'], lambda i: f' ({i['owner']}), was due {i['due']}')}"
    out["escalationText"] = f"Blocking tasks for people who start now:\n{lines(out['escalations'], lambda i: f', {i['why']}, due {i['due']}')}"
    out["problemText"] = "Onboarding data problems:\n" + "\n".join(f"- {p}" for p in out["problems"])
    return out


# Act

def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    channels = {name: k.setting(env, default) for name, env, default in [
        ("hr", "HR_CHANNEL", "#people-ops"), ("ops", "OPS_CHANNEL", "#onboarding"), ("lead", "LEAD_CHANNEL", "#people-leads"), ("it", "IT_CHANNEL", "#it-approvals")]}

    def log(step, items, status):
        k.sheet_append(step, sheet, "Tasks", LOG, [{"loggedAt": data["now"], "hireId": i["hireId"], "taskId": i["taskId"], "status": status, "due": i["due"]} for i in items])

    def ticket(step, item, summary, description):
        fields = {"project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                  "summary": f"{summary}{item['title']} for {item['name']} [{item['hireId']}/{item['taskId']}]",
                  "description": {"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [{"type": "text", "text": description}]}]}}
        k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/3/issue", {"fields": fields}, auth="basic:JIRA_EMAIL:JIRA_API_TOKEN")

    for t in out["tickets"]:
        ticket("Open task ticket", t, "", f"Owner: {t['owner']}. Due {t['due']}.")
    log("Log ticket tasks", out["tickets"], "open")
    for w in out["welcome"]:
        k.gmail("Email new hire", w["email"], w["subject"], w["text"])
    log("Log emailed tasks", out["welcomeRows"], "open")
    if out["managerTasks"]:
        k.slack("Post manager tasks", channels["ops"], out["managerText"])
        log("Log manager tasks", out["managerTasks"], "open")
    if out["approvals"]:
        if k.approval("Ask IT lead", channels["it"], out["approvalText"]):
            for a in out["approvals"]:
                ticket("Open access ticket", a, "", f"Approved access request. Due {a['due']}.")
            log("Log access tasks", out["approvals"], "open")
        else:
            k.slack("Say access is held", channels["hr"], "Access tickets were not approved and were not opened. They will be asked again on the next working day.")
    if out["reminders"]:
        k.slack("Remind owners", channels["ops"], out["reminderText"])
    if out["escalations"]:
        k.slack("Alert people lead", channels["lead"], out["escalationText"])
    if out["problems"]:
        k.slack("Report data problems", channels["hr"], out["problemText"])
    log("Log cancelled tasks", out["cancel"], "cancelled")
    for r in out["revoke"]:
        ticket("Open revoke ticket", r, "Remove access: ", "The offer was withdrawn. Check what was granted and remove it.")
    log("Log revoke requests", out["revoke"], "revoke_requested")


if __name__ == "__main__":
    adesk.main(build_input, run, act)
