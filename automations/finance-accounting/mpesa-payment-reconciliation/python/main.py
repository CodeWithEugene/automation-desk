"""Match M-PESA paybill payments to open QuickBooks invoices. See ../README.md."""
import json
import re
import sys
from datetime import datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

MPESA = "https://api.safaricom.co.ke"
QBO_AUTH = "bearer:QBO_ACCESS_TOKEN"
# A rerun with an answer handles exactly the payments somebody was asked about.
ANSWERING = "--approve" in sys.argv or "--reject" in sys.argv
OPEN = "asked" if ANSWERING else "new"
RULES = {"currency": "KES", "unverifiedAfterMinutes": 120, "pageSize": 100, "depositAccountId": "35"}
SAVE = """INSERT INTO mpesa_payments (trans_id, amount, reference, payer, paid_at, received_at, status, note, qbo_id)
    SELECT trans_id, amount, reference, payer, paid_at, now(), status, note, qbo_id FROM json_to_recordset($1::json)
    AS r(trans_id text, amount numeric, reference text, payer text, paid_at text, status text, note text, qbo_id text)
    ON CONFLICT (trans_id) DO UPDATE SET status = EXCLUDED.status, note = EXCLUDED.note, qbo_id = EXCLUDED.qbo_id RETURNING trans_id"""


def qbo(k): return k.setting("QBO_COMPANY_URL", "https://quickbooks.api.intuit.com/v3/company/YOUR_COMPANY_ID")


# Collect

def read_call(k, short_code):
    """Anyone can call a public address, so the shape is checked first."""
    b = k.event("Payment confirmation")
    text = lambda key: str(b.get(key) or "").strip()
    try: amount = float(b.get("TransAmount") or 0)
    except ValueError: amount = 0
    if not (re.fullmatch(r"[A-Z0-9]{10}", text("TransID")) and amount > 0 and re.fullmatch(r"[0-9]{14}", text("TransTime")) and text("BusinessShortCode") == short_code): k.stop("Refused: not a payment to this paybill")
    return text("TransID"), amount, text("BillRefNumber"), " ".join(filter(None, map(text, ("FirstName", "MiddleName", "LastName")))), text("TransTime")


def plan_pull(now, rows, current):
    """Reaches back to the last known payment, so nothing in between is missed. M-PESA times are Nairobi time without an offset."""
    clock = lambda t: datetime.strptime(t, "%Y%m%d%H%M%S")
    nairobi = datetime.strptime(now[:19], "%Y-%m-%dT%H:%M:%S") + timedelta(hours=3)
    start = floor = nairobi - timedelta(hours=47)
    earlier = [clock(r["paid_at"]) for r in rows if r["trans_id"] != current]
    if earlier: start = max(floor, min([max(earlier), *(clock(r["paid_at"]) for r in rows if r["status"] == OPEN)]) - timedelta(minutes=10))
    return f"{start:%Y-%m-%d %H:%M:%S}", f"{nairobi:%Y-%m-%d %H:%M:%S}", f"{nairobi - timedelta(days=7):%Y-%m-%d}"


def records(k, step, entity, query):
    data = k.fetch(step, "GET", qbo(k) + "/query", query={"query": query}, auth=QBO_AUTH)["QueryResponse"].get(entity, [])
    if len(data) >= 1000: raise SystemExit(f"{step} returned 1000 records or more. Narrow the query before trusting a match")
    return data


