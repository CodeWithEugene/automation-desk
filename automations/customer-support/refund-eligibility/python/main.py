"""Refund eligibility check with the evidence and the exact amount. See ../README.md."""
import json
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

ZENDESK_AUTH = "basic:ZENDESK_EMAIL_TOKEN:ZENDESK_API_TOKEN"
LOG = ["loggedAt", "ticketId", "orderName", "status", "amount", "doubts", "detail"]
REASONS = {"changed_mind": "changed their mind", "damaged": "arrived damaged", "wrong_item": "wrong item", "not_received": "did not arrive"}
BLOCKING = ["NEEDS_RESPONSE", "UNDER_REVIEW", "LOST", "ACCEPTED"]
HEADINGS = {"return_first": "Within policy, after the item is back.", "ask": "Something is missing.", "wait": "Too early to refund.", "decline": "Outside the policy.",
            "dispute": "Do not refund. A payment dispute is open or lost.", "manual": "Check this one by hand.", "done": "Already handled."}

FIND = ("query($q: String!) { orders(first: 5, query: $q) { nodes { id name email cancelledAt presentmentCurrencyCode totalRefundedSet { presentmentMoney { amount } } disputes { status } "
        "fulfillments(first: 20) { createdAt deliveredAt fulfillmentLineItems(first: 50) { nodes { lineItem { id } } } } lineItems(first: 50) { nodes { id sku title refundableQuantity product { productType } } } } } }")
QUOTE = ("query($id: ID!, $lines: [RefundLineItemInput!], $shipping: Boolean) { order(id: $id) { suggestedRefund(refundLineItems: $lines, refundShipping: $shipping) { amountSet { presentmentMoney { amount } } "
         "suggestedTransactions { gateway amountSet { presentmentMoney { amount } } parentTransaction { id } } } } }")
OTHERS = "query($q: String!) { orders(first: 50, reverse: true, query: $q) { nodes { name totalPriceSet { shopMoney { amount } } totalRefundedSet { shopMoney { amount } } refunds(first: 10) { createdAt } } } }"
AGAIN = "query($id: ID!) { order(id: $id) { totalRefundedSet { presentmentMoney { amount } } disputes { status } } }"
REFUND = ("mutation($input: RefundInput!, $key: String!) { refundCreate(input: $input) @idempotent(key: $key) { refund { id totalRefundedSet { presentmentMoney { amount } } } userErrors { field message } } }")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def ticket_url(k, ticket_id): return f"{k.setting('ZENDESK_URL', 'https://example.zendesk.com')}/api/v2/tickets/{ticket_id}"
def cents(amount): return rnd(float(amount) * 100)


def shopify(call, k, step, query, variables):
    return call(step, "POST", k.setting("SHOPIFY_URL", "https://example.myshopify.com/admin/api/2026-10/graphql.json"), body={"query": query, "variables": variables}, auth="header:X-Shopify-Access-Token:SHOPIFY_ACCESS_TOKEN")


# Collect

def read_items(text):
    """'MUG-02 x2, TEA-01' becomes two items. An empty field means the whole order."""
    asked = {}
    for part in filter(None, (p.strip() for p in re.split(r"[,;\n]", text.upper()))):
        sku, _, tail = part.rpartition(" X")
        counted = bool(sku) and re.fullmatch(r"[0-9]{1,4}", tail.strip()) is not None and int(tail) > 0
        sku = sku.strip() if counted else part
        asked[sku] = asked.get(sku, 0) + (int(tail) if counted else 1)
    return [{"sku": s, "quantity": q} for s, q in sorted(asked.items())]


