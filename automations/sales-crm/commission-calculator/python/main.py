"""Work out sales commission on cash received, and send statements once finance agrees. See ../README.md."""
import json
import math
import re
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num

STRIPE, AUTH = "https://api.stripe.com/v1", "bearer:STRIPE_API_KEY"
MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]
RULES = {"currency": "USD", "clawbackDays": 365, "lookbackDays": 90, "unusualFactor": 2.5}
SAVED_SQL = "SELECT entry_id FROM commission_ledger WHERE kind = 'statement' AND period = $1::text LIMIT 1"
LEDGER_SQL = """SELECT entry_id AS "entryId", kind, rep_id AS "repId", deal_id AS "dealId", amount::int AS amount, basis::int AS basis, to_char(on_date, 'YYYY-MM-DD') AS "on", details
FROM commission_ledger
WHERE deal_id IN (SELECT jsonb_array_elements_text($1::jsonb)) OR (kind = 'rate' AND on_date >= $2::date) OR (kind = 'statement' AND on_date >= $2::date - 365)
ORDER BY on_date, entry_id"""
SAVE_SQL = """INSERT INTO commission_ledger (entry_id, kind, period, rep_id, deal_id, amount, basis, on_date, details)
SELECT "entryId", kind, period, "repId", "dealId", amount, basis, "on", details
FROM jsonb_to_recordset($1::jsonb) AS r("entryId" text, kind text, period text, "repId" text, "dealId" text, amount bigint, basis bigint, "on" date, details jsonb)
ON CONFLICT (entry_id) DO NOTHING RETURNING entry_id"""


