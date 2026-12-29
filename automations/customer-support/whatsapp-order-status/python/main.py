"""WhatsApp order status answers with handover. See ../README.md."""
import math
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

HOUR = 3600
HUMAN = ["agent", "human", "person", "refund", "cancel", "return", "change", "address", "wrong", "damaged", "broken", "missing", "complaint", "not received", "never arrived", "not arrived", "didn't arrive"]
STATUS = ["where", "track", "status", "deliver", "shipped", "order", "arrive", "parcel", "package"]
LOG = ["messageId", "from", "at", "outcome", "order", "reason"]
QUERY = ("query($byName: String!, $byPhone: String!) { byName: orders(first: 1, query: $byName) { nodes { ...O } } byPhone: customers(first: 2, query: $byPhone) "
         "{ nodes { orders(first: 5, sortKey: CREATED_AT, reverse: true) { nodes { ...O } } } } } fragment O on Order { name createdAt cancelledAt phone "
         "shippingAddress { phone } fulfillments(first: 5) { estimatedDeliveryAt inTransitAt deliveredAt trackingInfo { company number url } } }")


def setting(k, name, default): return k.setting(name, default)


def order_number(text): return next((n for n in re.findall(r"[0-9]+", text) if 4 <= len(n) <= 8), None)


def digits(s): return re.sub(r"[^0-9]", "", str(s or ""))


# Collect