def match_items(answer, order_name, asked):
    orders = (answer.get("data") or {}).get("orders")
    problem = None if orders else f"Shopify did not answer: {(answer.get('errors') or [{'message': 'unknown error'}])[0]['message']}"
    found = next((o for o in (orders or {"nodes": []})["nodes"] if o["name"].upper() == order_name.upper()), None)
    if not found: return problem, None, [], [], False
    last = lambda dates: max(filter(None, dates), default=None)
    items = []
    for line in found["lineItems"]["nodes"]:
        parcels = [f for f in found["fulfillments"] if any(n["lineItem"]["id"] == line["id"] for n in f["fulfillmentLineItems"]["nodes"])]
        items.append({"id": line["id"], "sku": (line["sku"] or "").upper(), "title": line["title"], "productType": (line["product"] or {}).get("productType") or "", "refundableQuantity": line["refundableQuantity"],
                      "shippedAt": last(f["createdAt"] for f in parcels), "deliveredAt": last(f["deliveredAt"] for f in parcels) if parcels and all(f["deliveredAt"] for f in parcels) else None})
    by_sku = {i["sku"]: i for i in reversed(items)}
    if asked: wanted = [{**by_sku[a["sku"]], "quantity": a["quantity"]} for a in asked if a["sku"] in by_sku]
    else: wanted = [{**i, "quantity": i["refundableQuantity"]} for i in items if i["refundableQuantity"] > 0]
    order = {"id": found["id"], "name": found["name"], "email": found["email"] or "", "currency": found["presentmentCurrencyCode"], "cancelledAt": found["cancelledAt"],
             "refundedCents": cents(found["totalRefundedSet"]["presentmentMoney"]["amount"]), "disputes": [d["status"] for d in found["disputes"]]}
    return problem, order, wanted, [a["sku"] for a in asked if a["sku"] not in by_sku], bool(wanted) and all(i["quantity"] <= i["refundableQuantity"] for i in wanted)


def build_input(k):
    url, now = ticket_url(k, int(k.event("Refund requested")["ticket_id"])), k.now()
    answer = k.fetch("Fetch ticket", "GET", url, query={"include": "users"}, auth=ZENDESK_AUTH)
    ticket = answer["ticket"]
    comments = k.fetch("Fetch comments", "GET", url + "/comments", query={"sort_order": "desc"}, auth=ZENDESK_AUTH)["comments"]
    fields = {f["id"]: str(f["value"] or "").strip() for f in ticket["custom_fields"]}
    field = lambda name, default: fields.get(k.setting(name, default), "")
    digits = re.sub(r"[^A-Za-z0-9-]", "", field("ORDER_FIELD", 3601))
    order_name, asked = f"#{digits}" if digits else None, read_items(field("ITEMS_FIELD", 3603))
    reason = field("REASON_FIELD", 3602)
    settled = next((r for r in k.sheet_rows("Read refund log", sheet(k), "Decisions") if str(r.get("ticketId")) == str(ticket["id"]) and r["status"] == "refunded"), None)

    problem, order, items, unknown, priced, quote, history, policy = None, None, [], [], False, None, [], []
    if order_name and not settled:
        problem, order, items, unknown, priced = match_items(shopify(k.fetch, k, "Find order", FIND, {"q": f"name:{order_name}"}), order_name, asked)
    if priced:
        lines = [{"lineItemId": i["id"], "quantity": i["quantity"], "restockType": "NO_RESTOCK"} for i in items]
        priced_order = (shopify(k.fetch, k, "Ask Shopify for the amount", QUOTE, {"id": order["id"], "lines": lines, "shipping": reason != "changed_mind"}).get("data") or {}).get("order")
        if s := (priced_order or {}).get("suggestedRefund"):
            quote = {"amountCents": cents(s["amountSet"]["presentmentMoney"]["amount"]), "transactions": [
                {"gateway": t["gateway"], "amount": t["amountSet"]["presentmentMoney"]["amount"], "parentId": (t["parentTransaction"] or {}).get("id")} for t in s["suggestedTransactions"]]}
        others = shopify(k.fetch, k, "Find other orders", OTHERS, {"q": f"email:{json.dumps(order['email'])}"}).get("data") or {"orders": {"nodes": []}}
        history = [{"name": o["name"], "totalCents": cents(o["totalPriceSet"]["shopMoney"]["amount"]), "refundedCents": cents(o["totalRefundedSet"]["shopMoney"]["amount"]),
                    "refundedAt": [r["createdAt"] for r in o["refunds"]]} for o in others["orders"]["nodes"]]
        policy = [{"productType": r["productType"], "windowDays": int(r["windowDays"]), "finalSale": str(r["finalSale"]).lower() == "yes"} for r in k.sheet_rows("Read policy", sheet(k), "Policy") if r.get("productType")]
    return {
        "now": now, "photos": sum(a["content_type"].startswith("image/") for c in comments if c["author_id"] == ticket["requester_id"] for a in c.get("attachments") or []), "orderName": order_name,
        "ticket": {"id": ticket["id"], "email": next((u["email"] or "" for u in answer["users"] if u["id"] == ticket["requester_id"]), ""), "reason": reason, "createdAt": ticket["created_at"],
                   "returned": k.setting("RETURNED_TAG", "item-returned") in ticket["tags"]},
        "previous": {"status": settled["status"], "loggedAt": settled["loggedAt"]} if settled else None, "problem": problem, "order": order, "items": items, "unknown": unknown, "quote": quote, "history": history, "policy": policy,
        "settings": {"agentLimitCents": k.setting("AGENT_LIMIT_CENTS", 5000), "keepItemCents": k.setting("KEEP_ITEM_CENTS", 1000), "claimDays": k.setting("CLAIM_DAYS", 30), "lostAfterDays": k.setting("LOST_AFTER_DAYS", 14),
                     "maxRefundsIn90Days": k.setting("MAX_REFUNDS_IN_90_DAYS", 3), "maxRefundSharePct": k.setting("MAX_REFUND_SHARE_PCT", 50)}}


