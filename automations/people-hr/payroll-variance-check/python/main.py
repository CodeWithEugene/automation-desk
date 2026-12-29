"""Payroll variance check before approval. See ../README.md."""
import math
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num

FINDING_COLUMNS = ["payrollId", "severity", "employeeId", "code", "message", "loggedAt"]
SNAPSHOT_COLUMNS = ["employeeId", "fingerprint", "checkedAt"]
LOG_COLUMNS = ["signature", "payrollId", "result", "loggedAt"]
PAGE = 100


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def choose(drafts, processed, today):
    """The next draft due, and the last processed run on the same pay schedule."""
    due = sorted((p for p in drafts if p["check_date"] >= today), key=lambda p: (p["check_date"], p["payroll_uuid"]))
    if not due: return None
    draft = due[0]
    schedule = draft["pay_period"]["pay_schedule_uuid"]
    earlier = sorted((p for p in processed if p["pay_period"]["pay_schedule_uuid"] == schedule and p["check_date"] < draft["check_date"]), key=lambda p: (p["check_date"], p["payroll_uuid"]))
    return (draft, earlier[-1]) if earlier else None


def build_input(k):
    now = k.now()
    company = k.setting("GUSTO_COMPANY_ID", "company-uuid-example")
    base, auth = "https://api.gusto.com/v1", "bearer:GUSTO_ACCESS_TOKEN"
    since = (date.fromisoformat(now[:10]) - timedelta(days=100)).isoformat()

    def get(step, url, **kw): return k.fetch(step, "GET", base + url, auth=auth, **kw)

    drafts = get("List draft payrolls", f"/companies/{company}/payrolls", query={"processing_statuses": "unprocessed", "per": "100"})
    processed = get("List processed payrolls", f"/companies/{company}/payrolls", query={"processing_statuses": "processed", "start_date": since, "per": "100"})
    chosen = choose(drafts, processed, now[:10])
    checked = [r["signature"] for r in k.sheet_rows("Read check log", sheet(k), "Checks") if r.get("signature")]
    if not chosen: k.stop("No calculated draft with an earlier run to compare against")
    draft = get("Read draft payroll", f"/companies/{company}/payrolls/{chosen[0]['payroll_uuid']}")
    before = get("Read last payroll", f"/companies/{company}/payrolls/{chosen[1]['payroll_uuid']}")
    employees = get("Read employees", f"/companies/{company}/employees", query={"per": "100"})
    changes = k.sheet_rows("Read approved changes", sheet(k), "Changes")
    snapshot = k.sheet_rows("Read bank snapshot", sheet(k), "Banks")
    people = {}
    for e in employees:
        gone = sorted(t["effective_date"] for t in e.get("terminations") or [] if t.get("effective_date"))
        people[e["uuid"]] = {"name": f"{e['first_name']} {e['last_name']}", "terminatedOn": gone[-1] if gone and e.get("terminated") else None}
    accounts = []
    for c in draft["employee_compensations"]:
        found = get("Read bank accounts", f"/employees/{c['employee_uuid']}/bank_accounts")
        accounts += [{"employeeId": a["employee_uuid"], "id": a["uuid"], "routing": a["routing_number"], "last": a["hidden_account_number"]} for a in found if a["employee_uuid"] == c["employee_uuid"]]
    nobody = {"name": "", "terminatedOn": None}
    return {
        "now": now,
        "payroll": {"id": chosen[0]["payroll_uuid"], "periodStart": draft["pay_period"]["start_date"], "periodEnd": draft["pay_period"]["end_date"], "checkDate": draft["check_date"],
                    "truncated": max(len(draft["employee_compensations"]), len(employees)) >= PAGE},
        "lines": [{"employeeId": c["employee_uuid"], "name": people.get(c["employee_uuid"], nobody)["name"], "known": c["employee_uuid"] in people,
                   "terminatedOn": people.get(c["employee_uuid"], nobody)["terminatedOn"], "excluded": bool(c.get("excluded")), "gross": float(c.get("gross_pay") or 0),
                   "overtimeHours": sum(float(h["hours"]) for h in c.get("hourly_compensations") or [] if "overtime" in h["name"].lower())} for c in draft["employee_compensations"]],
        "previous": [{"employeeId": c["employee_uuid"], "gross": float(c.get("gross_pay") or 0), "name": people.get(c["employee_uuid"], nobody)["name"],
                      "terminatedOn": people.get(c["employee_uuid"], nobody)["terminatedOn"]} for c in before["employee_compensations"] if not c.get("excluded")],
        "changes": [{key: str(r.get(key) or "") if key != "amount" else float(r.get(key) or 0) for key in ("employeeId", "type", "amount", "periodEnd", "enteredBy", "approvedBy")}
                    for r in changes if r.get("employeeId")],
        "accounts": accounts,
        "snapshot": [{key: r[key] for key in SNAPSHOT_COLUMNS} for r in snapshot if r.get("employeeId")],
        "checked": checked,
        "settings": {"minDifference": k.setting("MIN_DIFFERENCE", 100), "reviewPct": k.setting("REVIEW_PCT", 10), "blockPct": k.setting("BLOCK_PCT", 30),
                     "totalPct": k.setting("TOTAL_PCT", 5), "overtimeHours": k.setting("OVERTIME_HOURS", 40)}}