def day(d): return date.fromisoformat(d).toordinal()
def stamp(d): return int(datetime(d.year, d.month, d.day, tzinfo=timezone.utc).timestamp())
def day_at(seconds): return datetime.fromtimestamp(seconds, timezone.utc).date().isoformat()
def safe(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def whole(n): return math.floor(n + 0.5)
def compact(x): return json.dumps(x, separators=(",", ":"), ensure_ascii=False)


# Collect

def pages(k, step, path, query):
    """Every page of a Stripe list."""
    rows, after, n = [], {}, 0
    while True:
        page = k.fetch(step, "GET", f"{STRIPE}/{path}", query={**query, "limit": 100, **after}, auth=AUTH, item=n)
        rows += page["data"]
        n += 1
        if not page["has_more"]: return rows
        after = {"starting_after": page["data"][-1]["id"]}


def money_events(k, rules, to):
    """Payments and credits in cents, without tax."""
    until = stamp(to)
    invoices = pages(k, "List paid invoices", "invoices", {"status": "paid", "created[gte]": until - 365 * 86400, "created[lt]": until})
    notes = pages(k, "List credit notes", "credit_notes", {"created[gte]": until - 90 * 86400, "created[lt]": until, "expand[]": "data.invoice"})
    deal = lambda invoice: str((invoice.get("metadata") or {}).get("deal_id") or "").strip() or None if isinstance(invoice, dict) else None
    untaxed = lambda cents, x: whole(cents * (x["total"] if x.get("total_excluding_tax") is None else x["total_excluding_tax"]) / x["total"])
    events = [{"id": v["id"], "kind": "payment", "dealId": deal(v), "on": day_at(v["status_transitions"]["paid_at"]), "cash": untaxed(v["amount_paid"], v), "currency": v["currency"].upper(), "number": v.get("number") or v["id"]}
              for v in invoices if v["amount_paid"] > 0 and v["status_transitions"].get("paid_at")]
    # A credit before payment only lowers the invoice, so there is no commission to take back.
    events += [{"id": c["id"], "kind": "clawback", "dealId": deal(c["invoice"]), "on": day_at(c["created"]), "cash": untaxed(c["post_payment_amount"], c), "currency": c["currency"].upper(), "number": c["number"]}
               for c in notes if c["status"] == "issued" and c["post_payment_amount"] > 0]
    earliest = (to - timedelta(days=rules["lookbackDays"])).isoformat()
    return [e for e in events if earliest <= e["on"] < to.isoformat()]


def build_input(k):
    now, rules = k.now(), k.setting("RULES", RULES)
    to = date.fromisoformat(now[:10]).replace(day=1)
    start = (to - timedelta(days=1)).replace(day=1)
    quarter, period = start.replace(month=start.month - (start.month - 1) % 3), start.isoformat()[:7]
    if k.sql_rows("Look for saved statements", SAVED_SQL, [period]):
        k.slack("Say it is saved", k.setting("CHANNEL", "#finance"), f"Commission for {period} is already saved, so nothing was calculated.")
        k.stop(f"Commission for {period} is already saved")
    plans = k.sheet_rows("Read plans", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Plans")
    page = k.fetch("Find won deals", "POST", "https://api.hubapi.com/crm/objects/2026-09/deals/search", auth="bearer:HUBSPOT_ACCESS_TOKEN", body={
        "filterGroups": [{"filters": [
            {"propertyName": "hs_is_closed_won", "operator": "EQ", "value": "true"},
            {"propertyName": "closedate", "operator": "GTE", "value": str(stamp(quarter) * 1000)}, {"propertyName": "closedate", "operator": "LT", "value": str(stamp(to) * 1000)}]}],
        "sorts": [{"propertyName": "closedate", "direction": "ASCENDING"}],
        "properties": ["dealname", "amount", "deal_currency_code", "closedate", "hubspot_owner_id", "commission_split"], "limit": 200})
    if (page.get("paging") or {}).get("next"): raise SystemExit("More than 200 won deals in this quarter. Add paging before you pay commission.")
    deals = [{"id": str(d["id"]), "name": p.get("dealname") or f"Deal {d['id']}", "amount": float(p.get("amount") or 0), "currency": p.get("deal_currency_code") or rules["currency"], "closedOn": p["closedate"][:10],
              "ownerId": p.get("hubspot_owner_id") or None, "split": (p.get("commission_split") or "").strip()} for d in page["results"] for p in [d["properties"]]]
    events = money_events(k, rules, to)
    ids = list(dict.fromkeys([d["id"] for d in deals] + [e["dealId"] for e in events if e["dealId"]]))
    return {
        "now": now, "period": period, "from": start.isoformat(), "to": to.isoformat(), "quarterStart": quarter.isoformat(), "deals": deals, "events": events,
        "plans": [{"repId": str(p["repId"]), "name": p["name"], "email": str(p.get("email") or "").strip(), "quota": float(p.get("quota") or 0), "tiers": str(p.get("tiers") or "")} for p in plans if p.get("repId")],
        "ledger": k.sql_rows("Read ledger", LEDGER_SQL, [compact(ids), quarter.isoformat()]), "rules": rules}


# Decide

def read_tiers(text):
    """'0:8, 100:10' means 8% from the start and 10% above 100% of quota."""
    parts = [t.strip() for t in text.split(",")]
    if not all(re.fullmatch(r"[0-9]+(\.[0-9]+)?:[0-9]+(\.[0-9]+)?", t) for t in parts): return None
    tiers = [tuple(map(float, t.split(":"))) for t in parts]
    return tiers if tiers[0][0] == 0 and all(a[0] < b[0] for a, b in zip(tiers, tiers[1:])) else None


def read_split(deal):
    """(shares, problem). '101:75, 102:25' gives each person's share. An empty split gives everything to the owner."""
    if not deal["split"]: return ([(deal["ownerId"], 100)], None) if deal["ownerId"] else ([], "it has no owner and no split")
    parts = [p.strip() for p in deal["split"].split(",")]
    if not all(re.fullmatch(r"[0-9]+:[0-9]+(\.[0-9]+)?", p) for p in parts): return [], f'the split "{deal["split"]}" cannot be read'
    shares = [(p.split(":")[0], float(p.split(":")[1])) for p in parts]
    if len(dict(shares)) != len(shares): return [], "the split names somebody twice"
    total = 0
    for _, pct in shares: total += pct  # sum() adds floats in another way than JavaScript and Rust
    return (shares, None) if abs(total - 100) < 0.001 else ([], f"the split adds up to {num(whole(total * 100) / 100)}%, not 100%")


def marginal(plan, before, credit):
    """Each part of a deal earns the rate of the tier it falls in."""
    parts, commission = [], 0
    for i, (start, rate) in enumerate(plan["tiers"]):
        low, high = max(before, plan["quota"] * start / 100), before + credit
        if i + 1 < len(plan["tiers"]): high = min(high, plan["quota"] * plan["tiers"][i + 1][0] / 100)
        if high > low:
            parts.append((rate, high - low))
            commission += (high - low) * rate / 100
    return parts, whole(commission)


def fix_rates(data, plans, rates, booked, money, problems):
    """Fix the commission of each new deal, in the order in which the deals were won."""
    rules, fixed = data["rules"], {}
    for deal in sorted(data["deals"], key=lambda d: (d["closedOn"], d["id"])):
        contract = whole(deal["amount"] * 100)
        old = next((r for r in rates if r["dealId"] == deal["id"]), None)
        if old:
            if old["details"]["contract"] != contract: problems.append(f"{deal['name']}: the amount changed from {money(old['details']['contract'])} to {money(contract)} after the commission was fixed. The fixed commission stays")
            continue
        shares, wrong = read_split(deal)
        stranger = next((i for i, _ in shares if i not in plans), None)
        if contract <= 0: wrong = "it has no amount"
        elif deal["currency"] != rules["currency"]: wrong = f"it is in {deal['currency']}, and the plans are in {rules['currency']}"
        elif stranger: wrong = f"there is no usable plan for {stranger}"
        if wrong:
            problems.append(f"{deal['name']}: {wrong}. No commission was fixed")
            continue
        for rep, pct in shares:
            credit, before = whole(contract * pct / 100), booked.get(rep, 0)
            parts, commission = marginal(plans[rep], before, credit)
            booked[rep] = before + credit
            row = {"entryId": f"rate:{deal['id']}:{rep}", "kind": "rate", "repId": rep, "dealId": deal["id"], "amount": commission, "basis": credit, "on": deal["closedOn"], "details": {"name": deal["name"], "contract": contract, "closedOn": deal["closedOn"]}}
            rates.append(row)
            fixed.setdefault(rep, []).append((row, parts))
    return fixed


def release(data, plans, rates, problems):
    """Release commission as the customer pays, and take it back when a paid invoice is credited."""
    rules, cash, moves = data["rules"], {}, []
    done = {r["entryId"] for r in data["ledger"]}
    for r in data["ledger"]:
        if r["kind"] in ("payment", "clawback"): cash[r["dealId"], r["repId"]] = cash.get((r["dealId"], r["repId"]), 0) + r["basis"]
    for e in sorted(data["events"], key=lambda e: (e["on"], e["id"])):
        fresh, pays = e["on"] >= data["from"], e["kind"] == "payment"
        label = f"{'Invoice' if pays else 'Credit note'} {e['number']} of {e['on']}"
        owed = [r for r in rates if r["dealId"] == e["dealId"]]
        if any(f"{e['id']}:{r['repId']}" in done for r in owed): continue
        if not e["dealId"]:
            if fresh: problems.append(f"{label}: it has no deal_id, so nobody gets commission")
        elif not owed: problems.append(f"{label}: deal {e['dealId']} has no fixed commission yet")
        elif e["currency"] != rules["currency"]: problems.append(f"{label}: it is in {e['currency']}, and the plans are in {rules['currency']}")
        elif not pays and day(e["on"]) - day(owed[0]["details"]["closedOn"]) > rules["clawbackDays"]:
            if fresh: problems.append(f"{label}: more than {rules['clawbackDays']} days after {owed[0]['details']['name']} was won, so nothing is taken back")
        else:
            for r in owed:
                if r["repId"] not in plans:
                    problems.append(f"{label}: there is no usable plan for {r['repId']}")
                    continue
                key, contract = (r["dealId"], r["repId"]), r["details"]["contract"]
                before = cash.get(key, 0)
                after = cash[key] = before + (e["cash"] if pays else -e["cash"])
                # Working from the running total keeps the sum of all parts equal to the whole commission.
                released = lambda paid, r=r, contract=contract: whole(r["amount"] * min(max(paid, 0), contract) / contract)
                moves.append({"entryId": f"{e['id']}:{r['repId']}", "kind": e["kind"], "repId": r["repId"], "dealId": r["dealId"], "amount": released(after) - released(before), "basis": after - before, "on": e["on"], "details": {"name": r["details"]["name"], "number": e["number"]}})
    return moves


def statement(data, plan, mine, news, total, money, title):
    """One person's month, or None when there is nothing to say."""
    rep, rules = plan["repId"], data["rules"]
    past = sorted((r for r in data["ledger"] if r["kind"] == "statement" and r["repId"] == rep), key=lambda r: r["on"], reverse=True)
    carried = past[0]["details"]["carriedOut"] if past else 0
    if not mine and not news and not carried: return None
    earned = sum(m["amount"] for m in mine)
    payable, left = max(0, earned + carried), min(0, earned + carried)
    recent = past[:6]
    usual = sum(r["amount"] for r in recent) / len(recent) if len(recent) >= 3 else 0
    share = whole(total / plan["quota"] * 100)
    following = next((t for t in plan["tiers"] if plan["quota"] * t[0] / 100 > total), None)
    part = lambda head, rows: ["", head, *rows] if rows else []
    lines = lambda kind, word: [f"- {m['details']['name']}, {word} {m['details']['number']} of {m['on']}: {money(m['basis'])} without tax, {money(m['amount'])} commission" for m in mine if m["kind"] == kind]
    text = [f"Hello {plan['name']},", "", f"Your commission for {title} is {money(payable)}.",
            *part("Customers paid:", lines("payment", "invoice")), *part("Taken back, because an invoice was credited:", lines("clawback", "credit note")),
            *part("New deals. This commission is paid when the customer pays:", [f"- {row['details']['name']}: {money(row['amount'])} ({' and '.join(f'{num(rate)}% of {money(whole(size))}' for rate, size in parts)})" for row, parts in news])]
    if carried: text += ["", f"Carried over from last month: {money(carried)}"]
    if left: text += ["", f"Carried over to next month: {money(left)}"]
    text += ["", f"Your deals this quarter: {money(total)}, which is {share}% of your quota of {money(plan['quota'])}."]
    if following: text.append(f"After {money(whole(plan['quota'] * following[0] / 100 - total))} more, you earn {num(following[1])}%.")
    text += ["", "Is something wrong? Reply to this email within ten days."]
    return {"entryId": f"statement:{data['period']}:{rep}", "repId": rep, "name": plan["name"], "email": plan["email"], "earned": earned, "carriedIn": carried, "payable": payable, "carriedOut": left,
            "attainment": share, "unusual": usual > 0 and payable > usual * rules["unusualFactor"], "subject": f"Your commission for {title}: {money(payable)}", "text": "\n".join(text)}


def run(data):
    rules, problems, plans, booked = data["rules"], [], {}, {}
    money = lambda cents: f"{'-' if cents < 0 else ''}{rules['currency']} {abs(cents) // 100}.{abs(cents) % 100:02d}"
    title = f"{MONTHS[int(data['period'][5:]) - 1]} {data['period'][:4]}"
    for p in data["plans"]:
        tiers = read_tiers(p["tiers"])
        if tiers and p["quota"] > 0 and p["email"]: plans[p["repId"]] = {**p, "quota": whole(p["quota"] * 100), "tiers": tiers}
        else: problems.append(f"{p['name']}: the plan needs an email, a quota and tiers such as \"0:8, 100:10\"")
    rates = [r for r in data["ledger"] if r["kind"] == "rate"]
    for r in rates:
        if r["details"]["closedOn"] >= data["quarterStart"]: booked[r["repId"]] = booked.get(r["repId"], 0) + r["basis"]
    fixed = fix_rates(data, plans, rates, booked, money, problems)
    moves = release(data, plans, rates, problems)
    statements = [s for rep, plan in sorted(plans.items()) if (s := statement(data, plan, [m for m in moves if m["repId"] == rep and m["amount"]], fixed.get(rep, []), booked.get(rep, 0), money, title))]

    back, total = -sum(m["amount"] for m in moves if m["kind"] == "clawback"), sum(s["payable"] for s in statements)
    many = "1 thing needs" if len(problems) == 1 else f"{len(problems)} things need"
    approval = [f"*Commission for {title}: {money(total)}*"]
    for s in statements:
        approval.append(f"• {safe(s['name'])}: {money(s['payable'])}, at {s['attainment']}% of quota" + (f", after {money(s['carriedIn'])} carried over" if s["carriedIn"] else "") + (f", with {money(s['carriedOut'])} left to carry over" if s["carriedOut"] else "")
                        + "." + (f" *Check this one: more than {num(rules['unusualFactor'])} times the usual amount.*" if s["unusual"] else ""))
    if back: approval.append(f"Taken back for credited invoices: {money(back)}.")
    if problems: approval.append(f"{many} correction and {'is' if len(problems) == 1 else 'are'} not in these amounts.")
    approval += ["", "Save the month and email the statements? This does not pay any money."]
    rows = [row for news in fixed.values() for row, _ in news] + moves + [
        {"entryId": s["entryId"], "kind": "statement", "repId": s["repId"], "dealId": None, "amount": s["payable"], "basis": s["earned"], "on": data["from"], "details": {"carriedIn": s["carriedIn"], "carriedOut": s["carriedOut"]}} for s in statements]
    return {"statements": statements, "total": total, "problems": problems, "entries": [{**r, "period": data["period"]} for r in rows], "approval": "\n".join(approval) if statements else "",
            "problemText": "\n".join([f"*Commission for {title}: {many} correction*", *(f"• {safe(p)}." for p in problems), "Corrected deals and invoices are picked up in the next run."]) if problems else ""}


# Act

def act(k, data, out):
    channel, period = k.setting("CHANNEL", "#finance"), data["period"]
    if out["problems"]: k.slack("Report corrections", k.setting("DEAL_CHANNEL", "#sales-ops"), out["problemText"])
    if not out["statements"]:
        k.slack("Say there is nothing", channel, f"No commission for {period}.")
        return
    if not k.approval("Ask finance", channel, out["approval"]):
        k.slack("Say nothing was saved", channel, f"Commission for {period} was not approved. Nothing was saved or sent. Correct the deals or plans, then run this workflow again.")
        return
    saved = {r["entry_id"] for r in k.sql_write("Save the month", SAVE_SQL, [compact(out["entries"])])}
    new = [s for s in out["statements"] if s["entryId"] in saved]  # a second run saves nothing and sends nothing
    for s in new: k.gmail("Email each statement", s["email"], s["subject"], s["text"])
    k.sheet_append("Add to payroll sheet", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Payouts", ["period", "repId", "name", "amount", "currency"], [
        {"period": period, "repId": s["repId"], "name": s["name"], "amount": s["payable"] / 100, "currency": data["rules"]["currency"]} for s in new if s["payable"] > 0])


if __name__ == "__main__":
    main(build_input, run, act)