# Decide

def days(start, end): return (datetime.fromisoformat(end.replace("Z", "+00:00")) - datetime.fromisoformat(start.replace("Z", "+00:00"))).days
def money(amount, currency): return f"{amount / 100:.2f} {currency}"


def check_item(item, data):
    """What the policy says about one item: (block, ask, wait, doubt or fact) with a sentence for the evidence list."""
    ticket, cfg, name = data["ticket"], data["settings"], f"{item['title']} x{item['quantity']}"
    reason, asked_at = ticket["reason"], ticket["createdAt"]
    if item["quantity"] > item["refundableQuantity"]: return "block", f"{name}: only {item['refundableQuantity']} can still be refunded"
    if reason == "not_received":
        if item["deliveredAt"]: return "doubt", f"{name}: the carrier reports delivery on {item['deliveredAt'][:10]}"
        if not item["shippedAt"]: return "doubt", f"{name}: not shipped yet, so stop the shipment first"
        waited = days(item["shippedAt"], asked_at)
        if waited < cfg["lostAfterDays"]: return "wait", f"{name}: shipped {waited} days before the request, counted as lost after {cfg['lostAfterDays']}"
        return "fact", f"{name}: shipped {waited} days before the request and never delivered"
    if not item["deliveredAt"]: return "doubt", f"{name}: no delivery date, so the time limit cannot be checked"
    since = days(item["deliveredAt"], asked_at)
    rule = next((p for p in data["policy"] if p["productType"].lower() == item["productType"].lower()), None) or next((p for p in data["policy"] if p["productType"] == "default"), {"windowDays": 0, "finalSale": False})
    limit = rule["windowDays"] if reason == "changed_mind" else cfg["claimDays"]
    if reason == "changed_mind" and rule["finalSale"]: return "block", f"{name}: {item['productType'] or 'this product'} is final sale"
    if since > limit: return "block", f"{name}: asked {since} days after delivery, the limit is {limit}"
    if reason != "changed_mind" and data["photos"] == 0: return "ask", "a photo that shows the problem"
    return "fact", f"{name}: asked {since} days after delivery, the limit is {limit}"


def habits(history, asked_at, cfg):
    """Patterns that need a second look. They are never a reason to refuse by themselves."""
    recent = sum(days(t, asked_at) < 90 for o in history for t in o["refundedAt"])
    spent, back = sum(o["totalCents"] for o in history), sum(o["refundedCents"] for o in history)
    share = rnd(back / spent * 100) if spent > 0 else 0
    return [*([f"{recent} refunds in the last 90 days"] if recent > cfg["maxRefundsIn90Days"] else []),
            *([f"{share}% of what this customer spent was refunded"] if len(history) >= 3 and share > cfg["maxRefundSharePct"] else [])]


