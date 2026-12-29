"""Three-way match of supplier invoices against order and goods receipt. See ../README.md."""
import json
import re
import sys
from datetime import date, timedelta
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

AUTH = "header:Authorization:ERPNEXT_TOKEN"  # the whole value: "token KEY:SECRET"
CLOSED = ("Draft", "On Hold", "Closed", "Cancelled")
RULES = {"companyCurrency": "KES", "priceTolerancePct": 2, "qtyTolerancePct": 1, "toleranceAmount": 500, "maxToleratedAmount": 1000, "approvalAmount": 500000,
         "chaseAfterDays": 3, "escalateAfterDays": 7, "serviceItemGroups": ["Services"], "receivingEmail": "stores@example.com", "financeEmail": "ap@example.com"}


def erp(k, doctype): return k.setting("ERPNEXT_URL", "https://erp.example.com") + "/api/resource/" + quote(doctype)


# Collect

def child(doctype, *names): return [f"`tab{doctype}`.`{n}` as {alias}" for n, alias in names]


def rows(k, step, doctype, fields, filters):
    """One row per child line when `fields` names a child table."""
    data = k.fetch(step, "GET", erp(k, doctype), auth=AUTH, query={"fields": json.dumps(fields, separators=(",", ":"), ensure_ascii=False), "filters": json.dumps(filters, separators=(",", ":"), ensure_ascii=False), "limit_page_length": 1000})["data"]
    if len(data) >= 1000: raise SystemExit(f"{step} returned 1000 rows or more. Narrow the query before trusting a match")
    return data


def build_input(k):
    now, rules = k.now(), k.setting("MATCH_RULES", json.dumps(RULES))
    drafts = k.fetch("List draft invoices", "GET", erp(k, "Purchase Invoice"), auth=AUTH, query={
        "fields": '["name"]', "filters": '[["docstatus","=",0],["is_return","=",0]]', "order_by": "bill_date asc", "limit_page_length": 50})["data"]
    if not drafts: k.stop("No draft invoices")
    docs = [k.fetch("Read invoice", "GET", erp(k, "Purchase Invoice") + "/" + quote(d["name"], safe=""), auth=AUTH, item=i)["data"] for i, d in enumerate(drafts)]
    unique = lambda values: list(dict.fromkeys(v for v in values if v)) or [""]
    orders, suppliers = unique(l.get("purchase_order") for d in docs for l in d["items"]), unique(d["supplier"] for d in docs)
    since = (date.fromisoformat(now[:10]) - timedelta(days=365)).isoformat()

    ordered = rows(k, "Read orders", "Purchase Order", ["name", "supplier", "currency", "status", "owner", "net_total", "total_taxes_and_charges", *child(
        "Purchase Order Item", ("name", "po_line"), ("item_group", "item_group"), ("stock_qty", "stock_qty"), ("net_rate", "net_rate"), ("conversion_factor", "conversion_factor"))], [["name", "in", orders]])
    received = rows(k, "Read receipts", "Purchase Receipt", ["name", *child(
        "Purchase Receipt Item", ("purchase_order_item", "po_line"), ("stock_qty", "stock_qty"), ("rejected_qty", "rejected_qty"), ("conversion_factor", "conversion_factor"))],
        [["docstatus", "=", 1], ["Purchase Receipt Item", "purchase_order", "in", orders]])
    billed = rows(k, "Read billed lines", "Purchase Invoice", ["name", *child("Purchase Invoice Item", ("po_detail", "po_line"), ("stock_qty", "stock_qty"))],
                  [["docstatus", "=", 1], ["Purchase Invoice Item", "purchase_order", "in", orders]])
    posted = rows(k, "Read posted numbers", "Purchase Invoice", ["name", "supplier", "bill_no"],
                  [["docstatus", "=", 1], ["is_return", "=", 0], ["supplier", "in", suppliers], ["posting_date", ">=", since]])
    earlier = k.sql_rows("Read earlier decisions", "SELECT DISTINCT ON (invoice) invoice, status, stage, reasons FROM ap_match_log "
                         "WHERE invoice IN (SELECT json_array_elements_text($1::json)) ORDER BY invoice, decided_at DESC", [[d["name"] for d in docs]])

    unit = lambda rate, factor: rnd(rate / (factor or 1), 6)  # price per stock unit
    return {
        "now": now, "settings": json.loads(rules),
        "invoices": [{
            "name": d["name"], "supplier": d["supplier"], "supplierName": d["supplier_name"], "billNo": d.get("bill_no") or "", "billDate": d.get("bill_date") or d["posting_date"],
            "currency": d["currency"], "conversionRate": d["conversion_rate"], "charges": d.get("total_taxes_and_charges") or 0, "total": d["grand_total"],
            "lines": [{"item": l.get("item_code") or l["item_name"], "qty": l["stock_qty"], "price": unit(l["net_rate"], l["conversion_factor"]),
                       "order": l.get("purchase_order"), "poLine": l.get("po_detail")} for l in d["items"]]} for d in docs],
        "orderLines": [{"line": o["po_line"], "order": o["name"], "supplier": o["supplier"], "currency": o["currency"], "status": o["status"], "buyer": o["owner"], "orderNet": o["net_total"],
                        "orderCharges": o["total_taxes_and_charges"] or 0, "itemGroup": o["item_group"] or "", "qty": o["stock_qty"], "price": unit(o["net_rate"], o["conversion_factor"])} for o in ordered],
        "receipts": [{"poLine": r["po_line"], "accepted": r["stock_qty"], "rejected": r["rejected_qty"] * (r["conversion_factor"] or 1)} for r in received],
        "billed": [{"poLine": b["po_line"], "qty": b["stock_qty"]} for b in billed],
        "posted": [{"name": p["name"], "supplier": p["supplier"], "billNo": p["bill_no"] or ""} for p in posted],
        "earlier": [{"invoice": e["invoice"], "status": e["status"], "stage": e["stage"], "reasons": e["reasons"]} for e in earlier],
    }


