"""Recover a failed Stripe subscription payment, or bring it to a person. See ../README.md."""
import re
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

API, AUTH = "https://api.stripe.com/v1", "bearer:STRIPE_API_KEY"
VERSION = {"stripe-version": "2026-12-16.endive"}
CLAIM_SQL = """INSERT INTO payment_failures AS f (event_id, invoice_id, customer_id, status, received_at) VALUES ($1, $2, $3, 'received', now())
    ON CONFLICT (event_id) DO UPDATE SET received_at = now() WHERE f.status = 'received' AND f.received_at < now() - interval '1 hour'
    RETURNING event_id AS "eventId" """
NOTICES_SQL = """SELECT invoice_id AS "invoiceId", follow_up AS "followUp", to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "sentAt" FROM payment_failures
    WHERE customer_id = $1 AND event_id <> $2 AND route IN ('owner', 'customer') AND received_at > now() - interval '30 days' ORDER BY received_at"""
DECIDE_SQL = "UPDATE payment_failures SET status = $2, route = $3, cause = $4, follow_up = $5::boolean, note = $6 WHERE event_id = $1 RETURNING event_id"
CLOSE_SQL = "UPDATE payment_failures SET status = $2, closed_at = now() WHERE event_id = $1 RETURNING event_id"

# Decline codes from the Stripe documentation, grouped by who can solve the problem.
GROUPS = {
    "risk": ["fraudulent", "merchant_blacklist"],
    "secret": ["lost_card", "stolen_card", "pickup_card", "restricted_card", "lost_or_stolen_card"],
    "confirm": ["authentication_required", "authentication_not_handled"],
    "card": ["expired_card", "incorrect_number", "invalid_number", "incorrect_cvc", "invalid_cvc", "invalid_expiry_month", "invalid_expiry_year", "incorrect_zip", "incorrect_address"],
    "technical": ["processing_error", "issuer_not_available", "reenter_transaction", "approve_with_id", "try_again_later"],
    "funds": ["insufficient_funds", "card_velocity_exceeded", "withdrawal_count_limit_exceeded"]}
# After these, Stripe retries only when there is a new payment method.
HARD = ["incorrect_number", "lost_card", "pickup_card", "stolen_card", "revocation_of_authorization", "revocation_of_all_authorizations", "authentication_required", "highest_risk_level", "transaction_not_allowed"]
NO_CENTS = ["BIF", "CLP", "DJF", "GNF", "JPY", "KMF", "KRW", "MGA", "PYG", "RWF", "VND", "VUV", "XAF", "XOF", "XPF"]
THOUSANDTHS = ["BHD", "JOD", "KWD", "OMR", "TND"]
# The same words for a stolen card and for an unknown reason, so that nobody learns more than they should.
NEUTRAL = "Your bank did not accept the payment. Please use another payment method, or ask your bank."
REASON = {"missing": "There is no working payment method on file.", "confirm": "Your bank asks you to confirm this payment.", "card": "The card details on file need an update.",
          "technical": "There was a technical problem between the banks.", "funds": "Your bank did not approve the payment this time.", "bank": NEUTRAL, "secret": NEUTRAL, "risk": NEUTRAL}


# Collect

def resumed(k): return k.live and bool({"--approve", "--reject"} & set(sys.argv))  # the same event again, now with a decision


def stripe(k, step, path, query=None, soft=False): return k.fetch(step, "GET", f"{API}/{path}", headers=VERSION, query=query, auth=AUTH, soft=soft)


def last_error(payments):
    """What the bank said about the payment that belongs to the invoice."""
    found = sorted((p for p in payments if p["payment"]["type"] == "payment_intent"), key=lambda p: -p["created"])
    chosen = next((p for p in found if p["is_default"]), found[0] if found else None)
    error = chosen and chosen["payment"]["payment_intent"]["last_payment_error"]
    return {"code": error.get("decline_code") or error.get("code") or "unknown", "advice": error.get("advice_code") or ""} if error else None


