"""Check the discount on a HubSpot quote and get the right people to approve it. See ../README.md."""
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

API, AUTH = "https://api.hubapi.com/crm/v3/objects", "bearer:HUBSPOT_TOKEN"
LEVELS = ["rep", "manager", "finance", "cfo"]
COLUMNS = ["loggedAt", "quoteId", "dealId", "title", "owner", "discount", "margin", "netBase", "level", "outcome", "approvedBy", "reason", "fingerprint"]
RULES = {"portalId": "123456", "limits": [10, 20, 30], "limitsLarge": [5, 15, 25], "largeDeal": 50000, "marginFinance": 40, "marginCfo": 20, "lineLimit": 40, "approvalDays": 30, "minReason": 15,
         "rates": {"USD": 1, "EUR": 1.1, "KES": 0.0077}}

text = lambda v: str(v if v is not None else "").strip()
number = lambda v: None if v in (None, "") else float(v)
slack_safe = lambda s: s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def ops(k): return k.setting("OPS_CHANNEL", "#deal-desk")


# Collect

def read_quote(k, step, quote_id):
    q = k.fetch(step, "GET", f"{API}/quotes/{quote_id}", query={"properties": "hs_title,hs_status,hs_expiration_date,hs_quote_amount,hs_currency,hubspot_owner_id", "associations": "line_items,deals"}, auth=AUTH)
    return q, [{"id": x["id"]} for x in (q.get("associations") or {}).get("line items", {}).get("results", [])]


def read_lines(k, step, inputs, soft=False):
    body = {"properties": ["name", "quantity", "price", "amount", "hs_product_id"], "inputs": inputs}
    found = k.fetch(step, "POST", f"{API}/line_items/batch/read", body=body, auth=AUTH, soft=soft).get("results", [])
    default = lambda v, other: other if number(v) is None else number(v)
    return [{"id": str(x["id"]), "name": text(p.get("name")), "productId": text(p.get("hs_product_id")), "quantity": default(p.get("quantity"), 1), "price": default(p.get("price"), 0), "amount": default(p.get("amount"), 0)}
            for x in found for p in [x["properties"]]]


def fingerprint(currency, total, lines):
    printed = sorted(f"{x['id']}:{num(x['quantity'])}:{num(x['amount'])}" for x in lines)
    return f"{currency} {'-' if total is None else num(total)} {'|'.join(printed)}"


def build_input(k):
    body = k.event("Quote submitted")
    quote_id = str(body.get("quoteId", ""))
    if not re.fullmatch(r"[0-9]+", quote_id):
        k.slack("Report a bad request", ops(k), "A quote was sent for approval without a quote number. Check the HubSpot workflow that sends it.")
        k.stop("No quote number")
    q, inputs = read_quote(k, "Get quote", quote_id)
    p, products = q["properties"], []
    lines = read_lines(k, "Get line items", inputs) if inputs else []
    ids = list(dict.fromkeys(x["productId"] for x in lines if x["productId"]))
    if ids: products = k.fetch("Get products", "POST", f"{API}/products/batch/read", body={"properties": ["price", "hs_cost_of_goods_sold"], "inputs": [{"id": i} for i in ids]}, auth=AUTH)["results"]
    people = [r for r in k.sheet_rows("Read people", sheet(k), "People") if r.get("ownerId")]
    decisions = [r for r in k.sheet_rows("Read decisions", sheet(k), "Decisions") if r.get("quoteId")]
    deals = (q.get("associations") or {}).get("deals", {}).get("results", [])
    return {
        "now": k.now(), "reason": text(body.get("reason")), "lines": lines, "settings": k.setting("RULES", RULES),
        "quote": {"id": str(q["id"]), "title": text(p.get("hs_title")), "status": text(p.get("hs_status")), "expires": text(p.get("hs_expiration_date"))[:10], "total": number(p.get("hs_quote_amount")),
                  "currency": p.get("hs_currency") or "USD", "ownerId": text(p.get("hubspot_owner_id")), "dealId": text(deals[0]["id"]) if deals else ""},
        "products": [{"id": str(x["id"]), "price": number(x["properties"].get("price")), "cost": number(x["properties"].get("hs_cost_of_goods_sold"))} for x in products],
        "people": [{**{f: r[f] for f in ("name", "slackId", "role")}, "ownerId": text(r["ownerId"]), "managerId": text(r.get("managerId")), "deputyId": text(r.get("deputyId")), "awayUntil": r.get("awayUntil") or None} for r in people],
        "decisions": [{"loggedAt": r["loggedAt"], "quoteId": text(r["quoteId"]), "dealId": text(r["dealId"]), "discount": float(r["discount"]), "netBase": float(r["netBase"]), "outcome": r["outcome"],
                       "approvedBy": text(r["approvedBy"]), "fingerprint": text(r["fingerprint"])} for r in decisions]}


# Decide