# Decide

def plain_number(text):
    """"KT/097", "kt 097" and "KT-097" are the same supplier document."""
    return re.sub(r"[^A-Z0-9]", "", text.upper())


def order_problem(line, order, inv):
    if not line["poLine"]: return "no purchase order on this line"
    if not order: return f"order line not found on {line['order']}"
    if order["supplier"] != inv["supplier"]: return f"{order['order']} belongs to {order['supplier']}"
    if order["status"] in CLOSED: return f"{order['order']} is {order['status'].lower()}"
    if order["currency"] != inv["currency"]: return f"invoiced in {inv['currency']}, ordered in {order['currency']}"
    return None


def check_line(line, order, inv, s, data, claimed, taken, found):
    """Compares one line with its order and receipts. Returns the money value of the differences that were let through."""
    tolerated, qty, cur = 0, line["qty"], s["companyCurrency"]
    base = lambda amount: rnd(amount * inv["conversionRate"], 2)
    over = line["price"] - order["price"]
    over_pct = rnd(over / order["price"] * 100, 2) if order["price"] > 0 else 100 if over > 0 else 0
    over_value = base(over * qty)
    if over_pct > s["priceTolerancePct"] or over_value > s["toleranceAmount"]:
        found["dispute"].append(f"{line['item']}: price {num(rnd(line['price'], 2))} against {num(rnd(order['price'], 2))} ordered, {num(over_pct)}% or {num(over_value)} {cur} too much")
    elif over_value > 0: tolerated += over_value

    # Accepted goods only. The order's own received_qty also counts rejected goods.
    mine = [r for r in data["receipts"] if r["poLine"] == line["poLine"]]
    accepted, rejected = sum(r["accepted"] for r in mine), sum(r["rejected"] for r in mine)
    gone = sum(b["qty"] for b in data["billed"] if b["poLine"] == line["poLine"]) + claimed.get(line["poLine"], 0) + sum(q for l, q in taken if l == line["poLine"])
    left = max(0, order["qty"] - gone)
    ready = left if order["itemGroup"] in s["serviceItemGroups"] else max(0, accepted - gone)
    short = rnd(qty - ready, 3)
    if short > 0:
        short_value = base(short * line["price"])
        if short / qty * 100 <= s["qtyTolerancePct"] and short_value <= s["toleranceAmount"]: tolerated += short_value
        elif qty > left: found["dispute"].append(f"{line['item']}: {num(qty)} invoiced, only {num(rnd(left, 3))} ordered and not yet billed")
        elif rejected > 0 and accepted + rejected - gone >= qty: found["dispute"].append(f"{line['item']}: {num(short)} of {num(qty)} were rejected at receipt")
        else: found["wait"].append(f"{line['item']}: {num(short)} of {num(qty)} not booked in yet")
    return tolerated