# Decide

def cents(v): return math.floor(float(v) * 100 + 0.5)


def money(c): return f"{c / 100:.2f}"


def round1(n): return math.floor((n + sys.float_info.epsilon) * 10 + 0.5) / 10


def run(data):
    payroll, cfg, now = data["payroll"], data["settings"], data["now"]
    lines, previous, accounts = data["lines"], data["previous"], data["accounts"]
    findings = []

    def find(severity, employee, name, code, message): findings.append({"severity": severity, "employeeId": employee, "name": name, "code": code, "message": message})

    for_run = [c for c in data["changes"] if c["periodEnd"] == payroll["periodEnd"]]
    # A change counts only when a second person approved it.
    approved = [c for c in for_run if c["approvedBy"] and c["approvedBy"] != c["enteredBy"]]

    def has(employee, kind): return any(c["employeeId"] == employee and c["type"] == kind for c in approved)

    paid = [x for x in lines if not x["excluded"]]
    before = {p["employeeId"]: cents(p["gross"]) for p in previous}

    def name_of(employee): return next((x["name"] for x in lines if x["employeeId"] == employee), None) or employee

    if payroll["truncated"]: find("block", "", "", "truncated", "A list came back at the page limit, so part of the payroll was not checked.")
    for c in for_run:
        if c not in approved: find("review", c["employeeId"], name_of(c["employeeId"]), "self-approved", f"The {c['type']} change was not approved by a second person, so it explains nothing.")

    for x in paid:
        employee, gross, name = x["employeeId"], cents(x["gross"]), x["name"] or x["employeeId"]
        if not x["known"]: find("block", employee, name, "unknown", "Paid, but there is no employee record.")
        if x["terminatedOn"] and x["terminatedOn"] < payroll["periodStart"] and not has(employee, "termination_pay"):
            find("block", employee, name, "terminated", f"Left on {x['terminatedOn']}, before this pay period, and is still being paid {money(gross)}.")
        if gross <= 0: find("review", employee, name, "zero", "Included with zero pay.")
        if x["overtimeHours"] > cfg["overtimeHours"]: find("review", employee, name, "overtime", f"{num(x['overtimeHours'])} overtime hours in the period.")
        if employee not in before:
            if not has(employee, "new_hire"): find("block", employee, name, "new", f"New on the payroll at {money(gross)} with no approved hire.")
            continue
        prev = before[employee]
        explained = sum(cents(c["amount"]) for c in approved if c["employeeId"] == employee and c["type"] in ("raise", "bonus", "unpaid_leave", "other"))
        off = gross - prev - explained
        if abs(off) > cents(cfg["minDifference"]) and abs(off) * 100 > cfg["reviewPct"] * prev:
            note = f" Approved changes account for {money(explained)}." if explained else ""
            find("block" if abs(off) * 100 > cfg["blockPct"] * prev else "review", employee, name, "variance",
                 f"Gross went from {money(prev)} to {money(gross)}; {money(off)} is unexplained.{note}")

    for p in previous:
        if cents(p["gross"]) <= 0 or any(x["employeeId"] == p["employeeId"] for x in paid) or has(p["employeeId"], "unpaid_leave"): continue
        if not p["terminatedOn"]: find("review", p["employeeId"], p["name"] or p["employeeId"], "missing", f"Was paid {money(cents(p['gross']))} last run and is not being paid now.")

    # Account ids reveal a replaced account; routing plus visible digits reveal two people sharing one.
    paid_ids = {x["employeeId"] for x in paid}

    def mine(employee): return " ".join(sorted(f"{a['id']}:{a['routing']}:{a['last']}" for a in accounts if a["employeeId"] == employee))

    last = {s["employeeId"]: s["fingerprint"] for s in sorted(data["snapshot"], key=lambda s: s["checkedAt"])}
    for x in paid:
        employee, name = x["employeeId"], x["name"] or x["employeeId"]
        if employee in last and last[employee] != mine(employee) and not has(employee, "bank"):
            find("block", employee, name, "bank-changed", "Bank details changed since the last check with no approved bank change.")
        if any(a["employeeId"] == employee and any(b["employeeId"] != employee and b["employeeId"] in paid_ids and b["routing"] == a["routing"] and b["last"] == a["last"] for b in accounts) for a in accounts):
            find("review", employee, name, "shared-account", "Routing number and visible account digits match another person on this run.")

    total = sum(cents(x["gross"]) for x in paid)
    prev_total = sum(cents(p["gross"]) for p in previous)
    change = round1((total - prev_total) / prev_total * 100) if prev_total else None
    if prev_total and abs(total - prev_total) * 100 > cfg["totalPct"] * prev_total:
        find("review", "", "", "total", f"Total gross moved {num(change)}%, from {money(prev_total)} to {money(total)}.")

    findings.sort(key=lambda f: f"{0 if f['severity'] == 'block' else 1}|{f['employeeId']}|{f['code']}|{f['message']}")
    signature = "|".join([payroll["id"], str(total), str(len(paid)), *(f"{f['employeeId']}:{f['code']}" for f in findings)])
    verdict = "blocked" if any(f["severity"] == "block" for f in findings) else "review" if findings else "clean"
    moved = "" if change is None else f", {num(change)}% on the last run"
    report = "\n".join([f"Payroll for {payroll['checkDate']} ({payroll['periodStart']} to {payroll['periodEnd']}): {verdict}.", f"{len(paid)} people, gross {money(total)}{moved}.",
                        *(f"- [{f['severity']}] {f['name'] + ': ' if f['name'] else ''}{f['message']}" for f in findings)])
    return {"status": "unchanged" if signature in data["checked"] else verdict, "payrollId": payroll["id"], "checkDate": payroll["checkDate"], "signature": signature,
            "total": total / 100, "previousTotal": prev_total / 100, "changePct": change, "findings": findings, "report": report,
            "findingRows": [{"payrollId": payroll["id"], "severity": f["severity"], "employeeId": f["employeeId"], "code": f["code"], "message": f["message"], "loggedAt": now} for f in findings],
            "snapshot": [{"employeeId": x["employeeId"], "fingerprint": mine(x["employeeId"]), "checkedAt": now} for x in paid]}