def add_up(quote, lines, products, rate):
    """List prices come from the product library. A price that the rep typed over would hide the discount."""
    library, total, net, cost, custom, off = {p["id"]: p for p in reversed(products)}, 0, 0, 0, 0, []
    for x in lines:
        p = library.get(x["productId"], {"price": None, "cost": None}) if rate else {"price": None, "cost": None}
        custom += p["price"] is None
        cost = None if cost is None or p["cost"] is None else cost + p["cost"] / rate * x["quantity"]
        full = max(x["price"] if p["price"] is None else p["price"] / rate, x["price"]) * x["quantity"]
        total, net = total + full, net + x["amount"]
        off.append((x["name"], rnd((1 - x["amount"] / full) * 100, 1) if full > 0 else 0))
    whole = quote["total"] is not None and quote["total"] < net - 0.01
    return total, quote["total"] if whole else net, cost, custom, off, whole


def approval_level(sums, large, s):
    """0 rep, 1 manager, 2 finance, 3 CFO. The strictest rule wins."""
    discount, margin, off = sums
    limits, why = s["limitsLarge"] if large else s["limits"], []
    level = sum(discount > x for x in limits)
    if level: why.append(f"The discount of {discount:.1f}% is above {limits[level - 1]}%{' for a large deal' if large else ''}")
    if margin is not None and margin < s["marginCfo"]: level = 3; why.append(f"The margin of {margin:.1f}% is below {s['marginCfo']}%")
    elif margin is not None and margin < s["marginFinance"]: level = max(level, 2); why.append(f"The margin of {margin:.1f}% is below {s['marginFinance']}%")
    deep = [f"{name} ({pct:.1f}%)" for name, pct in off if pct > s["lineLimit"]]
    if deep: level = max(level, 1); why.append(f"More than {s['lineLimit']}% off on {', '.join(deep)}")
    return level, why


def find_approvers(rep, level, people, today):
    away = lambda p: p["awayUntil"] is not None and p["awayUntil"] >= today
    person = lambda i: next((p for p in people if p["ownerId"] == i), None)
    found, missing = [], []
    for role in ["manager"] + ([LEVELS[level]] if level > 1 else []):
        p = person(rep["managerId"]) if role == "manager" else next((x for x in people if x["role"] == role), None)
        if p and away(p): p = person(p["deputyId"])
        if p and (p["ownerId"] == rep["ownerId"] or away(p)): p = None  # nobody approves their own quote
        if not p: missing.append(role)
        elif all(a["slackId"] != p["slackId"] for a in found): found.append({"name": p["name"], "slackId": p["slackId"]})
    return found, missing