def build_input(k):
    body = k.event("Stripe event")
    event_id = str(body.get("id") or "")
    if not re.fullmatch(r"evt_[A-Za-z0-9_]+", event_id) or body.get("type") != "invoice.payment_failed": k.stop("Not a payment failure")
    # A made-up event does not exist in Stripe. Nothing else in the webhook is used.
    event = stripe(k, "Read event from Stripe", f"events/{event_id}", soft=True)
    if event.get("type") != "invoice.payment_failed": k.stop("Stripe does not know this event")
    about = event["data"]["object"]
    if not resumed(k) and not k.sql_write("Claim event", CLAIM_SQL, [event["id"], about["id"], about["customer"]]): k.stop("This event is already handled")
    i = stripe(k, "Read invoice", f"invoices/{about['id']}")
    if i["status"] != "open" or i["amount_remaining"] <= 0 or i["collection_method"] != "charge_automatically": k.stop("Nothing to collect any more")

    customer = i["customer"]
    payments = stripe(k, "Read last payment", "invoice_payments", {"invoice": i["id"], "limit": 100, "expand[]": "data.payment.payment_intent"})["data"]
    subscriptions = stripe(k, "Read subscriptions", "subscriptions", {"customer": customer, "status": "all", "limit": 100})["data"]
    open_invoices = stripe(k, "Read open invoices", "invoices", {"customer": customer, "status": "open", "limit": 100})["data"]
    account = next((a for a in k.sheet_rows("Read managed accounts", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Accounts") if a.get("customerId") == customer), None)
    notices = k.sql_rows("Read earlier notices", NOTICES_SQL, [customer, event_id])
    wanted = ((i.get("parent") or {}).get("subscription_details") or {}).get("subscription")
    sub = next((s for s in subscriptions if s["id"] == wanted), None)
    retry = i.get("next_payment_attempt")
    return {
        "now": k.now(), "eventId": event_id,
        "invoice": {"id": i["id"], "number": i.get("number") or i["id"], "customerId": customer, "email": i.get("customer_email") or "", "name": i.get("customer_name") or "", "currency": i["currency"].upper(),
                    "amount": i["amount_remaining"], "attempt": i["attempt_count"], "nextAttemptOn": datetime.fromtimestamp(retry, timezone.utc).date().isoformat() if retry else None,
                    "payUrl": i["hosted_invoice_url"], "reason": i["billing_reason"]},
        "failure": last_error(payments),
        "subscription": {"id": sub["id"], "status": sub["status"], "ending": sub["cancel_at_period_end"] or sub["cancel_at"] is not None} if sub else None,
        "others": [{"number": o.get("number") or o["id"], "amount": o["amount_remaining"], "currency": o["currency"].upper()} for o in open_invoices if o["id"] != i["id"] and o["amount_remaining"] > 0],
        "account": {"owner": account["owner"]} if account else None, "notices": notices,
        "settings": {"minDaysBetween": k.setting("MIN_DAYS_BETWEEN", 3), "followUpDays": k.setting("FOLLOW_UP_DAYS", 4), "supportEmail": k.setting("SUPPORT_EMAIL", "billing@example.com")}}


# Decide

def money(minor, currency):
    places = 0 if currency in NO_CENTS else 3 if currency in THOUSANDTHS else 2
    return f"{currency} {minor / 10 ** places:.{places}f}"


def cause_of(failure):
    if not failure: return "missing"
    cause = next((g for g, codes in GROUPS.items() if failure["code"] in codes), "bank")
    return "card" if cause == "bank" and failure["advice"] == "confirm_card_data" else cause


def run(data):
    invoice, failure, subscription, others, account, settings = (data[f] for f in ("invoice", "failure", "subscription", "others", "account", "settings"))
    instant = lambda iso: datetime.fromisoformat(iso.replace("Z", "+00:00"))
    days = lambda iso: (instant(data["now"]) - instant(iso)).total_seconds() / 86400
    cause, code = cause_of(failure), failure["code"] if failure else None
    hard = not failure or code in HARD or failure["advice"] == "do_not_try_again"
    retry_on = None if hard else invoice["nextAttemptOn"]
    amount = money(invoice["amount"], invoice["currency"])
    running = any(n["invoiceId"] == invoice["id"] and n["followUp"] and days(n["sentAt"]) < 2 * settings["followUpDays"] for n in data["notices"])
    recent = any(days(n["sentAt"]) < settings["minDaysBetween"] for n in data["notices"])

    route, note = "owner" if account or not invoice["email"] else "customer", ""
    if cause == "risk": route, note = "review", "possible fraud, so nobody writes to the customer before a person has looked"
    elif invoice["reason"] == "subscription_create": route, note = "quiet", "first payment of a new subscription, the checkout page shows the error"
    elif running: route, note = "quiet", "a follow-up for this invoice is already running"
    elif retry_on and cause == "technical": route, note = "quiet", f"technical problem, Stripe tries again on {retry_on}"
    elif retry_on and recent: route, note = "quiet", f"the customer had a message less than {settings['minDaysBetween']} days ago"

    others_text = ", ".join(f"{o['number']} ({money(o['amount'], o['currency'])})" for o in others)
    also_open = f"\n\nAlso open: {others_text}." if others else ""
    hello = f"Hello{' ' + invoice['name'] if invoice['name'] else ''},"
    bye = f"If you have paid in the meantime, you can ignore this message. If you have a question, write to {settings['supportEmail']}."
    after = f"We will try again on {retry_on}. You can also pay now or change the payment method here:" if retry_on else "We will not try this payment method again. Please pay here:"
    reason = (code + (f", advice {failure['advice']}" if failure["advice"] else "")) if failure else "no payment method"
    facts = [f"{invoice['name'] or invoice['email'] or invoice['customerId']}: {amount} for invoice {invoice['number']} failed (attempt {invoice['attempt']}).",
             f"Reason: {reason}. {f'Stripe tries again on {retry_on}.' if retry_on else 'No automatic retry can solve this.'}"]
    if others: facts.append(f"Also open: {others_text}.")
    if cause in ("secret", "risk"): facts.append("Do not tell the customer the reason.")
    facts.append(f"Payment page: {invoice['payUrl']}")
    to_owner = f"{account['owner']}, please contact your customer." if account else "There is no email address for this customer. Please find a contact."
    follow_up = route in ("owner", "customer") and retry_on is None
    return {
        "route": route, "cause": cause, "retryOn": retry_on, "followUp": follow_up, "note": note, "amountText": amount,
        "canEnd": follow_up and subscription is not None and not subscription["ending"] and subscription["status"] in ("active", "past_due", "unpaid"),
        "subject": f"Your payment of {amount} did not go through",
        "customerText": f"{hello}\n\nwe could not collect {amount} for invoice {invoice['number']}. {REASON[cause]}\n\n{after}\n{invoice['payUrl']}{also_open}\n\n{bye}",
        "reminderText": f"{hello}\n\ninvoice {invoice['number']} for {amount} is still open. We cannot collect it with the payment method on file. Please pay here:\n{invoice['payUrl']}\n\n{bye}",
        "teamText": "\n".join(["Please check this payment for fraud." if route == "review" else to_owner, *facts]),
        "askText": f"{invoice['name'] or invoice['customerId']} has not paid {amount} for invoice {invoice['number']}. {2 * settings['followUpDays']} days and two messages have passed.\n"
                   f"End subscription {subscription['id'] if subscription else ''} when its current period ends?"}


# Act

def act(k, data, out):
    event_id, invoice, sub = data["eventId"], data["invoice"], data["subscription"]
    team = k.setting("TEAM_CHANNEL", "#billing")
    close = lambda step, status: k.sql_write(step, CLOSE_SQL, [event_id, status])

    def settled(step):
        """Reads the invoice again. If it is no longer open, records the result."""
        status = stripe(k, step, f"invoices/{invoice['id']}")["status"]
        if status == "open": return False
        result = "recovered" if status == "paid" else "closed without payment"  # void and uncollectible are settled too
        close("Save result", result)
        k.slack("Report result", team, f"Invoice {invoice['number']} of {invoice['name'] or invoice['customerId']} ({out['amountText']}): {result}.")
        return True

    def wait():
        if k.live: time.sleep(data["settings"]["followUpDays"] * 86400)

    def notify():
        """Writes to whoever can solve it and gives them time, twice. True means that nothing is left to do."""
        k.sql_write("Save decision", DECIDE_SQL, [event_id, "decided", out["route"], out["cause"], out["followUp"], out["note"]])
        if out["route"] == "review": k.slack("Ask risk team", k.setting("RISK_CHANNEL", "#payment-risk"), out["teamText"])
        elif out["route"] == "owner": k.slack("Tell account owner", team, out["teamText"])
        elif out["route"] == "customer": k.gmail("Email customer", invoice["email"], out["subject"], out["customerText"])
        if not out["followUp"]: return True
        wait()
        if settled("Read invoice after notice"): return True
        if out["route"] == "owner": k.slack("Remind owner", team, f"Still open after {data['settings']['followUpDays']} days.\n{out['teamText']}")
        else: k.gmail("Email reminder", invoice["email"], f"Reminder: invoice {invoice['number']} is still open", out["reminderText"])
        wait()
        return settled("Read invoice after reminder")

    if not resumed(k) and notify(): return
    if not out["canEnd"] or not k.approval("Ask to end subscription", team, out["askText"]):
        k.slack("Hand over open debt", team, f"The subscription was not changed and this invoice stays open. Somebody has to decide what happens next.\n{out['teamText']}")
        close("Save as open debt", "open debt")
        return
    if settled("Read invoice before ending"): return
    k.send("End subscription at period close", "POST", f"{API}/subscriptions/{sub['id']}", {"cancel_at_period_end": "true"}, {**VERSION, "content-type": "application/x-www-form-urlencoded"}, AUTH)
    k.slack("Report ending", team, f"Subscription {sub['id']} ends with its current period. Please tell the customer. If the invoice is paid before, take the cancellation back in Stripe.")
    close("Save as ending", "subscription ending")


if __name__ == "__main__":
    main(build_input, run, act)