def build_input(k):
    short_code = k.setting("MPESA_SHORTCODE", "600638")
    payment = read_call(k, short_code)
    stored = k.sql_write("Store payment", "INSERT INTO mpesa_payments (trans_id, amount, reference, payer, paid_at, received_at, status) "
                "VALUES ($1, $2::numeric, $3, $4, $5, now(), 'new') ON CONFLICT (trans_id) DO NOTHING RETURNING trans_id", payment)
    if not stored and not ANSWERING: k.stop("Already stored. If its run failed, the next payment picks it up")
    now = k.now()
    rows = k.sql_rows("Load recent payments", """SELECT trans_id, amount::float8 AS amount, reference, payer, paid_at,
        to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS received_at, status
        FROM mpesa_payments WHERE received_at > now() - interval '47 hours' ORDER BY paid_at""")
    start, end, since = plan_pull(now, rows, payment[0])
    token = k.fetch("Get M-PESA token", "GET", f"{MPESA}/oauth/v1/generate", query={"grant_type": "client_credentials"}, auth="basic:MPESA_CONSUMER_KEY:MPESA_CONSUMER_SECRET")["access_token"]
    reply = k.fetch("Pull transactions", "POST", f"{MPESA}/pulltransactions/v1/query", headers={"authorization": f"Bearer {token}"},
                    body={"ShortCode": short_code, "StartDate": start, "EndDate": end, "OffSetValue": "0"})
    nested = reply.get("Response")
    page = [t for part in nested for t in part] if isinstance(nested, list) else []  # the list is nested twice, and is text when empty
    return {
        "now": now, "settings": json.loads(k.setting("MATCH_RULES", json.dumps(RULES))),
        "payments": [{"transId": r["trans_id"], "amount": r["amount"], "reference": r["reference"], "payer": r["payer"], "paidAt": r["paid_at"], "receivedAt": r["received_at"]} for r in rows if r["status"] == OPEN],
        "known": [r["trans_id"] for r in rows] + ([t["transactionId"] for t in page] if ANSWERING else []),
        "pulled": [{"transId": t["transactionId"], "amount": float(t["amount"]), "reference": str(t.get("billreference") or "").strip(), "phone": str(t.get("msisdn") or ""),
                    "payer": t.get("sender") or "", "paidAt": re.sub(r"[^0-9]", "", t["trxDate"])[:14]} for t in page],
        "invoices": [{"id": i["Id"], "number": i.get("DocNumber") or "", "customerId": i["CustomerRef"]["value"], "customerName": i["CustomerRef"].get("name") or "", "balance": i["Balance"],
                      "dueDate": i.get("DueDate") or "", "email": (i.get("BillEmail") or {}).get("Address") or ""} for i in records(k, "Read open invoices", "Invoice", "select * from Invoice where Balance > '0' maxresults 1000")],
        "customers": [{"id": c["Id"], "name": c["DisplayName"], "phones": [n for f in ("PrimaryPhone", "Mobile", "AlternatePhone") if (n := (c.get(f) or {}).get("FreeFormNumber"))],
                       "email": (c.get("PrimaryEmailAddr") or {}).get("Address") or ""} for c in records(k, "Read customers", "Customer", "select * from Customer where Active = true maxresults 1000")],
        "booked": [p["PaymentRefNum"] for p in records(k, "Read booked payments", "Payment", f"select * from Payment where TxnDate >= '{since}' maxresults 1000") if p.get("PaymentRefNum")],
    }


# Decide

def plain(s): return re.sub(r"[^A-Z0-9]", "", s.upper())


def serial(s):
    """Last run of digits without leading zeros: "INV-2026-01042" and "inv 1042" both give "1042"."""
    return (re.findall(r"[0-9]+", s) or [""])[-1].lstrip("0")


def phone_key(s):
    d = re.sub(r"[^0-9]", "", s)
    return d[-9:] if len(d) >= 9 and "*" not in s else ""


def one_slip(a, b):
    """One wrong, missing, extra or swapped digit."""
    if len(a) == len(b):
        off = [i for i in range(len(a)) if a[i] != b[i]]
        return len(off) == 1 or (len(off) == 2 and off[1] == off[0] + 1 and a[off[0]] == b[off[1]] and a[off[1]] == b[off[0]])
    long, short = (a, b) if len(a) > len(b) else (b, a)
    return len(long) == len(short) + 1 and any(long[:i] + long[i + 1:] == short for i in range(len(long)))