def run(data):
    now, reason, quote, lines, decisions, s = (data[f] for f in ("now", "reason", "quote", "lines", "decisions", "settings"))
    today, rate, notes = now[:10], s["rates"].get(quote["currency"]), []
    full, net, cost, custom, off, whole = add_up(quote, lines, data["products"], rate)
    if whole: notes.append("The quote total is lower than its lines, so a discount on the whole quote is included")
    discount = rnd((1 - net / full) * 100, 1) if full > 0 else 0
    margin = rnd((1 - cost / net) * 100, 1) if cost is not None and net > 0 else None

    # Other quotes for the same deal count towards its size, so splitting a deal does not lower the approver.
    recent = lambda d: (datetime.fromisoformat(now) - datetime.fromisoformat(d["loggedAt"])).total_seconds() / 86400 <= s["approvalDays"]
    latest = {d["quoteId"]: d for d in decisions if quote["dealId"] and d["dealId"] == quote["dealId"] and d["quoteId"] != quote["id"] and recent(d)}
    others = [d["netBase"] for d in latest.values() if d["outcome"] != "refused"]
    if others: notes.append(f"{'Another quote' if len(others) == 1 else f'{len(others)} other quotes'} for the same deal from the last {s['approvalDays']} days counted towards its size")
    net_base = rnd(net * (rate or 1), 2)
    level, why = approval_level((discount, margin, off), net_base + sum(others) >= s["largeDeal"], s)
    if cost is None and discount > 0: level = max(level, 1); why.append("The margin is unknown, because a cost price is missing")
    if custom: notes.append(f"{custom} of {len(lines)} lines have no price in the product library, so the price on the quote was used" if rate else f"There is no exchange rate for {quote['currency']}, so the prices on the quote were used")

    out = {"action": "free", "level": LEVELS[level], "discount": discount, "margin": margin, "repSlackId": None, "approvers": [], "card": None, "repMessage": None, "opsMessage": None,
           "fingerprint": fingerprint(quote["currency"], quote["total"], lines), "row": None}
    name = f"<https://app.hubspot.com/contacts/{s['portalId']}/record/0-14/{quote['id']}|{slack_safe(quote['title'])}>"
    rep = next((p for p in data["people"] if p["ownerId"] == quote["ownerId"]), None)
    if not rep: return {**out, "action": "stuck", "opsMessage": f"Quote {name} cannot be checked. Its owner {quote['ownerId'] or '(empty)'} is not on the People tab."}
    out["repSlackId"] = rep["slackId"]
    row = lambda outcome, by: {"loggedAt": now, "quoteId": quote["id"], "dealId": quote["dealId"], "title": quote["title"], "owner": rep["name"], "discount": discount, "margin": "" if margin is None else margin,
                               "netBase": net_base, "level": LEVELS[level], "outcome": outcome, "approvedBy": by, "reason": reason, "fingerprint": out["fingerprint"]}
    mine = [d for d in decisions if d["quoteId"] == quote["id"]]
    same = next((d for d in reversed(mine) if d["fingerprint"] == out["fingerprint"]), {"outcome": None})
    fix = ("It is already published. Make a copy and change that." if quote["status"] in ("APPROVED", "APPROVAL_NOT_NEEDED")
           else "It is already waiting for an answer." if quote["status"] == "PENDING_APPROVAL"
           else "It has no line items." if not lines
           else "Its expiry date is missing or has passed." if not quote["expires"] or quote["expires"] < today
           else f"The same prices were refused on {same['loggedAt'][:10]}. Change the quote first." if same["outcome"] == "refused" else None)
    approved = same["outcome"] == "approved" and recent(same)
    if not fix and not approved and level and len(reason) < s["minReason"]:
        fix = f"It needs approval by {LEVELS[level]}. Please send it again with a reason, for example a competing offer or a longer contract."
    if fix: return {**out, "action": "return", "repMessage": f"Quote {name} was not sent for approval. {fix}"}
    if approved:
        return {**out, "row": row("approved before", same["approvedBy"]), "repMessage": f"Quote {name} was approved on {same['loggedAt'][:10]} by {slack_safe(same['approvedBy'])} and has not changed. You can publish it."}
    if not level: return {**out, "row": row("within limit", ""), "repMessage": f"Quote {name} needs no approval. The discount is {discount:.1f}%. You can publish it."}

    approvers, missing = find_approvers(rep, level, data["people"], today)
    if missing: return {**out, "action": "stuck", "opsMessage": f"Quote {name} needs approval, but nobody is available as {' and '.join(missing)}. Check managers and deputies on the People tab."}
    refused = next((d for d in reversed(mine) if d["outcome"] == "refused"), None)
    if refused: notes.append(f"An earlier version with {refused['discount']:.1f}% was refused on {refused['loggedAt'][:10]}")
    by, cur = " and ".join(a["name"] for a in approvers), quote["currency"]
    return {**out, "action": "ask", "approvers": approvers, "row": row("approved", by),
            "card": "\n".join([f"Approve this discount? {name} by {slack_safe(rep['name'])}", f"List {cur} {full:.2f}, offered {cur} {net:.2f}: {discount:.1f}% off. Margin {'unknown' if margin is None else f'{margin:.1f}%'}.",
                               *(f"- {slack_safe(x)}" for x in why), *(f"- {x}" for x in notes), f"Reason from the rep: {slack_safe(reason)}"]),
            "repMessage": f"Quote {name} was approved by {slack_safe(by)}. You can publish it. If you change a price, send it for approval again."}


# Act

def ask(k, out):
    card, approvers = out["card"], out["approvers"]
    if not k.approval("Ask first approver", approvers[0]["slackId"], card): return False
    return len(approvers) < 2 or k.approval("Ask second approver", approvers[1]["slackId"], f"{card}\nAlready approved by {approvers[0]['name']}.")


def act(k, _data, out):
    row, rep = out["row"], out["repSlackId"]
    log = lambda step, r: k.sheet_append(step, sheet(k), "Decisions", COLUMNS, [r])
    if out["action"] == "stuck": return k.slack("Tell the deal desk", ops(k), out["opsMessage"])
    if out["action"] == "return": return k.slack("Tell rep what to fix", rep, out["repMessage"])
    if out["action"] == "free":
        log("Log without approval", row)
        return k.slack("Tell rep to publish", rep, out["repMessage"])

    status = lambda step, value: k.send(step, "PATCH", f"{API}/quotes/{row['quoteId']}", {"properties": {"hs_status": value}}, auth=AUTH)
    status("Mark as waiting", "PENDING_APPROVAL")
    if not ask(k, out):
        status("Mark as rejected", "REJECTED")
        log("Log refusal", {**row, "outcome": "refused", "approvedBy": ""})
        names = " or ".join(a["name"] for a in out["approvers"])
        return k.slack("Tell rep it was refused", rep, f"The discount on quote {row['quoteId']} was refused, or nobody answered within 3 days. Talk to {names}, change the quote and send it again.")
    q, inputs = read_quote(k, "Read quote again", row["quoteId"])
    lines, p = read_lines(k, "Read lines again", inputs, soft=True), q["properties"]
    status("Back to draft", "DRAFT")  # the status APPROVED would publish it at once
    if fingerprint(p.get("hs_currency") or "USD", number(p.get("hs_quote_amount")), lines) != out["fingerprint"]:
        return k.slack("Tell rep it changed", rep, f"Quote {row['quoteId']} was changed while it waited, so the approval does not count. Please send it again.")
    log("Log approval", row)
    return k.slack("Tell rep it is approved", rep, out["repMessage"])


if __name__ == "__main__":
    main(build_input, run, act)