# Act

def act(k, data, out):
    if out["status"] == "unchanged": return
    channel = k.setting("PAYROLL_CHANNEL", "#payroll")

    def log(step, result): k.sheet_append(step, sheet(k), "Checks", LOG_COLUMNS, [{"signature": out["signature"], "payrollId": out["payrollId"], "result": result, "loggedAt": data["now"]}])

    def ticket(step, summary):
        k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": out["report"]}})

    k.sheet_append("Record findings", sheet(k), "Findings", FINDING_COLUMNS, out["findingRows"])
    if out["status"] == "blocked":
        k.slack("Stop the run", channel, f":octagonal_sign: Do not submit yet.\n{out['report']}")
        k.gmail("Email finance", k.setting("FINANCE_EMAIL", "finance@example.com"), f"Payroll {out['checkDate']} is blocked", out["report"])
        ticket("Open blocker ticket", f"Payroll {out['checkDate']} blocked by checks")
        log("Log blocked run", "blocked")
        return
    if out["status"] == "review":
        if not k.approval("Second reviewer", channel, f"{out['report']}\n\nHave you checked each line, and may this run be submitted?"):
            ticket("Open hold ticket", f"Payroll {out['checkDate']} held by reviewer")
            log("Log held run", "held")
            return
    else:
        k.slack("Report clean run", channel, out["report"])
    k.sheet_append("Store bank snapshot", sheet(k), "Banks", SNAPSHOT_COLUMNS, out["snapshot"])
    log("Log passed run", "passed")


if __name__ == "__main__":
    main(build_input, run, act)