def identify(p, invoices, customers):
    """(sure, invoices, customer, why). A sure match may be booked at once; anything else needs a person."""
    is_open = [i for i in invoices if i["balance"] > 0]

    def by_phone(key):
        hit = [c for c in customers if key and key in map(phone_key, c["phones"])]
        return hit[0] if len(hit) == 1 else None
    ref, digits, payer = plain(p["reference"]), serial(p["reference"]), by_phone(phone_key(p["phone"]))
    long = len(digits) >= 3
    hit = [i for i in is_open if ref and plain(i["number"]) == ref]
    if len(hit) != 1 and long: hit = [i for i in is_open if serial(i["number"]) == digits]
    if len(hit) == 1: return True, hit, None, f"The account number is invoice {hit[0]['number']}"

    amount_fits = lambda i: i["balance"] == p["amount"]
    phone_fits = lambda i: payer is not None and i["customerId"] == payer["id"]
    near = [i for i in is_open if long and one_slip(serial(i["number"]), digits)]
    both = [i for i in near if amount_fits(i) and phone_fits(i)]
    if len(both) == 1: return True, both, None, f"The account number is one digit off invoice {both[0]['number']}, and phone and amount agree"
    either = [i for i in near if amount_fits(i) or phone_fits(i)]
    if len(either) == 1: return False, either, None, f"The account number is one digit off invoice {either[0]['number']}, and only the {'amount' if amount_fits(either[0]) else 'phone'} agrees"

    if customer := by_phone(phone_key(p["reference"])) or payer:
        mine = sorted((i for i in is_open if i["customerId"] == customer["id"]), key=lambda i: i["dueDate"] + i["number"])
        same, phone = [i for i in mine if amount_fits(i)], f"The phone belongs to {customer['name']}"
        if len(same) == 1: return True, same, customer, f"{phone} and the amount is exactly invoice {same[0]['number']}"
        if len(mine) > 1 and rnd(sum(i["balance"] for i in mine), 2) == p["amount"]: return True, mine, customer, f"{phone} and the amount clears all {len(mine)} open invoices"
        if mine: return False, mine, customer, f"{phone}, but no invoice number or exact amount fits. Oldest invoice first"
        return False, [], customer, f"{phone}, who has no open invoice. Keep it as credit"
    same = [i for i in is_open if amount_fits(i)]
    return (False, same, None, f"Only the amount fits, invoice {same[0]['number']} of {same[0]['customerName']}") if len(same) == 1 else None