def match(inv, data, claimed, seen):
    s, cur = data["settings"], data["settings"]["companyCurrency"]
    found, taken, tolerated, expected, buyer = {"block": [], "dispute": [], "wait": []}, [], 0, 0, None
    key = (inv["supplier"], plain_number(inv["billNo"]))
    if not key[1]: found["block"].append("supplier invoice number is missing")
    else:
        if key in seen: found["block"].append(f"same supplier and invoice number as {seen[key]}")
        seen.setdefault(key, inv["name"])
    if not inv["lines"]: found["block"].append("the invoice has no lines")

    for line in inv["lines"]:
        order = next((o for o in data["orderLines"] if o["line"] == line["poLine"]), None)
        if order and not buyer and "@" in order["buyer"]: buyer = order["buyer"]
        if problem := order_problem(line, order, inv):
            found["block"].append(f"{line['item']}: {problem}")
            continue
        if order["orderNet"] > 0: expected += line["qty"] * line["price"] * order["orderCharges"] / order["orderNet"]
        tolerated += check_line(line, order, inv, s, data, claimed, taken, found)
        taken.append((line["poLine"], line["qty"]))

    if not found["block"]:
        extra = rnd((inv["charges"] - expected) * inv["conversionRate"], 2)
        if extra > s["toleranceAmount"]: found["dispute"].append(f"tax and charges are {num(extra)} {cur} above the order's share")
        elif extra > 0: tolerated += extra
        tolerated = rnd(tolerated, 2)
        if tolerated > s["maxToleratedAmount"]: found["dispute"].append(f"small differences add up to {num(tolerated)} {cur}, limit {num(s['maxToleratedAmount'])}")
    status = next((kind for kind in found if found[kind]), "match")
    if status == "match":
        for line, qty in taken: claimed[line] = claimed.get(line, 0) + qty
    return status, [r for kind in found.values() for r in kind], tolerated if status == "match" else 0, buyer


def decide(inv, data, claimed, seen):
    s = data["settings"]
    status, reasons, tolerated, buyer = match(inv, data, claimed, seen)
    days = (date.fromisoformat(data["now"][:10]) - date.fromisoformat(inv["billDate"][:10])).days
    stage = 0 if status != "wait" else 2 if days >= s["escalateAfterDays"] else 1 if days >= s["chaseAfterDays"] else 0
    last = next((e for e in data["earlier"] if e["invoice"] == inv["name"]), None)
    route = {"block": "block", "dispute": "dispute", "wait": "chase" if stage else "quiet", "match": "post"}[status]
    if status == "match":
        if last and last["status"] == "declined": route = "unchanged"
        elif inv["total"] * inv["conversionRate"] >= s["approvalAmount"]: route = "approve"
    elif last and last["status"] == status and (last["stage"] >= stage if status == "wait" else last["reasons"] == "; ".join(reasons)): route = "unchanged"

    head = f"{inv['supplierName']} invoice {inv['billNo'] or 'without a number'} ({inv['name']}), {num(rnd(inv['total'], 2))} {inv['currency']}"
    ask = {"chase": f"It has waited {days} days. Please confirm the delivery or cancel the rest of the order." if stage == 2 else "If the goods arrived, please book the receipt. The invoice is matched again every hour.",
           "dispute": "The invoice is on hold. Please agree a credit note with the supplier, or correct the order or receipt.",
           "block": "The invoice is on hold and cannot be matched. Please check it before anything is posted."}.get(route)
    return {
        "invoice": inv["name"], "status": status, "stage": stage, "route": route, "reasons": reasons, "tolerated": tolerated, "days": days,
        "to": s["receivingEmail"] if route == "chase" and stage == 1 else buyer or s["financeEmail"],
        "subject": f"{'Goods not booked in' if route == 'chase' else 'Invoice on hold'}: {inv['billNo']}, {inv['supplierName']}",
        "head": head, "text": "\n".join([f"{head}.", *(f"- {r}" for r in reasons), ask]) if ask else head,
    }


