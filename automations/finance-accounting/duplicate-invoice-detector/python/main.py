"""Find supplier bills that are in Xero twice, before the payment run. See ../README.md."""
import re
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

XERO, AUTH = "https://api.xero.com/api.xro/2.0", "bearer:XERO_ACCESS_TOKEN"
FINDING_COLUMNS = ["pair", "verdict", "on", "supplier", "detail"]
LEGAL = ["LTD", "LIMITED", "LLC", "INC", "GMBH", "BV", "PLC", "CO"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def tenant(k): return {"xero-tenant-id": k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID")}
def plain(s): return re.sub("[^A-Z0-9]", "", (s or "").upper())


# Collect

def read(k, step, path, query, headers=None, item=None):
    rows = k.fetch(step, "GET", f"{XERO}/{path}", headers={**tenant(k), **(headers or {})}, query=query, auth=AUTH, item=item)[path]
    if len(rows) >= 1000: raise SystemExit(f"{step} is cut off at 1000 rows")
    return rows


def group_suppliers(suppliers):
    """Joins records with the same tax number, bank account or name. Returns the group of each contact."""
    group, owner = {}, {}  # owner: first supplier with this tax number, bank account or name
    for c in suppliers:
        name = plain(" ".join(w for w in re.split(r"[\s,]+", c["Name"].upper()) if plain(w) not in LEGAL))
        keys = [(kind, v) for kind, v in (("tax", plain(c.get("TaxNumber"))), ("bank", plain(c.get("BankAccountDetails"))), ("name", name)) if len(v) >= 4]
        known = [group[owner[x]] for x in keys if x in owner]
        mine = known[0] if known else c["ContactID"]
        group = {i: mine if g in known else g for i, g in group.items()}
        group[c["ContactID"]] = mine
        for x in keys: owner.setdefault(x, c["ContactID"])
    return group


def build_input(k):
    now = k.now()
    today = date.fromisoformat(now[:10])
    page = {"page": 1, "pageSize": 1000}
    since = (today - timedelta(days=k.setting("HISTORY_DAYS", 365))).isoformat()
    after = "Date>=DateTime({},{},{})".format(*map(int, since.split("-")))
    open_bills = read(k, "Read open bills", "Invoices", {"where": 'Type=="ACCPAY"', "Statuses": "DRAFT,SUBMITTED,AUTHORISED", **page})
    changed = {"If-Modified-Since": f"{today - timedelta(days=k.setting('PAID_DAYS', 7))}T{now[11:19]}"}
    recent = open_bills + read(k, "Read bills paid lately", "Invoices", {"where": 'Type=="ACCPAY"', "Statuses": "PAID", **page}, changed)
    suppliers = read(k, "Read suppliers", "Contacts", {"where": "IsSupplier==true", **page})
    if not recent: k.stop("No bills to check")

    group = group_suppliers(suppliers)
    group_of = lambda i: group.get(i, i)
    active = {group_of(b["Contact"]["ContactID"]) for b in recent}
    ids = list(dict.fromkeys([b["Contact"]["ContactID"] for b in recent] + [c["ContactID"] for c in suppliers if group_of(c["ContactID"]) in active]))
    history = [b for n, at in enumerate(range(0, len(ids), 40)) for b in read(
        k, "Read paid history", "Invoices", {"where": f'Type=="ACCPAY" AND {after}', "Statuses": "PAID", "ContactIDs": ",".join(ids[at:at + 40]), **page}, item=n)]
    credits_ = read(k, "Read supplier credits", "CreditNotes", {"where": f'Type=="ACCPAYCREDIT" AND {after}', **page})
    reviewed = [{"pair": r["pair"], "verdict": r["verdict"]} for r in k.sheet_rows("Read earlier findings", sheet(k), "Findings") if r.get("pair")]
    emails = {c["ContactID"]: c.get("EmailAddress") or "" for c in suppliers}
    return {
        "now": now, "today": now[:10],
        "bills": [{"id": b["InvoiceID"], "number": b.get("InvoiceNumber") or "", "contactId": b["Contact"]["ContactID"], "supplier": b["Contact"]["Name"], "supplierEmail": emails.get(b["Contact"]["ContactID"], ""),
                   "group": group_of(b["Contact"]["ContactID"]), "date": b["DateString"][:10], "total": b["Total"], "currency": b["CurrencyCode"], "status": b["Status"],
                   "repeating": bool(b.get("RepeatingInvoiceID")), "updated": int(re.search(r"/Date\((\d+)", b["UpdatedDateUTC"])[1])} for b in {b["InvoiceID"]: b for b in recent + history}.values()],
        "suspects": list(dict.fromkeys(b["InvoiceID"] for b in recent)),
        "credits": [{"group": group_of(c["Contact"]["ContactID"]), "date": c["DateString"][:10], "total": c["Total"], "currency": c["CurrencyCode"]} for c in credits_ if c["Status"] not in ("VOIDED", "DELETED")],
        "reviewed": reviewed, "settings": {"sameDays": k.setting("SAME_DAYS", 10), "changeDays": k.setting("CHANGE_DAYS", 90)}}


# Decide

def days_between(a, b): return abs((date.fromisoformat(b) - date.fromisoformat(a)).days)
def same_amount(a, b): return abs(a - b) < 0.005


def tidy(number):
    """Bill numbers as people mistype them: INV-0104l, 1041 and "1041 copy" are all the same number."""
    s = plain(number)
    for word in ("DUPLICATE", "REVISED", "COPY", "DUP"):
        if len(s) > len(word) and s.endswith(word):
            s = s[:-len(word)]
            break
    for word in ("INVOICE", "BILL", "INV", "NO", "NR"):
        if len(s) > len(word) and s.startswith(word):
            s = s[len(word):]
            break
    s = s.replace("O", "0").replace("I", "1").replace("L", "1")
    return re.sub(r"(^|[A-Z])0+(?=\d)", r"\1", s)


def swapped(a, b):
    """Two neighbours changed places, the most common slip when somebody types a number."""
    off = [n for n, (x, y) in enumerate(zip(a, b)) if x != y]
    return len(a) == len(b) and len(off) == 2 and off[1] == off[0] + 1 and a[off[0]] == b[off[1]] and a[off[1]] == b[off[0]]


def compare_numbers(a, b):
    x, y = tidy(a), tidy(b)
    if not x or not y: return "missing"
    if x == y: return "same"
    short, long = sorted((x, y), key=len)
    if len(short) < 5: return "other"
    one_more = len(long) == len(short) + 1 and any(long[:n] + long[n + 1:] == short for n in range(len(long)))
    # One digit that differs is not a slip: 1041 and 1042 are simply two invoices.
    return "near" if swapped(x, y) or one_more else "other"


def weigh(bill, other, family, supplier_credits, settings):
    if bill["repeating"] and other["repeating"]: return None
    number, days = compare_numbers(bill["number"], other["number"]), days_between(bill["date"], other["date"])
    same = same_amount(bill["total"], other["total"])
    slip = not same and swapped(str(int(rnd(bill["total"] * 100))), str(int(rnd(other["total"] * 100))))
    equal = sorted(b["date"] for b in family if same_amount(b["total"], bill["total"]))
    series = len(equal) >= 3 and all(days_between(a, b) >= 6 for a, b in zip(equal, equal[1:]))
    # Utilities and landlords often print the customer number where the bill number should be.
    reused = sum(compare_numbers(b["number"], bill["number"]) == "same" for b in family) >= 3

    if same and number == "same": tier = "possible" if series else "certain"
    elif same and not series and (number == "near" or (number == "missing" and days <= settings["sameDays"])): tier = "likely"
    elif same and not series and number == "other" and days <= settings["sameDays"]: tier = "possible"
    elif slip and number == "same" and not reused: tier = "likely"
    elif number == "same" and not reused and days <= settings["changeDays"]: tier = "possible"
    else: return None

    credited = any(c["group"] == bill["group"] and c["currency"] == bill["currency"] and same_amount(c["total"], other["total"]) and c["date"] >= other["date"] for c in supplier_credits)
    reasons = [{"same": "same number", "near": "number differs by one slip", "missing": "a number is missing", "other": "different numbers"}[number],
               "same amount" if same else "two digits of the amount are swapped" if slip else "different amounts", f"{days} day(s) apart"]
    if bill["contactId"] != other["contactId"]: reasons.append(f"two supplier records ({other['supplier']} and {bill['supplier']})")
    if credited: reasons.append("a credit note for this amount exists")
    if series: reasons.append("the same amount comes regularly")
    return "possible" if credited else tier, reasons


def describe(b): return f"{b['number'] or '(no number)'} of {b['date']} for {b['currency']} {b['total']:.2f}"


def finding(bill, other, tier, reasons, is_new):
    action = "review" if tier != "certain" else "recover" if bill["status"] == "PAID" else "void"
    return {**{f: bill[f] for f in ("supplier", "supplierEmail", "status", "total", "currency")}, "billId": bill["id"], "pair": f"{other['id']}|{bill['id']}", "tier": tier, "action": action, "isNew": is_new,
            "text": f"{bill['supplier']}: bill {describe(bill)} ({bill['status'].lower()}) looks like {describe(other)} ({other['status'].lower()}): {', '.join(reasons)}.",
            "letter": f"our records show that we paid {describe(other)} and also {describe(bill)}. We believe that these are the same delivery."}


def recovery(f):
    amount = f"{f['currency']} {f['total']:.2f}"
    return {"pair": f["pair"], "subject": f"Paid twice: {f['supplier']}, {amount}",
            "text": f"{f['text']}\n\nPlease check both bills. If you agree, send this to {f['supplierEmail'] or 'the supplier'}:\n\nHello,\n\n{f['letter']} "
                    f"Please confirm the credit of {amount} and tell us if you will pay it back or set it off against the next invoice.\n\nThank you."}


def run(data):
    rank = ["certain", "likely", "possible"]
    # Paid bills come first, so an unpaid copy is stopped even when it is the older one.
    ordered = sorted(data["bills"], key=lambda b: (b["status"] != "PAID", b["date"], b["updated"], b["id"]))
    settled = {r["pair"] for r in data["reviewed"] if r["verdict"] != "asked"}
    asked = {r["pair"] for r in data["reviewed"] if r["verdict"] == "asked"}
    findings = []
    for at, bill in enumerate(ordered):
        if bill["id"] not in data["suspects"]: continue
        kin = lambda b, bill=bill: b["group"] == bill["group"] and b["currency"] == bill["currency"]
        family, best = [b for b in ordered if kin(b)], None
        for other in filter(kin, ordered[:at]):
            pair = f"{other['id']}|{bill['id']}"
            found = None if pair in settled else weigh(bill, other, family, data["credits"], data["settings"])
            if found and (not best or rank.index(found[0]) < rank.index(best["tier"])): best = finding(bill, other, *found, pair not in asked)
        if best: findings.append(best)

    void, recover, review = ([f for f in findings if f["action"] == a] for a in ("void", "recover", "review"))
    bullets = lambda some: "\n".join(f"- {f['text']}" for f in some)
    verdict = {"void": "asked", "recover": "paid twice", "review": "reported"}
    ask = (f"These {len(void)} unpaid bill(s) are already in Xero under another entry:\n{bullets(void)}\nVoid all of them? With a no, or without an answer, nothing changes and the question returns "
           'on the next working day. To keep a bill, set its row in the Findings tab to "kept".')
    return {
        "findings": [{n: f[n] for n in ("pair", "tier", "action", "text")} for f in findings],
        "voids": [{**{n: f[n] for n in ("billId", "pair", "supplier", "status", "total", "isNew", "text")}, "closeWith": "VOIDED" if f["status"] == "AUTHORISED" else "DELETED"} for f in void],
        "notes": [{"billId": f["billId"], "text": f"Possible duplicate, please do not pay before it is checked. {f['text']}"[:450]} for f in findings if f["isNew"] and f["status"] != "PAID" and f["tier"] != "possible"],
        "recoveries": [recovery(f) for f in recover],
        "records": [{"pair": f["pair"], "verdict": verdict[f["action"]], "on": data["today"], "supplier": f["supplier"], "detail": f["text"]} for f in findings if f["isNew"]],
        "askText": ask if void else "", "reviewText": f"These bills need a look before the next payment run:\n{bullets(review)}" if review else ""}


# Act

def void_duplicates(k, today, voids, channel):
    fresh = {b["InvoiceID"]: b for b in read(k, "Read bills again", "Invoices", {"IDs": ",".join(v["billId"] for v in voids)})}

    def unchanged(v):
        b = fresh.get(v["billId"])
        return bool(b) and b["Status"] == v["status"] and not b["AmountPaid"] and same_amount(b["Total"], v["total"])

    ready, left = [v for v in voids if unchanged(v)], [v for v in voids if not unchanged(v)]
    for v in ready:
        k.send("Void duplicate", "POST", f"{XERO}/Invoices/{v['billId']}", {"InvoiceID": v["billId"], "Status": v["closeWith"]}, tenant(k), AUTH)
        k.sheet_append("Record voided", sheet(k), "Findings", FINDING_COLUMNS, [{"pair": v["pair"], "verdict": "voided", "on": today, "supplier": v["supplier"], "detail": v["text"]}])
    lines = lambda some: "\n".join(f"- {v['text']}" for v in some)
    report = [f"Voided {len(ready)} duplicate bill(s):\n{lines(ready)}"] if ready else []
    if left: report.append(f"Not touched, because the bill changed after the question:\n{lines(left)}")
    k.slack("Report voided bills", channel, "\n".join(report))


def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#accounts-payable")
    for n in out["notes"]: k.send("Write note in Xero", "PUT", f"{XERO}/Invoices/{n['billId']}/History", {"HistoryRecords": [{"Details": n["text"]}]}, tenant(k), AUTH)
    for r in out["records"]: k.sheet_append("Record finding", sheet(k), "Findings", FINDING_COLUMNS, [r])
    if out["reviewText"]: k.slack("Post review list", channel, out["reviewText"])
    for r in out["recoveries"]: k.gmail("Email credit request draft", k.setting("PAYABLES_EMAIL", "payables@example.com"), r["subject"], r["text"])
    k.sheet_append("Log run", sheet(k), "Runs", ["on", "checked", "toVoid", "paidTwice", "newFindings"],
                   [{"on": data["today"], "checked": len(data["suspects"]), "toVoid": len(out["voids"]), "paidTwice": len(out["recoveries"]), "newFindings": len(out["records"])}])
    if not out["voids"]: return
    if k.approval("Ask to void", channel, out["askText"]):
        # Live, the answer comes with a second run. It covers only the bills that were in the question.
        void_duplicates(k, data["today"], [v for v in out["voids"] if not k.live or not v["isNew"]], channel)
    else: k.slack("Report nothing voided", channel, f"{len(out['voids'])} duplicate bill(s) were not voided and can still be paid. Their history in Xero carries a warning.")


if __name__ == "__main__":
    main(build_input, run, act)