def decide(p, now, s, listed, booked, ledger, customers):
    cur, money = s["currency"], f"{s['currency']} {num(p['amount'])}"
    source = f"{p['transId']}: {money} from {p['payer'] or 'unknown payer'}, account \"{p['reference']}\""

    def make(outcome, why, **more):
        return {"transId": p["transId"], "outcome": outcome, "recovered": p.get("recovered", False), "why": why, "lines": [], "credit": 0, "email": "", "receipt": "", "payment": None, "text": f"{source}. {why}.",
                "row": {"trans_id": p["transId"], "amount": p["amount"], "reference": p["reference"], "payer": p["payer"], "paid_at": p["paidAt"],
                        "status": {"apply": "settled", "suggest": "asked"}.get(outcome, outcome), "note": why, "qbo_id": ""}, **more}
    real = listed.get(p["transId"])
    if not real:
        minutes = int((datetime.fromisoformat(now[:19]) - datetime.fromisoformat(p["receivedAt"][:19])).total_seconds() // 60)
        if minutes >= s["unverifiedAfterMinutes"]: return make("suspect", f"M-PESA does not list it after {minutes} minutes. Do not release goods against it")
        return make("pending", "M-PESA does not list it yet")
    if real["amount"] != p["amount"]: return make("mismatch", f"M-PESA lists {cur} {num(real['amount'])} for this receipt. Nothing was booked")
    if p["transId"] in booked: return make("booked", "It is already in QuickBooks")
    found = identify(p, ledger, customers)
    if not found: return make("suspense", "No open invoice or customer fits")

    sure, invoices, customer, why = found
    left, lines = p["amount"], []
    for inv in invoices:
        if left <= 0: break
        amount = min(inv["balance"], left)
        inv["balance"], left = rnd(inv["balance"] - amount, 2), rnd(left - amount, 2)
        lines.append({"invoiceId": inv["id"], "number": inv["number"], "amount": amount, "stillDue": inv["balance"]})
    customer_id = customer["id"] if customer else invoices[0]["customerId"]
    customer = next((c for c in customers if c["id"] == customer_id), None)
    name = customer["name"] if customer else invoices[0]["customerName"]
    day = f"{p['paidAt'][:4]}-{p['paidAt'][4:6]}-{p['paidAt'][6:8]}"
    plan = ", ".join([f"{num(l['amount'])} to invoice {l['number']}" for l in lines] + ([f"{num(left)} as credit"] if left > 0 else []))
    return make("apply" if sure else "suggest", why, lines=lines, credit=left, email=(invoices[0]["email"] if invoices else "") or (customer or {}).get("email", ""), receipt="\n".join([
        f"We received {money} by M-PESA on {day}, receipt {p['transId']}.", *(f"Invoice {l['number']}: {num(l['amount'])} applied, {num(l['stillDue'])} still due." for l in lines),
        *([f"{num(left)} is kept as credit on your account."] if left > 0 else [])]), payment={
        "TotalAmt": p["amount"], "TxnDate": day, "PaymentRefNum": p["transId"], "PrivateNote": f"M-PESA, account \"{p['reference']}\". {why}.", "CustomerRef": {"value": customer_id},
        "DepositToAccountRef": {"value": s["depositAccountId"]}, "Line": [{"Amount": l["amount"], "LinkedTxn": [{"TxnId": l["invoiceId"], "TxnType": "Invoice"}]} for l in lines]},
        text=f"{source}. {why}. Plan for {name}: {plan}.")


def run(data):
    s, now, listed = data["settings"], data["now"], {x["transId"]: x for x in data["pulled"]}
    ledger = [dict(i) for i in data["invoices"]]  # balances fall as payments are applied
    queue = [{**p, "phone": listed.get(p["transId"], {}).get("phone", ""), "payer": p["payer"] or listed.get(p["transId"], {}).get("payer", "")} for p in data["payments"]]
    queue += [{**x, "receivedAt": now, "recovered": True} for x in data["pulled"] if x["transId"] not in data["known"]]
    decisions = [decide(p, now, s, listed, data["booked"], ledger, data["customers"]) for p in sorted(queue, key=lambda p: p["paidAt"] + p["transId"])]
    pick = lambda *outcomes: [d for d in decisions if d["outcome"] in outcomes]
    post, suggest = pick("apply"), pick("suggest")
    alerts = [d["text"] for d in pick("suspense", "suspect", "mismatch")]
    alerts += [f"{d['transId']}: {s['currency']} {num(d['credit'])} more than was owed is kept as credit." for d in post if d["credit"] > 0]
    if len(data["pulled"]) >= s["pageSize"]: alerts.append(f"M-PESA returned {len(data['pulled'])} payments, a full page. Check the M-PESA portal for any that are missing here.")
    return {
        "decisions": decisions, "post": post, "suggest": suggest, "close": pick("booked", "suspense", "suspect", "mismatch"), "waiting": len(pick("pending")),
        "approvalText": "\n".join([f"{len(suggest)} M-PESA payment(s) need a decision. Book them as planned?", *(f"- {d['text']}" for d in suggest)]) if suggest else "",
        "alertText": "\n".join(["M-PESA payments that need attention:", *(f"- {a}" for a in alerts)]) if alerts else "",
    }


# Act

def act(k, _data, out):
    channel = k.setting("SLACK_CHANNEL", "#receivables")
    save = lambda step, rows: k.sql_write(step, SAVE, [rows])

    def book(d):
        r = k.send("Book payment", "POST", f"{qbo(k)}/payment?requestid={d['transId']}", d["payment"], auth=QBO_AUTH)  # a repeat returns the first result
        save("Save booking", [{**d["row"], "status": "settled", "qbo_id": r["Payment"]["Id"]}])
        if d["email"]: k.gmail("Email receipt", d["email"], f"Payment received, {d['transId']}", d["receipt"])
    for d in out["post"]: book(d)
    if out["close"]: save("Save closed payments", [d["row"] for d in out["close"]])
    if out["alertText"]: k.slack("Alert receivables", channel, f":warning: {out['alertText']}")
    if not out["suggest"]: return
    save("Mark as asked", [d["row"] for d in out["suggest"]])
    if k.approval("Ask accountant", channel, out["approvalText"]):
        for d in out["suggest"]: book(d)
    else:
        save("Park the money", [{**d["row"], "status": "suspense"} for d in out["suggest"]])
        k.slack("Confirm parking", channel, "Not booked. Book these by hand once the payer is known: " + ", ".join(d["transId"] for d in out["suggest"]))


if __name__ == "__main__":
    main(build_input, run, act)
