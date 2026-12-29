"""Chase overdue Xero invoices, one message per customer. See ../README.md."""
import re
import sys
from datetime import date, datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

XERO = "https://api.xero.com/api.xro/2.0"
LOG_COLUMNS = ["contactId", "name", "currency", "stage", "status", "route", "overdue", "sentOn", "reason"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def tenant(k): return {"xero-tenant-id": k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID")}


# Collect

def read(k, step, path, query=None, item=None):
    return k.fetch(step, "GET", f"{XERO}/{path}", headers=tenant(k), query=query, auth="bearer:XERO_ACCESS_TOKEN", item=item)


def page(k, step, path, where, **extra):
    rows = read(k, step, path, {"where": where, **extra, "page": 1, "pageSize": 1000})[path]
    if len(rows) >= 1000: raise SystemExit(f"{step} is cut off at 1000 rows")
    return rows


def ms_day(value):
    """Xero writes some dates only as /Date(1773100800000+0000)/."""
    m = re.search(r"/Date\((-?\d+)", value or "")
    return datetime.fromtimestamp(int(m[1]) / 1000, timezone.utc).date().isoformat() if m else None


def build_input(k):
    now = k.now()
    today = now[:10]
    y, m, d = map(int, today.split("-"))
    invoices = [{"id": i["InvoiceID"], "number": i["InvoiceNumber"], "contactId": i["Contact"]["ContactID"], "contact": i["Contact"]["Name"], "currency": i["CurrencyCode"],
                 "due": i["DueDateString"][:10], "amountDue": i["AmountDue"], "expected": ms_day(i.get("ExpectedPaymentDate"))}
                for i in page(k, "Read overdue invoices", "Invoices", f'Type=="ACCREC" AND AmountDue>0 AND DueDate<DateTime({y},{m},{d})', Statuses="AUTHORISED", order="DueDate ASC")]
    unallocated = [{"contactId": c["Contact"]["ContactID"], "currency": c["CurrencyCode"], "amount": c["RemainingCredit"]}
               for step, path, kind in (("Read credit notes", "CreditNotes", "ACCRECCREDIT"), ("Read overpayments", "Overpayments", "RECEIVE-OVERPAYMENT"), ("Read prepayments", "Prepayments", "RECEIVE-PREPAYMENT"))
               for c in page(k, step, path, f'Type=="{kind}" AND Status=="AUTHORISED"') if c["RemainingCredit"] > 0]
    rows = lambda step, tab, field: [r for r in k.sheet_rows(step, sheet(k), tab) if r.get(field)]
    rules = [{"contactId": r["contactId"], **{f: r.get(f) or "" for f in ("segment", "ownerEmail", "payMethod", "hold", "holdUntil")}} for r in rows("Read customer rules", "Customers", "contactId")]
    disputes = [{"number": r["number"], "reason": r.get("reason") or "", "openedOn": r["openedOn"]} for r in rows("Read disputes", "Disputes", "number")]
    log = [{"contactId": r["contactId"], "currency": r["currency"], "stage": int(r["stage"]), "status": r["status"], "sentOn": r["sentOn"]} for r in rows("Read contact log", "Contact log", "contactId")]
    if not invoices: k.stop("Nothing is overdue")
    ids = ",".join(dict.fromkeys(i["contactId"] for i in invoices))
    contacts = [{"id": c["ContactID"], "email": c.get("EmailAddress") or ""} for c in read(k, "Read customer emails", "Contacts", {"IDs": ids})["Contacts"]]
    return {"now": now, "today": today, "invoices": invoices, "credits": unallocated, "rules": rules, "disputes": disputes, "log": log, "contacts": contacts, "settings": {
        "stageDays": k.setting("STAGE_DAYS", [3, 14, 30, 45]), "minDaysBetween": k.setting("MIN_DAYS_BETWEEN", 7), "promiseGraceDays": k.setting("PROMISE_GRACE_DAYS", 2),
        "chequeGraceDays": k.setting("CHEQUE_GRACE_DAYS", 5), "disputeDays": k.setting("DISPUTE_DAYS", 14), "minAmount": k.setting("MIN_AMOUNT", 25),
        "creditBlockPct": k.setting("CREDIT_BLOCK_PCT", 10), "interestCurrency": k.setting("INTEREST_CURRENCY", "GBP"), "baseRatePct": k.setting("BASE_RATE_PCT", 3.75)}}


# Decide

def days_between(a, b): return (date.fromisoformat(b) - date.fromisoformat(a)).days
def money(currency, n): return f"{currency} {n:,.2f}"
def total(values): return rnd(sum(values), 2)


def late_charges(invoices, today, base_rate):
    """UK statutory interest at 8 points over base rate, plus the fixed sum for each invoice."""
    return total(rnd(i["amountDue"] * (8 + base_rate) * days_between(i["due"], today) / 36500, 2) + (40 if i["amountDue"] < 1000 else 70 if i["amountDue"] < 10000 else 100) for i in invoices)


def judge(invoices, data):
    today, s, first = data["today"], data["settings"], invoices[0]
    contact, name, currency = first["contactId"], first["contact"], first["currency"]
    mine = lambda r: r["contactId"] == contact and r["currency"] == currency
    rule = next((r for r in data["rules"] if r["contactId"] == contact), dict.fromkeys(("segment", "ownerEmail", "payMethod", "hold", "holdUntil"), ""))
    promised_later = lambda i: i["expected"] is not None and i["expected"] > i["due"]
    numbers = {d["number"] for d in data["disputes"]}
    disputed = [i for i in invoices if i["number"] in numbers]
    promised = [i for i in invoices if i not in disputed and promised_later(i) and days_between(i["expected"], today) <= s["promiseGraceDays"]]
    chase = [i for i in invoices if i not in disputed and i not in promised]
    wait = lambda reason: ("wait", {"contactId": contact, "name": name, "currency": currency, "reason": reason})
    if not chase: return wait(f"{len(disputed)} disputed and {len(promised)} promised, nothing left to chase")

    oldest, overdue = chase[0], total(i["amountDue"] for i in chase)
    days, broken = days_between(oldest["due"], today), any(map(promised_later, chase))
    counted = days - (s["chequeGraceDays"] if rule["payMethod"] == "cheque" else 0)
    earned = sum(counted >= d for d in s["stageDays"])
    if broken and earned: earned = min(4, earned + 1)
    # Contacts before the oldest open invoice fell due belong to an earlier, settled debt.
    history = [r for r in data["log"] if mine(r) and r["sentOn"] >= oldest["due"]]
    last_on = max((r["sentOn"] for r in history), default="")
    last_stage = max((r["stage"] for r in history if r["status"] == "sent"), default=0)
    stage = min(earned, last_stage + 1)

    if rule["hold"] and (not rule["holdUntil"] or rule["holdUntil"] >= today): return wait(f"on hold: {rule['hold']}")
    if overdue < s["minAmount"]: return wait(f"{money(currency, overdue)} is below the minimum")
    if stage == 0: return wait(f"{days} days late, inside the grace period")
    if last_on and days_between(last_on, today) < s["minDaysBetween"]: return wait(f"last contact was on {last_on}")

    credit = total(c["amount"] for c in data["credits"] if mine(c))
    email = next((c["email"] for c in data["contacts"] if c["id"] == contact), "")
    lines = "\n".join(f"- {i['number']}, due {i['due']}, {days_between(i['due'], today)} days late: {money(currency, i['amountDue'])}" for i in chase)
    amount = money(currency, overdue)
    base = {"contactId": contact, "name": name, "email": email, "ownerEmail": rule["ownerEmail"], "currency": currency, "overdue": overdue, "days": days,
            "invoiceId": oldest["id"], "invoiceIds": [i["id"] for i in chase]}

    def task(route, why, subject="", at=stage, status="sent"):
        return "action", {**base, "route": route, "stage": at, "status": status, "reason": why, "subject": subject, "text": f"{name} owes {amount}, oldest {days} days late. {why}\n{lines}"}

    if credit > 0 and credit * 100 >= overdue * s["creditBlockPct"]:
        return task("ledger", f"{money(currency, credit)} of credit is not allocated. Allocate it before anyone writes to the customer.", "", last_stage, "internal")
    if not email: return task("ledger", "Xero has no email address for this customer. Add one so that reminders can go out.", "", last_stage, "internal")
    if last_stage == 4: return task("call", "The final notice has run out. Decide with the controller whether to start formal recovery.")
    if rule["segment"] == "key" and stage >= 2 and rule["ownerEmail"]:
        return task("owner", f"This is a key account, so nothing was sent to the customer. Please speak to them (step {stage} of 4).", f"Key account {name} owes {amount}")
    if stage == 3: return task("call", "A promised payment date has passed. Call the customer and agree a new date." if broken else "Two reminders had no effect. Call the customer and agree a date.")

    left = len(disputed) + len(promised)
    late = " The payment date we had noted has also passed." if broken else ""
    title, opening = {
        1: ("Payment reminder", "Our records show that the invoices below are past their due date. If your payment is on its way, please ignore this message."),
        2: ("Second reminder", f"We wrote to you on {last_on} and the invoices below are still open.{late} Please pay them this week, or reply with the date on which you will pay."),
        4: ("Final notice", "This is our final notice before we consider formal recovery. Please pay the invoices below within 7 days, or reply today if something is wrong."),
    }[stage]
    charges = late_charges(chase, today, s["baseRatePct"]) if stage == 4 and currency == s["interestCurrency"] else None
    text = [f"Hello {name},", "", opening, "", lines, "", f"Total overdue: {amount}"]
    if credit > 0: text.append(f"You also have {money(currency, credit)} of credit with us. Tell us if we should set it against these invoices.")
    if left: text.append(f"We left out {left} invoice(s) that are in dispute or have an agreed payment date.")
    if charges is not None: text.append(f"UK law on late commercial payments lets us claim interest and fixed costs. Today that would be {money(currency, charges)}. It is not included above.")
    action = {**base, "route": "email", "stage": stage, "status": "sent", "reason": "Broken promise" if broken else f"{days} days late", "subject": f"{title}: {amount} overdue", "text": "\n".join(text)}
    return ("final", {**action, "route": "final", "charges": charges}) if stage == 4 else ("action", action)


def run(data):
    today, accounts = data["today"], {}
    ordered = sorted((i for i in data["invoices"] if i["due"] < today and i["amountDue"] > 0), key=lambda i: i["due"] + i["number"])
    for i in ordered: accounts.setdefault((i["contactId"], i["currency"]), []).append(i)
    judged = [judge(invoices, data) for invoices in accounts.values()]
    pick = lambda kind: [value for k, value in judged if k == kind]
    actions, finals, waiting = pick("action"), pick("final"), pick("wait")
    count = lambda route: sum(a["route"] == route for a in actions)
    # Invoices older than this in dispute are a problem of ours, not of the customer.
    overdue_numbers = {i["number"] for i in ordered}
    stale = [f"{d['number']} ({days_between(d['openedOn'], today)} days): {d['reason']}" for d in data["disputes"]
             if d["number"] in overdue_numbers and days_between(d["openedOn"], today) > data["settings"]["disputeDays"]]
    ask = [f"Send {len(finals)} final notice(s)?"]
    for f in finals:
        extra = "" if f["charges"] is None else f", claimable charges {money(f['currency'], f['charges'])}"
        ask.append(f"- {f['name']}: {money(f['currency'], f['overdue'])}, oldest {f['days']} days late{extra}")
    ask.append("Balances are read again before anything is sent.")
    summary = [f"Overdue run for {today}: {len(accounts)} account(s). {count('email')} reminder(s), {count('call')} call(s), {count('owner')} for account owners, {count('ledger')} ledger fix(es), "
               f"{len(finals)} final notice(s) to approve, {len(waiting)} left alone.", *(f"- {w['name']} ({w['currency']}): {w['reason']}" for w in waiting)]
    if stale: summary += ["Disputes open too long:", *(f"- {d}" for d in stale)]
    return {"actions": actions, "finals": finals, "waiting": waiting, "staleDisputes": stale, "approvalText": "\n".join(ask) if finals else "", "summary": "\n".join(summary)}


# Act

def note(k, step, invoice, details):
    k.send(step, "PUT", f"{XERO}/Invoices/{invoice}/History", {"HistoryRecords": [{"Details": details}]}, headers=tenant(k), auth="bearer:XERO_ACCESS_TOKEN")


def act(k, data, out):
    channel, finals = k.setting("SLACK_CHANNEL", "#receivables"), out["finals"]
    log = lambda step, a, **change: k.sheet_append(step, sheet(k), "Contact log", LOG_COLUMNS, [{**a, "sentOn": data["today"], **change}])
    k.slack("Post run summary", channel, out["summary"])
    position = 0
    for a in out["actions"]:
        if a["route"] == "email":
            link = read(k, "Get payment link", f"Invoices/{a['invoiceId']}/OnlineInvoice", item=position)["OnlineInvoices"][0]["OnlineInvoiceUrl"]
            position += 1
            k.gmail("Send reminder", a["email"], a["subject"], f"{a['text']}\n\nPay the oldest invoice online: {link}")
            note(k, "Note reminder in Xero", a["invoiceId"], f"Reminder {a['stage']} emailed to {a['email']}")
        elif a["route"] == "call": k.slack("Post call task", channel, f":telephone_receiver: {a['text']}")
        elif a["route"] == "owner": k.gmail("Email account owner", a["ownerEmail"], a["subject"], a["text"])
        else: k.slack("Post ledger task", channel, f":ledger: {a['text']}")
        log("Log contact", a)  # last, so a failed message is tried again

    if not finals: return
    names = lambda rows: ", ".join(f["name"] for f in rows)
    if not k.approval("Ask the controller", channel, out["approvalText"]):
        for f in finals: log("Log refusal", f, stage=3, status="declined", reason="Not approved in Slack")
        k.slack("Hand back to receivables", channel, f"Final notices were not approved for {names(finals)}. Agree the next step with the controller. The question returns after {num(data['settings']['minDaysBetween'])} days.")
        return
    ids = ",".join(i for f in finals for i in f["invoiceIds"])
    fresh = read(k, "Read balances again", "Invoices", {"IDs": ids, "page": 1, "pageSize": 1000})["Invoices"]
    balance = {i["InvoiceID"]: rnd(i["AmountDue"] * 100) for i in fresh if i["Status"] == "AUTHORISED"}
    same = lambda f: sum(balance.get(i, 0) for i in f["invoiceIds"]) == rnd(f["overdue"] * 100)
    for f in filter(same, finals):
        k.gmail("Send final notice", f["email"], f["subject"], f["text"])
        note(k, "Note final notice in Xero", f["invoiceId"], f"Final notice emailed to {f['email']}")
        log("Log final notice", f, reason="Approved in Slack")
    changed = [f for f in finals if not same(f)]
    if changed: k.slack("Report stopped notices", channel, f"No final notice went to {names(changed)}. The balance changed after the question was asked.")


if __name__ == "__main__":
    main(build_input, run, act)