def run(data):
    claimed, seen = {}, {}  # claimed: quantity taken by invoices matched earlier in this run
    for p in data["posted"]: seen.setdefault((p["supplier"], plain_number(p["billNo"])), p["name"])
    results = [decide(inv, data, claimed, seen) for inv in sorted(data["invoices"], key=lambda i: i["billDate"] + i["name"])]
    s, count = data["settings"], lambda route: sum(r["route"] == route for r in results)
    approvals = [r for r in results if r["route"] == "approve"]
    ask = f"{len(approvals)} matched invoice(s) at or above {num(s['approvalAmount'])} {s['companyCurrency']}. Order, receipt and price agree. Post them?"
    return {
        "results": results, "approvals": approvals, "changes": [r for r in results if r["route"] not in ("approve", "unchanged")],
        "approvalText": "\n".join([ask, *(f"- {r['head']}" for r in approvals)]) if approvals else "",
        "summary": f"Invoice matching: {count('post')} posted, {count('approve')} sent for approval, {count('dispute')} disputed, {count('block')} blocked, "
                   f"{count('chase')} chased, {count('quiet')} waiting for goods, {count('unchanged')} unchanged.",
    }


# Act

def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#accounts-payable")
    update = lambda step, r, body: k.send(step, "PUT", erp(k, "Purchase Invoice") + "/" + quote(r["invoice"], safe=""), body, auth=AUTH)
    hold = lambda step, r: update(step, r, {"on_hold": 1, "hold_comment": "; ".join(r["reasons"])})
    for r in out["changes"]:
        if r["route"] == "post": update("Post invoice", r, {"docstatus": 1})
        elif r["route"] == "dispute":
            hold("Hold disputed invoice", r)
            k.gmail("Email buyer", r["to"], r["subject"], r["text"])
        elif r["route"] == "block":
            hold("Hold blocked invoice", r)
            k.slack("Alert accounts payable", channel, f":warning: {r['text']}")
        elif r["route"] == "chase": k.gmail("Chase the receipt", r["to"], r["subject"], r["text"])
        # After the action, so a failed action is tried again.
        k.sql_write("Save decision", "INSERT INTO ap_match_log (invoice, status, stage, reasons, decided_at) VALUES ($1, $2, $3::int, $4, $5::timestamptz) RETURNING invoice",
                    [r["invoice"], r["status"], r["stage"], "; ".join(r["reasons"]), data["now"]])
    if out["changes"]: k.slack("Post run summary", channel, out["summary"])
    if not out["approvals"]: return
    if k.approval("Ask finance", channel, out["approvalText"]):
        for r in out["approvals"]:
            update("Post approved invoice", r, {"docstatus": 1})
            k.sql_write("Save approval", "INSERT INTO ap_match_log (invoice, status, stage, reasons, decided_at) VALUES ($1, 'match', 0, 'approved by finance', $2::timestamptz) RETURNING invoice", [r["invoice"], data["now"]])
    else:
        k.sql_write("Save refusal", "INSERT INTO ap_match_log (invoice, status, stage, reasons, decided_at) SELECT value, 'declined', 0, 'declined by finance', $2::timestamptz "
                    "FROM json_array_elements_text($1::json) RETURNING invoice", [[r["invoice"] for r in out["approvals"]], data["now"]])
        k.slack("Confirm refusal", channel, "Not posted. These stay as drafts for accounts payable:\n" + "\n".join(f"- {r['head']}" for r in out["approvals"]))


if __name__ == "__main__":
    main(build_input, run, act)