def build_input(k):
    body = k.event("WhatsApp message")
    value = (((body.get("entry") or [{}])[0].get("changes") or [{}])[0]).get("value") or {}
    m = (value.get("messages") or [None])[0]
    channel = setting(k, "SUPPORT_CHANNEL", "#support")
    if not m or not m.get("from"):
        failed = next((s for s in value.get("statuses") or [] if s.get("status") == "failed"), None)
        if failed:
            why = (failed.get("errors") or [{}])[0].get("title") or "no reason given"
            k.slack("Warn failed delivery", channel, f":warning: WhatsApp did not deliver a message to the number ending {str(failed['recipient_id'])[-4:]}: {why}")
        k.stop("Not a customer message")
    message = {"id": m["id"], "from": m["from"], "type": m["type"], "text": str((m.get("text") or {}).get("body") or "")[:1000],
               "at": datetime.fromtimestamp(int(m["timestamp"]), timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")}
    rows = [r for r in k.sheet_rows("Read message log", setting(k, "SHEET_ID", "YOUR_SHEET_ID"), "Messages") if r.get("messageId")]
    if any(r["messageId"] == message["id"] for r in rows): k.stop("This message was already handled")
    history = [{"from": str(r["from"]), "at": r["at"], "outcome": r["outcome"]} for r in rows if str(r["from"]) == message["from"]]
    shop = setting(k, "SHOP_URL", "https://example.myshopify.com")
    data = k.fetch("Find orders", "POST", f"{shop}/admin/api/2026-10/graphql.json", auth="header:X-Shopify-Access-Token:SHOPIFY_TOKEN", body={
        "query": QUERY, "variables": {"byName": "name:" + (order_number(message["text"]) or "0"), "byPhone": "phone:+" + digits(message["from"])}})["data"]
    found = {}
    for o in [*data["byName"]["nodes"], *[o for c in data["byPhone"]["nodes"] for o in c["orders"]["nodes"]]]:
        shipments = []
        for f in o["fulfillments"]:
            t = (f["trackingInfo"] or [{}])[0]
            shipments.append({"company": t.get("company"), "number": t.get("number"), "url": t.get("url"), "estimatedDeliveryAt": f["estimatedDeliveryAt"],
                              "inTransitAt": f["inTransitAt"], "deliveredAt": f["deliveredAt"]})
        phones = [p for p in (o["phone"], (o.get("shippingAddress") or {}).get("phone")) if p]
        found[o["name"]] = {"name": o["name"], "createdAt": o["createdAt"], "cancelledAt": o["cancelledAt"], "phones": phones, "shipments": shipments}
    return {"now": k.now(), "message": message, "history": history, "orders": list(found.values()), "settings": {
        "maxRepliesPerHour": setting(k, "MAX_REPLIES_PER_HOUR", 5), "staleTransitDays": setting(k, "STALE_TRANSIT_DAYS", 4),
        "dispatchDays": setting(k, "DISPATCH_DAYS", 3), "windowHours": setting(k, "WINDOW_HOURS", 24)}}


# Decide

def ts(t): return datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp()


def same_phone(a, b): return len(digits(a)) >= 9 and len(digits(b)) >= 9 and digits(a)[-9:] == digits(b)[-9:]


def closed(o): return bool(o["cancelledAt"]) or (bool(o["shipments"]) and all(s["deliveredAt"] for s in o["shipments"]))


def run(data):
    now, message, cfg = ts(data["now"]), data["message"], data["settings"]

    def done(action, reply, reason, order=None, status=""):
        late = (now - ts(message["at"])) / HOUR >= cfg["windowHours"]
        channel = "none" if not reply else "text" if not late else "template" if status else "none"
        return {"action": action, "channel": channel, "reply": "" if channel == "none" else reply, "reason": reason,
                "escalate": action == "handoff" or (late and bool(reply) and channel == "none"), "order": order, "status": status}

    text = message["text"].lower().strip()
    words = re.split(r"[^a-z']+", text)
    has = lambda terms: next((w for w in terms if (w in text if " " in w else any(x.startswith(w) for x in words))), None)

    if text in ("stop", "unsubscribe"): return done("optout", "You will get no more messages from us unless you write first.", "asked to stop")
    sent = sum(1 for h in data["history"] if h["from"] == message["from"] and h["outcome"] != "quiet" and now - ts(h["at"]) < HOUR)
    if sent >= cfg["maxRepliesPerHour"]: return done("quiet", "", f"{sent} replies to this number in the last hour")
    if message["type"] != "text": return done("handoff", "Thanks. A colleague will look at what you sent.", f"sent {message['type']}, not text")
    if human := has(HUMAN): return done("handoff", "Thanks. A colleague will take this over and reply here.", f'mentions "{human}"')
    number = order_number(text)
    if not number and not has(STATUS): return done("handoff", "Thanks. A colleague will read your message and reply here.", "not an order status question")

    own = [o for o in data["orders"] if any(same_phone(p, message["from"]) for p in o["phones"])]
    if number:
        order = next((o for o in own if digits(o["name"]) == number), None)
        if not order: return done("ask", f"I could not match order {number} to this phone number. Please check the number, or reply AGENT for a person.", "order not matched to the sender")
    else:
        unfinished = [o for o in own if not closed(o)]
        if len(unfinished) > 1:
            return done("ask", f"You have {len(unfinished)} open orders: {', '.join(o['name'] for o in unfinished)}. Which one do you mean?", "more than one open order")
        order = unfinished[0] if unfinished else max(own, key=lambda o: o["createdAt"], default=None)
        if not order: return done("ask", "I found no order for this phone number. Please send the order number from your confirmation email.", "no order for this phone")

    say = lambda action, status, reason: done(action, f"Order {order['name']}: {status}", reason, order["name"], status)
    if order["cancelledAt"]: return say("reply", f"it was cancelled on {order['cancelledAt'][:10]}. Reply AGENT if that is not what you expected.", "cancelled")
    if not order["shipments"]:
        age = (now - ts(order["createdAt"])) / (24 * HOUR)
        if age > cfg["dispatchDays"]: return say("handoff", "it has not shipped yet and is later than usual. A colleague will check and reply here.", f"not shipped after {math.floor(age)} days")
        return say("reply", "we are preparing it. You will get the tracking link when it ships.", "not shipped yet")
    waiting = [s for s in order["shipments"] if not s["deliveredAt"]]
    if not waiting: return say("reply", f"it was delivered on {max(s['deliveredAt'] for s in order['shipments'])[:10]}. If you do not have it, reply MISSING.", "delivered")
    s, total = waiting[0], len(order["shipments"])
    company = "Carrier" if s["company"] is None else s["company"]
    link = f" {s['url']}" if s["url"] else ""
    track = f"{company} {s['number'] or ''}{link}".strip()
    parts = f" {total - len(waiting)} of {total} parcels have arrived." if total > 1 else ""
    eta = s["estimatedDeliveryAt"]
    overdue = bool(eta) and now - ts(eta) > 24 * HOUR
    silent = not eta and bool(s["inTransitAt"]) and now - ts(s["inTransitAt"]) > cfg["staleTransitDays"] * 24 * HOUR
    if overdue or silent:
        return say("handoff", f"the parcel looks delayed. Tracking: {track}. A colleague will chase the carrier and reply here.{parts}",
                   f"estimate {eta[:10]} has passed" if overdue else f"in transit since {s['inTransitAt'][:10]} with no estimate")
    expected = f", expected {eta[:10]}" if eta else ""
    return say("reply", f"it is on its way{expected}. Tracking: {track}.{parts}", "in transit")


# Act

def act(k, data, out):
    message, sheet = data["message"], setting(k, "SHEET_ID", "YOUR_SHEET_ID")
    url = f"https://graph.facebook.com/v27.0/{setting(k, 'PHONE_NUMBER_ID', '106540352242922')}/messages"
    head = {"messaging_product": "whatsapp", "recipient_type": "individual", "to": message["from"]}
    if out["channel"] == "text":
        k.send("Send WhatsApp reply", "POST", url, {**head, "type": "text", "text": {"preview_url": False, "body": out["reply"]}}, auth="bearer:WHATSAPP_TOKEN")
    elif out["channel"] == "template":
        params = [{"type": "text", "text": out["order"]}, {"type": "text", "text": out["status"]}]
        k.send("Send WhatsApp template", "POST", url, {**head, "type": "template", "template": {"name": setting(k, "TEMPLATE_NAME", "order_status_update"),
               "language": {"code": "en_US"}, "components": [{"type": "body", "parameters": params}]}}, auth="bearer:WHATSAPP_TOKEN")
    if out["escalate"]:
        zendesk = setting(k, "ZENDESK_URL", "https://example.zendesk.com")
        note = f"From +{message['from']}\nThey wrote: {message['text']}\nWe answered: {out['reply'] or 'nothing'}"
        ticket = k.send("Open handover ticket", "POST", f"{zendesk}/api/v2/tickets", {"ticket": {"subject": f"WhatsApp: {out['reason']}", "external_id": message["id"],
                        "tags": ["whatsapp-handover"], "comment": {"public": False, "body": note}}}, auth="basic:ZENDESK_USER:ZENDESK_API_TOKEN")
        k.slack("Alert support team", setting(k, "SUPPORT_CHANNEL", "#support"),
                f"WhatsApp handover, ticket {ticket['ticket']['id']}: {out['reason']}. Number ending {message['from'][-4:]}.")
    if out["action"] == "optout": k.sheet_append("Record opt-out", sheet, "OptOuts", ["from", "at"], [{"from": message["from"], "at": data["now"]}])
    k.sheet_append("Log message", sheet, "Messages", LOG, [{"messageId": message["id"], "from": message["from"], "at": data["now"], "outcome": out["action"],
                   "order": out["order"], "reason": out["reason"]}])


if __name__ == "__main__":
    main(build_input, run, act)
