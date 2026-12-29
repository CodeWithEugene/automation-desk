"""Rolling 13-week cash forecast from Xero. See ../README.md."""
import re
import sys
from calendar import monthrange
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

WEEKS = 13
STEP = {"once": None, "week": (7, 0), "2 weeks": (14, 0), "month": (0, 1), "quarter": (0, 3), "year": (0, 12)}  # days, months
XERO, XERO_AUTH = "https://api.xero.com/api.xro/2.0", "bearer:XERO_ACCESS_TOKEN"
FORECAST_COLUMNS = ["madeOn", "weekOf", "receipts", "payments", "closing", "closingIfLate"]
DEFERRAL_COLUMNS = ["weekStart", "bill", "contact", "amount", "from", "to", "decision"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def tenant(k): return {"xero-tenant-id": k.setting("XERO_TENANT_ID", "YOUR_XERO_TENANT_ID")}
def show(n): return f"{rnd(n):,}"


# Collect

def xero_date(value):
    """Xero writes dates as /Date(1764547200000+0000)/."""
    ms = re.search(r"/Date\((-?\d+)", value or "")
    return datetime.fromtimestamp(int(ms[1]) / 1000, timezone.utc).date().isoformat() if ms else None


def invoices(k, step, **query):
    """Every page. Xero gives 100 invoices a page."""
    out, page = [], 1
    while True:
        rows = k.fetch(step, "GET", f"{XERO}/Invoices", headers=tenant(k), query={**query, "order": "InvoiceID", "page": page}, auth=XERO_AUTH)["Invoices"]
        out += rows
        if len(rows) < 100: return out
        page += 1


def build_input(k):
    now = k.now()
    today = date.fromisoformat(now[:10])
    monday = today - timedelta(days=today.weekday())
    week_start, last_week = monday.isoformat(), (monday - timedelta(days=7)).isoformat()
    earlier = k.sheet_rows("Read earlier forecasts", sheet(k), "Forecasts")
    if any(r.get("madeOn") == week_start for r in earlier):
        k.slack("Say it exists", k.setting("FINANCE_CHANNEL", "#finance"), f"The cash forecast for the week of {week_start} already exists. Delete its rows in the Forecasts tab to make it again.")
        k.stop("The forecast already exists")
    said = [r for r in earlier if r.get("madeOn") == last_week and r["weekOf"] == last_week]  # what last week's run expected to have by now

    report = k.fetch("Read bank balances", "GET", f"{XERO}/Reports/BankSummary", headers=tenant(k), query={"fromDate": now[:10], "toDate": now[:10]}, auth=XERO_AUTH)
    bank = [{"name": r["Cells"][0]["Value"], "balance": float(r["Cells"][-1]["Value"])} for s in report["Reports"][0]["Rows"] for r in s.get("Rows", []) if r["RowType"] == "Row"]
    opened = [i for i in invoices(k, "Read open invoices and bills", Statuses="AUTHORISED") if i["AmountDue"] > 0 and i.get("DueDate")]
    since = monday - timedelta(days=180)
    paid = invoices(k, "Read paid invoices", Statuses="PAID", where=f'Type=="ACCREC" AND DueDate>=DateTime({since.year},{since.month},{since.day})')
    plan = k.sheet_rows("Read planned items", sheet(k), "Plan")
    terms = k.sheet_rows("Read supplier terms", sheet(k), "Suppliers")
    common = lambda i: {"contact": i["Contact"]["Name"], "amount": rnd(i["AmountDue"] / (i.get("CurrencyRate") or 1), 2), "dueDate": xero_date(i["DueDate"])}
    late = lambda i: (date.fromisoformat(xero_date(i["FullyPaidOnDate"])) - date.fromisoformat(xero_date(i["DueDate"]))).days
    return {
        "now": now, "weekStart": week_start, "currency": k.setting("CURRENCY", "USD"), "previous": {"closing": float(said[-1]["closing"])} if said else None, "bank": bank,
        "receivables": [{"number": i["InvoiceNumber"], **common(i), "expectedDate": xero_date(i.get("ExpectedPaymentDate"))} for i in opened if i["Type"] == "ACCREC"],
        "payables": [{"id": i["InvoiceID"], "number": i.get("InvoiceNumber") or i["InvoiceID"], **common(i), "plannedDate": xero_date(i.get("PlannedPaymentDate"))} for i in opened if i["Type"] == "ACCPAY"],
        "history": [{"contact": i["Contact"]["Name"], "daysLate": late(i)} for i in paid if i.get("DueDate") and i.get("FullyPaidOnDate")],
        "plan": [{"name": p["name"], "direction": p["direction"], "amount": float(p["amount"] or 0), "firstDate": p["firstDate"], "every": p["every"], "contact": p["contact"] or None} for p in plan if p.get("name")],
        "terms": [{"contact": t["contact"], "maxDeferDays": int(t["maxDeferDays"] or 0)} for t in terms if t.get("contact")],
        "settings": {"minimumCash": k.setting("MINIMUM_CASH", 50000), "doubtfulAfterDays": k.setting("DOUBTFUL_AFTER_DAYS", 90), "slipDays": k.setting("SLIP_DAYS", 10), "urgentWeeks": k.setting("URGENT_WEEKS", 4), "maxErrorPct": k.setting("MAX_ERROR_PCT", 15)}}


# Decide. Days are counted from the start of the forecast.

def usual_delay(rows):
    """Median days late, never early. None with fewer than 3 paid invoices."""
    if len(rows) < 3: return None
    v, m = sorted(r["daysLate"] for r in rows), len(rows) // 2
    return max(0, rnd(v[m] if len(v) % 2 else (v[m - 1] + v[m]) / 2))


def occurrences(item, start):
    first, step, out, i = date.fromisoformat(item["firstDate"]), STEP[item["every"]], [], 0
    while True:
        days, months = step or (0, 0)
        total = first.year * 12 + first.month - 1 + i * months  # same day of a later month, or its last day
        year, month = total // 12, total % 12 + 1
        day = (date(year, month, min(first.day, monthrange(year, month)[1])) - start).days + i * days
        if day >= WEEKS * 7: return out
        if day >= 0: out.append(day)
        if not step: return out
        i += 1


def project(opening, start, receipts, payments, slip=0, moved=None):
    """Weekly totals and the running balance. `slip` makes receipts later, `moved` gives bills a new pay day."""
    closing, weeks, moved = opening, [], moved or {}
    for w in range(WEEKS):
        came = rnd(sum((r["amount"] for r in receipts if (r["day"] + slip) // 7 == w), 0.0), 2)
        went = rnd(sum((p["amount"] for p in payments if moved.get(p.get("id"), p["day"]) // 7 == w), 0.0), 2)
        closing = rnd(closing + came - went, 2)
        weeks.append({"weekOf": (start + timedelta(days=w * 7)).isoformat(), "receipts": came, "payments": went, "closing": closing})
    return weeks


def check(bank, plan):
    problems = [] if bank else ["Xero returned no bank balances"]
    for p in plan:
        if p["every"] not in STEP: problems.append(f"{p['name']}: \"{p['every']}\" is not a known interval")
        if not p["amount"] > 0: problems.append(f"{p['name']}: the amount must be above 0")
        if not re.fullmatch(r"\d{4}-\d\d-\d\d", str(p["firstDate"])): problems.append(f"{p['name']}: the first date must look like 2026-01-31")
        if p["direction"] not in ("in", "out"): problems.append(f"{p['name']}: the direction must be in or out")
    return problems


def expected_receipts(receivables, history, start, cfg):
    """Customers pay when they usually pay, not when the invoice says."""
    receipts, doubtful, overdue = [], [], []
    for r in receivables:
        due = (date.fromisoformat(r["dueDate"]) - start).days
        if due < 0: overdue.append({"number": r["number"], "contact": r["contact"], "amount": r["amount"], "daysOverdue": -due})
        if -due > cfg["doubtfulAfterDays"]:
            doubtful.append(r)
            continue
        own = usual_delay([h for h in history if h["contact"] == r["contact"]])
        usual = due + (own if own is not None else usual_delay(history) or 0)
        promised = (date.fromisoformat(r["expectedDate"]) - start).days if r["expectedDate"] else -1
        receipts.append({"amount": r["amount"], "day": promised if promised >= 0 else usual if usual >= 0 else 7})
    return receipts, doubtful, overdue


def choose_deferrals(bills, terms, start, low, gap):
    """Move bills past the low week, largest first, and never later than the supplier accepts."""
    deferrals, moved, target = [], {}, (low + 1) * 7
    allowed = {t["contact"]: t["maxDeferDays"] for t in reversed(terms)}
    movable = [b for b in bills if b["contact"] in allowed and b["day"] < target <= b["day"] + allowed[b["contact"]]]
    iso = lambda n: (start + timedelta(days=n)).isoformat()
    for b in sorted(movable, key=lambda b: (-b["amount"], b["number"])):
        if gap <= 0: break
        moved[b["id"]] = target
        gap -= b["amount"]
        deferrals.append({"id": b["id"], "number": b["number"], "contact": b["contact"], "amount": b["amount"], "from": iso(b["day"]), "to": iso(target)})
    return deferrals, moved


def run(data):
    week_start, currency, cfg = data["weekStart"], data["currency"], data["settings"]
    start, floor = date.fromisoformat(week_start), cfg["minimumCash"]
    problems = check(data["bank"], data["plan"])
    if problems:
        listed = "\n".join(f"- {p}" for p in problems)
        return {"status": "blocked", "weekStart": week_start, "problems": problems, "weeks": [], "chase": [], "deferrals": [], "message": f"The cash forecast for the week of {week_start} was not made.\n{listed}"}

    receipts, doubtful, overdue = expected_receipts(data["receivables"], data["history"], start, cfg)
    bills = [{**b, "day": max(0, (date.fromisoformat(b["plannedDate"] or b["dueDate"]) - start).days)} for b in data["payables"]]
    payments = list(bills)
    for p in data["plan"]:
        for day in occurrences(p, start):
            if p["direction"] == "in": receipts.append({"amount": p["amount"], "day": day})
            # When the real bill has arrived, the planned one would count twice.
            elif not any(p["contact"] and b["contact"] == p["contact"] and abs(b["day"] - day) <= 10 for b in bills): payments.append({"amount": p["amount"], "day": day})

    opening = rnd(sum((b["balance"] for b in data["bank"]), 0.0), 2)
    base, stressed = project(opening, start, receipts, payments), project(opening, start, receipts, payments, cfg["slipDays"])
    lowest = lambda weeks: min(range(WEEKS), key=lambda i: weeks[i]["closing"])  # the earliest one on a tie
    low, late = base[lowest(base)], stressed[lowest(stressed)]
    breach = next((i for i, w in enumerate(base) if w["closing"] < floor), None)
    previous = data["previous"]
    error = rnd((opening / previous["closing"] - 1) * 100, 1) if previous and previous["closing"] > 0 else None
    unreliable = error is not None and abs(error) > cfg["maxErrorPct"]
    if breach is not None: status = "urgent" if breach < cfg["urgentWeeks"] else "act"
    else: status = "watch" if late["closing"] < floor or unreliable else "ok"

    deferrals, moved = choose_deferrals(bills, data["terms"], start, lowest(base), floor - low["closing"] if breach is not None else 0)
    after = project(opening, start, receipts, payments, 0, moved)
    low_after = after[lowest(after)]["closing"]
    chase = sorted(overdue, key=lambda r: (-r["amount"], r["number"]))[:10]
    doubtful_total = sum((r["amount"] for r in doubtful), 0.0)

    weeks = [{"madeOn": week_start, **w, "closingIfLate": s["closing"]} for w, s in zip(base, stressed)]
    message = [f"13-week cash forecast from {week_start}, in {currency}",
               f"Cash today: {show(opening)}. Lowest: {show(low['closing'])} in the week of {low['weekOf']}. If customers pay {cfg['slipDays']} days later: {show(late['closing'])} in the week of {late['weekOf']}. Floor: {show(floor)}."]
    if breach is not None: message.append(f"Cash falls below the floor in the week of {base[breach]['weekOf']}. The gap at the lowest point is {show(floor - low['closing'])}.")
    if error is not None: message.append(f"Cash today is {error:.1f}% away from last week's forecast{f', above the {cfg['maxErrorPct']}% limit. Find out what was missed' if unreliable else ''}.")
    if doubtful: message.append(f"Not counted: {len(doubtful)} invoice(s) worth {show(doubtful_total)}, more than {cfg['doubtfulAfterDays']} days overdue.")
    rows = [" | ".join([w["weekOf"], *(show(w[c]) for c in ("receipts", "payments", "closing", "closingIfLate"))]) for w in weeks]
    chased = "\n".join(f"- {c['number']}, {c['contact']}: {currency} {show(c['amount'])}, {c['daysOverdue']} days overdue" for c in chase)
    asked = "\n".join(f"- {d['number']}, {d['contact']}: {currency} {show(d['amount'])}, from {d['from']} to {d['to']}" for d in deferrals)
    return {
        "status": status, "weekStart": week_start, "problems": [], "opening": opening, "lowest": low["closing"], "lowestWeek": low["weekOf"], "lowestIfLate": late["closing"], "errorPct": error,
        "doubtfulTotal": rnd(doubtful_total, 2), "weeks": weeks, "chase": chase, "deferrals": deferrals, "lowAfter": low_after, "message": "\n".join(message),
        "table": "\n".join(["Week of | In | Out | Closing | Closing if late", *rows]), "chaseText": f"Overdue invoices to chase this week, largest first:\n{chased}",
        "askText": f"Move these supplier payments to protect cash?\n{asked}\nThe lowest balance would go from {show(low['closing'])} to {show(low_after)} (floor {show(floor)}). Agree the new dates with the suppliers first.",
    }


# Act

def open_issue(k, step, summary, text):
    k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": text}})


def move_bills(k, out):
    yes = k.approval("Ask to move payments", k.setting("MANAGEMENT_CHANNEL", "#management"), out["askText"])
    k.sheet_append("Log each decision", sheet(k), "Deferrals", DEFERRAL_COLUMNS, [
        {"weekStart": out["weekStart"], "bill": d["number"], "contact": d["contact"], "amount": d["amount"], "from": d["from"], "to": d["to"], "decision": "moved" if yes else "kept"} for d in out["deferrals"]])
    if not yes: return
    for d in out["deferrals"]:
        k.send("Set planned payment date", "POST", f"{XERO}/Invoices/{d['id']}", {"InvoiceID": d["id"], "PlannedPaymentDate": d["to"]}, headers=tenant(k), auth=XERO_AUTH)


def act(k, _data, out):
    finance, status, message = k.setting("FINANCE_CHANNEL", "#finance"), out["status"], out["message"]
    if status == "blocked":
        k.slack("Explain the gap", finance, f":warning: {message}")
        return open_issue(k, "Open data task", f"Fix cash forecast data, week of {out['weekStart']}", message)
    # A live run stops at the question, so it comes first here. The rerun with the answer then does the rest once.
    if out["deferrals"]: move_bills(k, out)
    if status == "ok": k.slack("Post weekly note", finance, message)
    elif status == "watch": k.slack("Post watch note", finance, f":eyes: Little room if payments slip or the forecast is off.\n{message}\n\n{out['table']}")
    else:
        if status == "urgent":
            k.gmail("Email directors", k.setting("DIRECTORS_EMAIL", "directors@example.com"), f"Cash falls below the floor within {k.setting('URGENT_WEEKS', 4)} weeks", f"{message}\n\n{out['table']}")
            open_issue(k, "Open cash meeting task", f"Hold a cash meeting this week, low point {out['lowestWeek']}", message)
        k.slack("Warn management", k.setting("MANAGEMENT_CHANNEL", "#management"), f":rotating_light: {message}\n\n{out['table']}")
    if status != "ok" and out["chase"]:
        k.gmail("Send chase list", k.setting("COLLECTIONS_EMAIL", "collections@example.com"), f"Invoices to chase, week of {out['weekStart']}", out["chaseText"])
    return k.sheet_append("Save the forecast", sheet(k), "Forecasts", FORECAST_COLUMNS, out["weeks"])  # last, so a failed run is repeated


if __name__ == "__main__":
    main(build_input, run, act)
