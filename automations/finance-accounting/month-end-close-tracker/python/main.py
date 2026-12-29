"""Run the month-end close: who can work now, what the ledger says, when it will be finished. See ../README.md."""
import math
import re
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

RUN_COLUMNS = ["period", "on", "workday", "done", "tasks", "forecast", "outcome"]
STATUS_COLUMNS = ["period", "taskId", "status", "by", "on", "note"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def number(value):
    try: return float(value or 0)
    except ValueError: return 0


def xero(k, step, path, query=None):
    return k.fetch(step, "GET", f"https://api.xero.com/api.xro/2.0/{path}", headers={"xero-tenant-id": k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID")}, query=query, auth="bearer:XERO_ACCESS_TOKEN")


def ledger_evidence(k, period, period_end):
    y, m, d = map(int, period_end.split("-"))
    report = xero(k, "Read trial balance", "Reports/TrialBalance", {"date": period_end})["Reports"][0]
    drafts = xero(k, "Read unapproved invoices", "Invoices", {"where": f"Date<=DateTime({y},{m},{d})", "Statuses": "DRAFT,SUBMITTED", "page": 1, "pageSize": 1000})["Invoices"]
    first = ",".join(str(int(p)) for p in period.split("-"))
    bank = xero(k, "Read bank transactions", "BankTransactions", {
        "where": f'Status=="AUTHORISED" AND IsReconciled==false AND Date>=DateTime({first},1) AND Date<=DateTime({y},{m},{d})', "page": 1, "pageSize": 1000})["BankTransactions"]
    # Cells: account, debit, credit, debit for the year, credit for the year.
    accounts = [(r["Cells"][0]["Value"], float(r["Cells"][3]["Value"] or 0) - float(r["Cells"][4]["Value"] or 0))
                for section in report["Rows"] for r in section.get("Rows", []) if r["RowType"] == "Row"]
    code = f"({k.setting('SUSPENSE_CODE', '850')})"
    return {"suspense": rnd(sum(b for name, b in accounts if name.endswith(code)), 2), "difference": rnd(sum(b for _, b in accounts), 2),
            "drafts": len(drafts), "unreconciled": sum(not b["IsReconciled"] for b in bank)}


def build_input(k):
    now = k.now()
    today = date.fromisoformat(now[:10])
    region = k.setting("REGION", "GB-ENG")
    holidays = k.fetch("Read public holidays", "GET", f"https://date.nager.at/api/v3/PublicHolidays/{today.year}/{k.setting('COUNTRY', 'GB')}")
    off = {h["date"] for h in holidays if "Public" in h["types"] and (h["global"] or region in h["counties"])}
    works = lambda d: d.weekday() < 5 and d.isoformat() not in off
    if not works(today): k.stop("Not a working day")
    workday = sum(works(today.replace(day=n)) for n in range(1, today.day + 1))
    period_end = (today.replace(day=1) - timedelta(days=1)).isoformat()
    period = period_end[:7]

    runs = [r for r in k.sheet_rows("Read run log", sheet(k), "Runs") if r.get("period") == period]
    if any(r["outcome"] == "closed" for r in runs): k.stop(f"{period} is already closed")
    listed = [t for t in k.sheet_rows("Read task list", sheet(k), "Tasks") if t.get("id")]
    status = {r["taskId"]: r["status"] for r in k.sheet_rows("Read task status", sheet(k), "Status") if r.get("taskId") and r["period"] == period}  # the last row counts
    evidence = ledger_evidence(k, period, period_end)
    lock = re.search(r"/Date\((-?\d+)", xero(k, "Read lock date", "Organisation")["Organisations"][0].get("PeriodLockDate") or "")
    tasks = [{"id": t["id"], "name": t["name"], "owner": t.get("owner") or "", "dueWorkday": number(t.get("dueWorkday")), "days": number(t.get("days")),
              "dependsOn": [d.strip() for d in str(t.get("dependsOn") or "").split(",") if d.strip()], "check": t.get("check") or "",
              "status": "done" if status.get(t["id"]) == "done" else "open"} for t in listed]
    return {"now": now, "today": now[:10], "period": period, "periodEnd": period_end, "workday": workday, "targetWorkday": k.setting("TARGET_WORKDAY", 5), "tasks": tasks, "evidence": evidence,
            "lockDate": datetime.fromtimestamp(int(lock[1]) / 1000, timezone.utc).date().isoformat() if lock else None,
            "previous": {"outcome": runs[-1]["outcome"], "forecast": int(number(runs[-1].get("forecast"))) or None} if runs else None}


# Decide

# What the ledger says about a task that somebody calls done. None means that nothing speaks against it.
CHECKS = {
    "suspense": lambda e: f"the suspense account still holds {e['suspense']:.2f}" if abs(e["suspense"]) >= 0.005 else None,
    "drafts": lambda e: f"{e['drafts']} invoice(s) or bill(s) dated in the period are still draft or awaiting approval" if e["drafts"] else None,
    "bank": lambda e: f"{e['unreconciled']} bank transaction(s) in the period are not reconciled" if e["unreconciled"] else None,
    "balance": lambda e: f"the trial balance is out by {e['difference']:.2f}" if abs(e["difference"]) >= 0.005 else None,
}


def in_order(tasks):
    """Orders tasks so that each comes after everything it depends on. Tasks in a loop never get a place."""
    placed, has, grew = [], set(), True
    while grew:
        grew = False
        for t in tasks:
            if t["id"] not in has and has.issuperset(t["dependsOn"]):
                placed.append(t)
                has.add(t["id"])
                grew = True
    return placed


def plan_errors(tasks):
    if not tasks: return ["the Tasks tab is empty"]
    errors, ids = [], [t["id"] for t in tasks]
    for i, t in enumerate(tasks):
        if ids.index(t["id"]) != i: errors.append(f"{t['id']} is listed twice")
        if not t["owner"]: errors.append(f"{t['id']} has no owner")
        if t["days"] <= 0 or t["dueWorkday"] < 1: errors.append(f"{t['id']} needs a duration above 0 and a due workday from 1")
        if t["check"] and t["check"] not in CHECKS: errors.append(f"{t['id']} names the unknown check \"{t['check']}\"")
        errors += [f"{t['id']} waits for {d}, which does not exist" for d in t["dependsOn"] if d not in ids]
    if not errors:
        placed = {t["id"] for t in in_order(tasks)}
        if len(placed) < len(tasks): errors.append(f"these tasks wait for each other: {', '.join(i for i in ids if i not in placed)}")
    return errors


def forecast_close(open_tasks, workday):
    """The day on which the last task ends, and the tasks that set it."""
    end, after = {}, {t["id"]: 0 for t in open_tasks}
    for t in open_tasks: end[t["id"]] = rnd(max([workday - 1, *(end.get(d, 0) for d in t["dependsOn"])]) + t["days"], 2)
    for t in reversed(open_tasks):
        for d in t["dependsOn"]:
            if d in after: after[d] = max(after[d], rnd(after[t["id"]] + t["days"], 2))
    last = max(end.values(), default=0)
    return (math.ceil(last) if open_tasks else None), [i for i in end if rnd(end[i] + after[i], 2) >= last]


def run(data):
    period, workday, target, tasks, previous = (data[f] for f in ("period", "workday", "targetWorkday", "tasks", "previous"))
    errors = plan_errors(tasks)
    head = f"Close of {period}, workday {workday} (target {target})"
    if errors:
        return {"stage": "plan", "doneCount": 0, "taskCount": len(tasks), "forecast": None, "critical": [], "reopened": [], "owners": [], "escalate": False, "escalation": "",
                "board": "\n".join([f"{head}: the task list cannot be used.", *(f"- {e}" for e in errors)])}

    order, finished, reasons, reopened = in_order(tasks), set(), {}, []
    for t in order:
        if t["status"] != "done": continue
        early = [d for d in t["dependsOn"] if d not in finished]
        problem = (CHECKS[t["check"]](data["evidence"]) if t["check"] else None) or (f"it was signed off before {', '.join(early)}" if early else None)
        if problem:
            reasons[t["id"]] = problem
            reopened.append({"taskId": t["id"], "name": t["name"], "owner": t["owner"], "reason": problem})
        else: finished.add(t["id"])

    todo = [t for t in order if t["id"] not in finished]
    forecast, critical = forecast_close(todo, workday)
    locked = data["lockDate"] is not None and data["lockDate"] >= data["periodEnd"]
    signed = previous is not None and previous["outcome"] in ("signed off", "waiting for lock")
    late_by = lambda t: max(0, workday - t["dueWorkday"])
    ready = [t for t in todo if finished.issuperset(t["dependsOn"])]

    def describe(t):
        marks = [f"due workday {num(t['dueWorkday'])}"]
        if late_by(t): marks.append(f"{num(late_by(t))} day(s) late")
        if t["id"] in critical: marks.append("sets the closing date")
        if t["id"] in reasons: marks.append(f"reopened: {reasons[t['id']]}")
        return f"- {t['id']} {t['name']}: {', '.join(marks)}"

    owners = []
    for owner in dict.fromkeys(t["owner"] for t in ready):
        mine = [t for t in ready if t["owner"] == owner]
        ids = {t["id"] for t in mine}
        blocked = [f"{t['name']} ({t['owner']})" for t in todo if t["owner"] != owner and ids.intersection(t["dependsOn"])]
        text = [f"You can work on these tasks now for the close of {period}:", *map(describe, mine), *(["", f"Waiting for you: {', '.join(blocked)}."] if blocked else []),
                "", 'Add a row with status "done" in the Status tab when you finish one.']
        owners.append({"owner": owner, "taskIds": [t["id"] for t in mine], "text": "\n".join(text)})

    stuck = [t["id"] for t in ready if t["id"] in critical and late_by(t) >= 2]
    slipped = forecast is not None and forecast > target and forecast != (previous or {}).get("forecast")
    escalate = slipped or bool(stuck)
    by_id = {t["id"]: t for t in tasks}
    chain = [f"- {i} {by_id[i]['name']}, {by_id[i]['owner']}, {num(by_id[i]['days'])} day(s)" for i in critical]
    escalation = [f"The close of {period} is heading for workday {forecast}. The target is {target}.", "These tasks set the date:", *chain, *([f"Late by 2 days or more: {', '.join(stuck)}."] if stuck else [])]
    waiting = [f"- {t['id']} {t['name']}: needs {', '.join(d for d in t['dependsOn'] if d not in finished)}" for t in todo if t not in ready]
    board = [f"{head}: {len(finished)} of {len(tasks)} tasks done.{f' Forecast: workday {forecast}.' if todo else ''}"]
    if locked and todo: board.append(f"The books are already locked to {data['lockDate']}, but tasks are open.")
    if ready: board += ["Can be done now:", *(f"{describe(t)} ({t['owner']})" for t in ready)]
    if waiting: board += ["Waiting:", *waiting]
    return {"stage": "working" if todo else "closed" if locked else "lock" if signed else "signoff", "doneCount": len(finished), "taskCount": len(tasks), "forecast": forecast, "critical": critical,
            "reopened": reopened, "owners": owners, "escalate": escalate, "board": "\n".join(board), "escalation": "\n".join(escalation) if escalate else ""}


# Act

def act(k, data, out):
    period, today, stage = data["period"], data["today"], out["stage"]
    channel, controller = k.setting("SLACK_CHANNEL", "#month-end"), k.setting("CONTROLLER_EMAIL", "controller@example.com")
    log = lambda step, outcome, **more: k.sheet_append(step, sheet(k), "Runs", RUN_COLUMNS, [
        {"period": period, "on": today, "workday": data["workday"], "done": out["doneCount"], "tasks": out["taskCount"], **more, "outcome": outcome}])
    ask_for_lock = lambda: k.gmail("Ask to set the lock date", controller, f"Please lock {period} in Xero",
        f"The close of {period} is signed off. Please set the lock date in Xero to {data['periodEnd']}. The next run reads the lock date and marks the period as closed.")

    if stage == "plan": k.gmail("Report plan errors", controller, f"The close plan for {period} has errors", out["board"])
    elif stage == "closed":
        k.slack("Announce the close", channel, f":lock: {period} is closed and locked on workday {data['workday']}. The target was workday {data['targetWorkday']}.")
        log("Log close", "closed")
    elif stage == "lock":
        ask_for_lock()
        log("Log missing lock", "waiting for lock")
    elif stage == "signoff":
        if k.approval("Ask for sign-off", channel, f"{out['board']}\nThe ledger checks agree. Controller, do you sign off {period}?"):
            log("Log sign-off", "signed off")
            ask_for_lock()
        else:
            k.slack("Report no sign-off", channel, f"{period} was not signed off. Reopen the task that needs work in the Status tab. The question comes back on the next working day.")
            log("Log no sign-off", "not signed off")
    else:
        k.slack("Post the board", channel, out["board"])
        for r in out["reopened"]:
            k.sheet_append("Reopen task", sheet(k), "Status", STATUS_COLUMNS, [{"period": period, "taskId": r["taskId"], "status": "reopened", "by": "close tracker", "on": today, "note": r["reason"]}])
        for o in out["owners"]: k.gmail("Email owner", o["owner"], f"Month-end close {period}: {len(o['taskIds'])} task(s) for you today", o["text"])
        if out["escalate"]: k.gmail("Email controller", controller, f"The close of {period} is heading for workday {out['forecast']}", out["escalation"])
        log("Log working day", "working", forecast=out["forecast"])


if __name__ == "__main__":
    main(build_input, run, act)