def run(data):
    ticket, order, items, quote, cfg = data["ticket"], data["order"], data["items"], data["quote"], data["settings"]
    facts, doubts = [], []

    def finish(outcome, reply, why):
        amount = money(quote["amountCents"], order["currency"]) if quote and order else None
        payable = outcome in ("agent", "lead")
        heading = {"agent": f"Within policy: refund {amount}.", "lead": f"Needs a lead: refund {amount}."}.get(outcome) or HEADINGS[outcome]
        title = f"Refund request in ticket {ticket['id']}{f', order {order['name']}' if order else ''} ({REASONS.get(ticket['reason'], 'no reason given')}). {heading}"
        return {
            "route": {"agent": 0, "lead": 1, "done": 3}.get(outcome, 2), "outcome": outcome, "amountCents": quote["amountCents"] if payable else 0, "facts": facts, "doubts": doubts, "reply": reply,
            "summary": "\n".join([title, *([f"- {why}"] if why else []), *(f"- {f}" for f in facts), *(f"- Check: {d}" for d in doubts)]),
            "idempotencyKey": f"refund-{ticket['id']}-{order['id'].split('/')[-1]}-{order['refundedCents']}" if order else None}

    if data["previous"]: return finish("done", None, f"This ticket was already settled as {data['previous']['status']} on {data['previous']['loggedAt'][:10]}")
    if data["problem"]: return finish("manual", None, data["problem"])
    if ticket["reason"] not in REASONS: return finish("ask", "Could you tell us why you would like a refund?", "The form has no reason")
    if not data["orderName"]: return finish("ask", "Could you send us your order number? It is in your confirmation email.", "The form has no order number")
    # Nothing about the order may reach somebody who only knows its number.
    if not order or order["email"].lower() != ticket["email"].lower():
        return finish("ask", f"We could not match order {data['orderName']} to your email address. Could you check the number, or write to us from the address you ordered with?",
                      "The order belongs to a different email address" if order else f"Shopify has no order {data['orderName']}")
    dispute = next((d for d in order["disputes"] if d in BLOCKING), None)
    if dispute:
        return finish("dispute", "Your bank is already handling a claim for this payment, so we cannot refund it separately. We will reply to your bank with what we know.",
                      f"Dispute status is {dispute}. A refund now could pay the customer twice")
    if data["unknown"]:
        missing = ", ".join(data["unknown"])
        return finish("ask", f"Which items is this about? We could not find {missing} in order {order['name']}.", f"Not in the order: {missing}")
    if not items: return finish("decline", f"Everything in order {order['name']} has already been refunded.", "Nothing is left to refund")

    checks = [check_item(i, data) for i in items]
    pick = lambda *kinds: [text for kind, text in checks if kind in kinds]
    facts += pick("fact", "wait")
    blocks = pick("block")
    if len(blocks) == len(checks):
        facts += blocks
        listed = "\n".join(f"- {b}" for b in blocks)
        return finish("decline", f"We checked your request for order {order['name']}, and our refund policy does not cover it:\n{listed}\nIf something is wrong with the product itself, tell us and we will look again.", None)
    asks = " and ".join(dict.fromkeys(pick("ask")))
    if asks: return finish("ask", f"We are sorry about this. Could you send us {asks}?", f"Missing: {asks}")
    if pick("wait"): return finish("wait", f"Your parcel is still on its way. If it has not arrived {cfg['lostAfterDays']} days after it was shipped, write to us and we will refund you.", None)
    if not quote or quote["amountCents"] <= 0: return finish("manual", None, "Shopify suggests no refund for these items")

    # From here on the request is payable. Doubts decide who has to agree.
    doubts += [*(f"outside policy: {b}" for b in blocks), *pick("doubt"), *habits(data["history"], ticket["createdAt"], cfg)]
    if order["cancelledAt"]: doubts.append(f"the order was cancelled on {order['cancelledAt'][:10]}")
    if order["disputes"]: doubts.append(f"an earlier dispute ended as {order['disputes'][0]}")
    if quote["amountCents"] > cfg["agentLimitCents"]: doubts.append(f"the amount is above {money(cfg['agentLimitCents'], order['currency'])}")
    if ticket["reason"] == "changed_mind" and not ticket["returned"] and quote["amountCents"] > cfg["keepItemCents"]:
        return finish("return_first", "You can return this order. Please send the items back in their original condition. We refund you as soon as they reach us.", None)
    return finish("lead" if doubts else "agent", f"We have refunded {money(quote['amountCents'], order['currency'])} to your original payment method. Your bank may need a few days to show it.", None)


