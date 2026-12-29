"""Stripe payouts matched to the bank and booked in QuickBooks. See ../README.md."""
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

STRIPE, STRIPE_AUTH, QBO_AUTH = "https://api.stripe.com/v1", "bearer:STRIPE_API_KEY", "bearer:QUICKBOOKS_ACCESS_TOKEN"
NO_CENTS = {"bif", "clp", "djf", "gnf", "jpy", "kmf", "krw", "mga", "pyg", "rwf", "vnd", "vuv", "xaf", "xof", "xpf"}
# Stripe's reporting categories, and the side of the journal each one belongs to.
BUCKET = {"charge": "sales", "refund": "refunds", "partial_capture_reversal": "refunds", "refund_failure": "refunds", "dispute": "disputes", "dispute_reversal": "disputes", "fee": "fees"}


def company(k): return "https://quickbooks.api.intuit.com/v3/company/" + k.setting("QUICKBOOKS_COMPANY_ID", "YOUR_COMPANY_ID")
def day(seconds): return datetime.fromtimestamp(seconds, timezone.utc).date().isoformat()
def failed(p): return p["status"] in ("failed", "canceled")


# Collect

def choose(listed, records):
    """Open means: not booked yet, not refused, or booked and failed afterwards."""
    payouts = []
    for p in listed:
        r = records.get(p["id"])
        if r and (r["state"] in ("rejected", "reversed") or (r["state"] == "posted" and not failed(p))): continue
        payouts.append({"id": p["id"], "amount": p["amount"], "currency": p["currency"], "status": p["status"], "arrivalDate": day(p["arrival_date"]), "reconciliation": p["reconciliation_status"],
                        "failureCode": p.get("failure_code"), "traceId": (p.get("trace_id") or {}).get("value"),
                        "record": {"state": r["state"], "detail": r.get("detail"), "journalId": r.get("journal_id")} if r else None})
    return sorted(payouts, key=lambda p: p["arrivalDate"] + p["id"])


def contents(k, listed):
    """The entries behind each payout, page by page."""
    out, call = {}, 0
    for p in listed:
        out[p["id"]], after = [], {}
        while True:
            page = k.fetch("Fetch payout contents", "GET", f"{STRIPE}/balance_transactions", query={"payout": p["id"], "limit": 100, **after}, auth=STRIPE_AUTH, item=call)
            call += 1
            out[p["id"]] += [{"category": t["reporting_category"], "amount": t["amount"], "fee": t["fee"], "net": t["net"], "currency": t["currency"], "source": t.get("source")} for t in page["data"] if t["type"] != "payout"]
            if not page["has_more"]: break
            after = {"starting_after": page["data"][-1]["id"]}
    return out


def build_input(k):
    now, lookback = k.now(), k.setting("LOOKBACK_DAYS", 21)
    today = date.fromisoformat(now[:10])
    since = int(datetime(today.year, today.month, today.day, tzinfo=timezone.utc).timestamp()) - lookback * 86400
    listed = k.fetch("List recent payouts", "GET", f"{STRIPE}/payouts", query={"arrival_date[gte]": since, "limit": 100}, auth=STRIPE_AUTH)["data"]
    records = {r["payout_id"]: r for r in k.sql_rows("Read earlier results", "SELECT payout_id, state, detail, journal_id FROM payout_checks") if r.get("payout_id")}
    payouts = choose(listed, records)
    if not payouts:
        k.sql_write("Log quiet day", "INSERT INTO payout_runs (ran_at, posted, asked, stopped, waiting) VALUES ($1::timestamptz, 0, 0, 0, 0) RETURNING id", [now])
        k.stop("No open payouts")

    bank = k.sql_rows("Read bank lines", "SELECT id, booked_on::text AS date, amount::float8 AS amount, lower(currency) AS currency, description FROM bank_lines WHERE booked_on >= $1::date AND id NOT IN (SELECT bank_line_id FROM payout_checks WHERE bank_line_id IS NOT NULL)", [(today - timedelta(days=lookback + 1)).isoformat()])
    ready = [p for p in payouts if p["status"] == "paid" and p["reconciliation"] == "completed"]
    lines, ledger = contents(k, ready), []
    if ready:
        charges = [t["source"] for p in ready for t in lines[p["id"]] if t["category"] == "charge"]
        ledger = k.sql_rows("Read sales ledger", "SELECT charge_id, amount_minor::int AS amount FROM sales_ledger WHERE charge_id IN (SELECT jsonb_array_elements_text($1::jsonb))", [charges])
    return {
        "now": now, "today": now[:10], "homeCurrency": k.setting("HOME_CURRENCY", "usd"), "payouts": [{**p, "lines": lines.get(p["id"], [])} for p in payouts], "bankLines": [b for b in bank if b.get("id")],
        "ledger": [{"chargeId": s["charge_id"], "amount": s["amount"]} for s in ledger if s.get("charge_id")],
        "settings": {"bankWindowDays": k.setting("BANK_WINDOW_DAYS", 5), "waitDays": k.setting("WAIT_DAYS", 3), "accounts": k.setting("ACCOUNTS", {"bank": "35", "clearing": "92", "fees": "93", "refunds": "94", "disputes": "95"})}}