# Act

def pay(k, data, out):
    """Look at the order again, then refund. Returns (status, detail)."""
    order, ticket = data["order"], data["ticket"]
    current = (shopify(k.fetch, k, "Look at order again", AGAIN, {"id": order["id"]}).get("data") or {}).get("order")
    if not current or cents(current["totalRefundedSet"]["presentmentMoney"]["amount"]) != order["refundedCents"] or len(current["disputes"]) != len(order["disputes"]):
        return "changed", "The order changed while the request waited. Look at it again and resend."
    answer = shopify(k.send, k, "Create refund", REFUND, {"key": out["idempotencyKey"], "input": {
        "orderId": order["id"], "currency": order["currency"], "notify": False, "note": f"Ticket {ticket['id']}: {ticket['reason']}",
        "refundLineItems": [{"lineItemId": i["id"], "quantity": i["quantity"], "restockType": "NO_RESTOCK"} for i in data["items"]],
        "shipping": {"fullRefund": ticket["reason"] != "changed_mind"},
        "transactions": [{"orderId": order["id"], "kind": "REFUND", "gateway": t["gateway"], "amount": t["amount"], "parentId": t["parentId"]} for t in data["quote"]["transactions"]]}})
    created = (answer.get("data") or {}).get("refundCreate") or {"refund": None, "userErrors": answer.get("errors", [])}
    if created["refund"]: return "refunded", created["refund"]["id"]
    return "failed", "Shopify refused the refund: " + "; ".join(e["message"] for e in created["userErrors"])


def act(k, data, out):
    now, ticket_id = data["now"], data["ticket"]["id"]
    log = lambda step, row: k.sheet_append(step, sheet(k), "Decisions", LOG, [{"loggedAt": now, "ticketId": ticket_id, **row}])
    if out["outcome"] == "done": return log("Log repeat", {"status": "repeat", "detail": "Already settled"})
    status, detail, reply = out["outcome"], "", out["reply"]
    if out["route"] < 2:
        step, channel = ("Ask support agent", k.setting("AGENT_CHANNEL", "#refunds")) if out["route"] == 0 else ("Ask support lead", k.setting("LEAD_CHANNEL", "#refund-leads"))
        text = out["summary"].replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
        if k.approval(step, channel, f"{text}\n\nRefund it now?"): status, detail = pay(k, data, out)
        else: status, detail = "not_approved", "Nobody approved the refund. Decide by hand, then write the reply."
        if status != "refunded": reply = None
    log("Log decision", {"orderName": data["orderName"], "status": status, "amount": out["amountCents"] / 100 if status == "refunded" else None, "doubts": "; ".join(out["doubts"]), "detail": detail})
    note = "\n".join([out["summary"], *(["", detail] if detail else []), *(["", "Suggested reply:", reply] if reply else [])])
    k.send("Add private note", "PUT", ticket_url(k, ticket_id), {"ticket": {"comment": {"body": note, "public": False}}}, auth=ZENDESK_AUTH)
    k.send("Tag ticket", "PUT", ticket_url(k, ticket_id) + "/tags", {"tags": [f"refund-{status}"]}, auth=ZENDESK_AUTH)
    if status in ("dispute", "failed", "changed"):
        what = detail or "A payment dispute is open or lost. Answer it with the evidence in the ticket."
        k.slack("Tell payments team", k.setting("PAYMENTS_CHANNEL", "#payments"), f":warning: Refund for ticket {ticket_id} was not made ({status}). {what}")
    return None


if __name__ == "__main__":
    main(build_input, run, act)