# Decide. Amounts are in the smallest unit of the currency.

def decimals(currency): return 0 if currency in NO_CENTS else 2
def show(minor, currency): return f"{currency.upper()} {minor / 10 ** decimals(currency):,.{decimals(currency)}f}"


def add_up(lines):
    """Gross amounts per bucket. Fees taken from single payments and fees billed on their own go together."""
    total = {"sales": 0, "refunds": 0, "disputes": 0, "fees": 0, "net": 0, "unknown": set()}
    for t in lines:
        total["net"] += t["net"]
        total["fees"] += t["fee"]
        bucket = BUCKET.get(t["category"])
        if not bucket: total["unknown"].add(t["category"])
        elif bucket == "fees": total["fees"] -= t["amount"]
        else: total[bucket] += t["amount"]
    return total


def find_in_bank(p, bank_lines, used, window):
    """(line, whether it names Stripe or carries the payout's trace number)."""
    arrival, factor = date.fromisoformat(p["arrivalDate"]), 10 ** decimals(p["currency"])
    fits = [b for b in bank_lines if b["id"] not in used and b["currency"] == p["currency"] and rnd(b["amount"] * factor) == p["amount"] and -1 <= (date.fromisoformat(b["date"]) - arrival).days <= window]
    fits.sort(key=lambda b: b["date"] + b["id"])
    sure = next((b for b in fits if p["traceId"] and p["traceId"] in b["description"]), None) or next((b for b in fits if "stripe" in b["description"].lower()), None)
    return sure or (fits[0] if fits else None), sure is not None


def ledger_reasons(p, ledger):
    charges, booked, reasons = [t for t in p["lines"] if t["category"] == "charge"], {s["chargeId"]: s["amount"] for s in ledger}, []
    missing = [c for c in charges if c["source"] not in booked]
    wrong = [c for c in charges if c["source"] in booked and booked[c["source"]] != c["amount"]]
    names = lambda rows: ", ".join(c["source"] for c in rows[:5])
    if missing: reasons.append(f"{len(missing)} payment(s) worth {show(sum(c['amount'] for c in missing), p['currency'])} are not in the sales ledger: {names(missing)}")
    if wrong: reasons.append(f"{len(wrong)} payment(s) have another amount in the sales ledger: {names(wrong)}")
    return reasons


def judge(p, data, used):
    """(action, detail, bank line, totals)."""
    cfg, record, cur = data["settings"], p["record"] or {}, p["currency"]
    stop, wait = lambda detail: ("stop", detail, None, None), ("wait", "", None, None)
    age = (date.fromisoformat(data["today"]) - date.fromisoformat(p["arrivalDate"])).days
    if failed(p):
        why = f" ({p['failureCode']})" if p["failureCode"] else ""
        return stop(f"{p['status']}{why} after it was booked. Reverse journal {record['journalId']}" if record.get("state") == "posted" else f"{p['status']}{why}. The money is back in the Stripe balance")
    if p["status"] != "paid": return wait
    if p["reconciliation"] == "not_applicable": return stop("is a manual or instant payout. Stripe cannot list its payments, so match it by hand")
    if p["reconciliation"] != "completed": return stop("still has no list of payments from Stripe") if age > cfg["waitDays"] else wait

    total = add_up(p["lines"])
    if any(t["currency"] != cur for t in p["lines"]): return stop("mixes currencies")
    if total["net"] != p["amount"]: return stop(f"does not add up. Its payments come to {show(total['net'], cur)}, the payout is {show(p['amount'], cur)}")
    if total["unknown"]: return stop(f"has entries this flow does not book: {', '.join(sorted(total['unknown']))}")
    if cur != data["homeCurrency"]: return stop(f"is in {cur.upper()}, not in the home currency")
    bank, sure = find_in_bank(p, data["bankLines"], used, cfg["bankWindowDays"])
    if not bank: return stop(f"of {show(p['amount'], cur)} is not on the bank statement") if age > cfg["bankWindowDays"] else wait
    reasons = [] if sure else [f"the bank line \"{bank['description']}\" does not name Stripe"]
    reasons += ledger_reasons(p, data["ledger"])
    used.add(bank["id"])
    return "ask" if reasons and record.get("state") != "approved" else "post", "; ".join(reasons), bank, total


def journal(p, bank, total, accounts):
    """Debits are positive. The payout clears gross sales out of the Stripe clearing account."""
    sides = [("Payout received", "bank", p["amount"]), ("Stripe fees", "fees", total["fees"]), ("Refunds", "refunds", -total["refunds"]), ("Disputes", "disputes", -total["disputes"]), ("Gross sales", "clearing", -total["sales"])]
    return {"DocNumber": f"ST-{p['id'][-17:]}", "TxnDate": bank["date"], "PrivateNote": f"Stripe payout {p['id']}, bank line {bank['id']}", "Line": [
        {"Description": name, "Amount": abs(minor) / 10 ** decimals(p["currency"]), "DetailType": "JournalEntryLineDetail", "JournalEntryLineDetail": {"PostingType": "Debit" if minor > 0 else "Credit", "AccountRef": {"value": accounts[account]}}}
        for name, account, minor in sides if minor]}


def run(data):
    out, used, booked, asked = {"post": [], "ask": [], "stop": [], "wait": [], "known": []}, set(), [], []
    for p in data["payouts"]:
        action, detail, bank, t = judge(p, data, used)
        if action == "wait":
            out["wait"].append(p["id"])
            continue
        # The same finding is reported once. It comes back when it changes.
        if action != "post" and p["record"] and p["record"]["detail"] == detail and p["record"]["state"] in ("asked", "flagged"):
            out["known"].append(p["id"])
            continue
        if action == "stop":
            out["stop"].append({"payoutId": p["id"], "detail": detail})
            continue
        money = lambda minor, c=p["currency"]: show(minor, c)
        text = f"{p['id']}: {money(p['amount'])} on {bank['date']}. Sales {money(t['sales'])}, refunds {money(t['refunds'])}, disputes {money(t['disputes'])}, fees {money(t['fees'])}"
        if action == "ask":
            out["ask"].append({"payoutId": p["id"], "detail": detail})
            asked.append(f"- {text}\n  Problem: {detail}")
            continue
        out["post"].append({"payoutId": p["id"], "bankLineId": bank["id"], "journal": journal(p, bank, t, data["settings"]["accounts"])})
        booked.append(f"- {text}{' (approved by a person)' if detail else ''}")
    stops = "\n".join(f"- {s['payoutId']} {s['detail']}." for s in out["stop"])
    return {**out, "postText": "Stripe payouts booked in QuickBooks:\n" + "\n".join(booked),
            "askText": "These payouts add up, but the books do not agree with them:\n" + "\n".join(asked) + "\n\nBook them anyway? The clearing account will keep the difference.",
            "stopText": f"Stripe payouts that need a person:\n{stops}"}


# Act

def book(k, out, channel):
    rows = []
    for i, p in enumerate(out["post"]):
        # A crash after booking must not book twice.
        number = p["journal"]["DocNumber"]
        found = k.fetch("Look for the journal", "GET", company(k) + "/query", query={"query": f"select Id, DocNumber from JournalEntry where DocNumber = '{number}'"}, auth=QBO_AUTH, item=i)
        entries = found.get("QueryResponse", {}).get("JournalEntry", [])
        if not entries:
            made = k.send("Create journal", "POST", company(k) + "/journalentry", p["journal"], auth=QBO_AUTH)
            entries = [m["JournalEntry"] for m in (made if isinstance(made, list) else [made]) if m.get("JournalEntry", {}).get("DocNumber") == number]
        rows.append({"payoutId": p["payoutId"], "bankLineId": p["bankLineId"], "journalId": entries[0]["Id"] if entries else None})
    k.sql_write("Remember booked payouts", """INSERT INTO payout_checks (payout_id, state, bank_line_id, journal_id, updated_at)
        SELECT "payoutId", 'posted', "bankLineId", "journalId", now() FROM jsonb_to_recordset($1::jsonb) AS r("payoutId" text, "bankLineId" text, "journalId" text)
        ON CONFLICT (payout_id) DO UPDATE SET state = 'posted', bank_line_id = EXCLUDED.bank_line_id, journal_id = EXCLUDED.journal_id, updated_at = now() RETURNING payout_id""", [rows])
    k.slack("Tell finance", channel, out["postText"])


def hand_over(k, out, channel):
    k.sql_write("Record findings", """INSERT INTO payout_checks (payout_id, state, detail, updated_at)
        SELECT "payoutId", 'flagged', detail, now() FROM jsonb_to_recordset($1::jsonb) AS r("payoutId" text, detail text)
        ON CONFLICT (payout_id) DO UPDATE SET state = CASE WHEN payout_checks.state = 'posted' THEN 'reversed' ELSE 'flagged' END, detail = EXCLUDED.detail, updated_at = now() RETURNING payout_id""", [out["stop"]])
    k.slack("Warn finance", channel, f":warning: {out['stopText']}")
    k.send("Open payout issue", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
        "summary": f"Stripe payout to check: {', '.join(s['payoutId'] for s in out['stop'])}", "description": out["stopText"]}})


def ask(k, out, channel):
    # A live run stops at the question, so it is recorded together with the answer. n8n records it first and then waits.
    yes = k.approval("Ask the accountant", channel, out["askText"])
    k.sql_write("Record questions", """INSERT INTO payout_checks (payout_id, state, detail, updated_at)
        SELECT "payoutId", 'asked', detail, now() FROM jsonb_to_recordset($1::jsonb) AS r("payoutId" text, detail text)
        ON CONFLICT (payout_id) DO UPDATE SET state = 'asked', detail = EXCLUDED.detail, updated_at = now() RETURNING payout_id""", [out["ask"]])
    k.sql_write("Save the answer", "UPDATE payout_checks SET state = $2, updated_at = now() WHERE state = 'asked' AND payout_id IN (SELECT jsonb_array_elements($1::jsonb) ->> 'payoutId') RETURNING payout_id",
                [out["ask"], "approved" if yes else "rejected"])


def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#finance")
    k.sql_write("Log this run", "INSERT INTO payout_runs (ran_at, posted, asked, stopped, waiting) VALUES ($1::timestamptz, $2, $3, $4, $5) RETURNING id", [data["now"], *(len(out[c]) for c in ("post", "ask", "stop", "wait"))])
    if out["post"]: book(k, out, channel)
    if out["stop"]: hand_over(k, out, channel)
    if out["ask"]: ask(k, out, channel)  # last, because the live run stops here until somebody answers


if __name__ == "__main__":
    main(build_input, run, act)
