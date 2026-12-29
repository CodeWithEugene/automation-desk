//! Recover a failed Stripe subscription payment, or bring it to a person. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::{thread::sleep, time::Duration};

const API: &str = "https://api.stripe.com/v1";
const AUTH: Option<&str> = Some("bearer:STRIPE_API_KEY");
const VERSION: (&str, &str) = ("stripe-version", "2026-12-16.endive");
const CLAIM_SQL: &str = "INSERT INTO payment_failures AS f (event_id, invoice_id, customer_id, status, received_at) VALUES ($1, $2, $3, 'received', now())
    ON CONFLICT (event_id) DO UPDATE SET received_at = now() WHERE f.status = 'received' AND f.received_at < now() - interval '1 hour'
    RETURNING event_id AS \"eventId\"";
const NOTICES_SQL: &str = "SELECT invoice_id AS \"invoiceId\", follow_up AS \"followUp\", to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS \"sentAt\" FROM payment_failures
    WHERE customer_id = $1 AND event_id <> $2 AND route IN ('owner', 'customer') AND received_at > now() - interval '30 days' ORDER BY received_at";
const DECIDE_SQL: &str = "UPDATE payment_failures SET status = $2, route = $3, cause = $4, follow_up = $5::boolean, note = $6 WHERE event_id = $1 RETURNING event_id";
const CLOSE_SQL: &str = "UPDATE payment_failures SET status = $2, closed_at = now() WHERE event_id = $1 RETURNING event_id";

/// After these, Stripe retries only when there is a new payment method.
const HARD: [&str; 9] = ["incorrect_number", "lost_card", "pickup_card", "stolen_card", "revocation_of_authorization", "revocation_of_all_authorizations", "authentication_required", "highest_risk_level", "transaction_not_allowed"];
const NO_CENTS: [&str; 15] = ["BIF", "CLP", "DJF", "GNF", "JPY", "KMF", "KRW", "MGA", "PYG", "RWF", "VND", "VUV", "XAF", "XOF", "XPF"];
const THOUSANDTHS: [&str; 5] = ["BHD", "JOD", "KWD", "OMR", "TND"];

#[derive(Deserialize)]
struct Input { now: String, invoice: Invoice, failure: Option<Failure>, subscription: Option<Subscription>, others: Vec<Other>, account: Option<Account>, notices: Vec<Notice>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invoice { id: String, number: String, customer_id: String, email: String, name: String, currency: String, amount: i64, attempt: i64, next_attempt_on: Option<String>, pay_url: String, reason: String }

#[derive(Deserialize)]
struct Failure { code: String, advice: String }

#[derive(Deserialize)]
struct Subscription { id: String, status: String, ending: bool }

#[derive(Deserialize)]
struct Other { number: String, amount: i64, currency: String }

#[derive(Deserialize)]
struct Account { owner: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notice { invoice_id: String, follow_up: bool, sent_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_days_between: i64, follow_up_days: i64, support_email: String }

// Collect

fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or("") }
/// The first value that is a text, like ?? in JavaScript.
fn first<'a>(options: &[&'a Value]) -> &'a str { options.iter().find_map(|v| v.as_str()).unwrap_or("") }
/// The same event again, now with a decision.
fn resumed(k: &Kit) -> bool { k.live && std::env::args().any(|a| a == "--approve" || a == "--reject") }

fn stripe(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)], soft: bool) -> Result<Value> {
    k.fetch(step, "GET", &format!("{API}/{path}"), Req { headers: &[VERSION], query, auth: AUTH, soft, ..Default::default() })
}

/// What the bank said about the payment that belongs to the invoice.
fn last_error(payments: &Value) -> Option<Value> {
    let mut found: Vec<&Value> = list(&payments["data"]).iter().filter(|p| p["payment"]["type"] == "payment_intent").collect();
    found.sort_by_key(|p| std::cmp::Reverse(p["created"].as_i64()));
    let chosen = found.iter().find(|p| p["is_default"] == true).or(found.first())?;
    let error = &chosen["payment"]["payment_intent"]["last_payment_error"];
    if error.is_null() { return None; }
    let code = first(&[&error["decline_code"], &error["code"]]);
    Some(json!({ "code": if code.is_empty() { "unknown" } else { code }, "advice": text(&error["advice_code"]) }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Stripe event")?;
    let event_id = text(&body["id"]);
    let shaped = event_id.strip_prefix("evt_").is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    if !shaped || body["type"] != "invoice.payment_failed" { k.stop("Not a payment failure"); }
    // A made-up event does not exist in Stripe. Nothing else in the webhook is used.
    let event = stripe(k, "Read event from Stripe", &format!("events/{event_id}"), &[], true)?;
    if event["type"] != "invoice.payment_failed" { k.stop("Stripe does not know this event"); }
    let about = &event["data"]["object"];
    if !resumed(k) && list(&k.sql_write("Claim event", CLAIM_SQL, &[event["id"].clone(), about["id"].clone(), about["customer"].clone()])?).is_empty() { k.stop("This event is already handled"); }
    let i = stripe(k, "Read invoice", &format!("invoices/{}", text(&about["id"])), &[], false)?;
    if i["status"] != "open" || i["amount_remaining"].as_i64() <= Some(0) || i["collection_method"] != "charge_automatically" { k.stop("Nothing to collect any more"); }

    let (id, customer) = (text(&i["id"]), text(&i["customer"]));
    let payments = stripe(k, "Read last payment", "invoice_payments", &[("invoice", id), ("limit", "100"), ("expand[]", "data.payment.payment_intent")], false)?;
    let subscriptions = stripe(k, "Read subscriptions", "subscriptions", &[("customer", customer), ("status", "all"), ("limit", "100")], false)?;
    let open = stripe(k, "Read open invoices", "invoices", &[("customer", customer), ("status", "open"), ("limit", "100")], false)?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let accounts = k.sheet_rows("Read managed accounts", &sheet, "Accounts")?;
    let notices = k.sql_rows("Read earlier notices", NOTICES_SQL, &[json!(customer), json!(event_id)])?;
    let wanted = &i["parent"]["subscription_details"]["subscription"];
    let sub = list(&subscriptions["data"]).iter().find(|s| s["id"] == *wanted)
        .map(|s| json!({ "id": s["id"], "status": s["status"], "ending": s["cancel_at_period_end"] == true || !s["cancel_at"].is_null() }));
    let others: Vec<Value> = list(&open["data"]).iter().filter(|o| o["id"] != id && o["amount_remaining"].as_i64() > Some(0))
        .map(|o| json!({ "number": first(&[&o["number"], &o["id"]]), "amount": o["amount_remaining"], "currency": text(&o["currency"]).to_uppercase() })).collect();
    let retry = i["next_payment_attempt"].as_i64().and_then(|t| DateTime::from_timestamp(t, 0)).map(|d| d.date_naive().to_string());
    Ok(json!({
        "now": k.now(), "eventId": event_id,
        "invoice": { "id": id, "number": first(&[&i["number"], &i["id"]]), "customerId": customer, "email": text(&i["customer_email"]), "name": text(&i["customer_name"]), "currency": text(&i["currency"]).to_uppercase(),
            "amount": i["amount_remaining"], "attempt": i["attempt_count"], "nextAttemptOn": retry, "payUrl": i["hosted_invoice_url"], "reason": i["billing_reason"] },
        "failure": last_error(&payments), "subscription": sub, "others": others,
        "account": list(&accounts).iter().find(|a| a["customerId"] == customer).map(|a| json!({ "owner": a["owner"] })), "notices": notices,
        "settings": { "minDaysBetween": k.setting_json("MIN_DAYS_BETWEEN", json!(3))?, "followUpDays": k.setting_json("FOLLOW_UP_DAYS", json!(4))?, "supportEmail": k.setting("SUPPORT_EMAIL", "billing@example.com") } }))
}

// Decide

fn money(minor: i64, currency: &str) -> String {
    let places = if NO_CENTS.contains(&currency) { 0 } else if THOUSANDTHS.contains(&currency) { 3 } else { 2 };
    format!("{currency} {:.places$}", minor as f64 / 10f64.powi(places as i32))
}

/// Groups the decline codes from the Stripe documentation by who can solve the problem.
fn cause_of(failure: Option<&Failure>) -> &'static str {
    let Some(f) = failure else { return "missing" };
    match f.code.as_str() {
        "fraudulent" | "merchant_blacklist" => "risk",
        "lost_card" | "stolen_card" | "pickup_card" | "restricted_card" | "lost_or_stolen_card" => "secret",
        "authentication_required" | "authentication_not_handled" => "confirm",
        "expired_card" | "incorrect_number" | "invalid_number" | "incorrect_cvc" | "invalid_cvc" | "invalid_expiry_month" | "invalid_expiry_year" | "incorrect_zip" | "incorrect_address" => "card",
        "processing_error" | "issuer_not_available" | "reenter_transaction" | "approve_with_id" | "try_again_later" => "technical",
        "insufficient_funds" | "card_velocity_exceeded" | "withdrawal_count_limit_exceeded" => "funds",
        _ if f.advice == "confirm_card_data" => "card",
        _ => "bank",
    }
}

fn reason_text(cause: &str) -> &'static str {
    match cause {
        "missing" => "There is no working payment method on file.",
        "confirm" => "Your bank asks you to confirm this payment.",
        "card" => "The card details on file need an update.",
        "technical" => "There was a technical problem between the banks.",
        "funds" => "Your bank did not approve the payment this time.",
        // The same words for a stolen card and for an unknown reason, so that nobody learns more than they should.
        _ => "Your bank did not accept the payment. Please use another payment method, or ask your bank.",
    }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, invoice: i, failure, subscription, others, account, notices, settings: s } = serde_json::from_value(data)?;
    let now = DateTime::parse_from_rfc3339(&now)?;
    let days = |iso: &str| DateTime::parse_from_rfc3339(iso).map_or(f64::MAX, |t| (now - t).num_milliseconds() as f64 / 86_400_000.0);
    let cause = cause_of(failure.as_ref());
    let hard = failure.as_ref().is_none_or(|f| HARD.contains(&f.code.as_str()) || f.advice == "do_not_try_again");
    let retry = i.next_attempt_on.as_deref().filter(|_| !hard);
    let amount = money(i.amount, &i.currency);
    let running = notices.iter().any(|n| n.invoice_id == i.id && n.follow_up && days(&n.sent_at) < 2.0 * s.follow_up_days as f64);
    let recent = notices.iter().any(|n| days(&n.sent_at) < s.min_days_between as f64);

    let (route, note) = match retry {
        _ if cause == "risk" => ("review", "possible fraud, so nobody writes to the customer before a person has looked".into()),
        _ if i.reason == "subscription_create" => ("quiet", "first payment of a new subscription, the checkout page shows the error".into()),
        _ if running => ("quiet", "a follow-up for this invoice is already running".into()),
        Some(day) if cause == "technical" => ("quiet", format!("technical problem, Stripe tries again on {day}")),
        Some(_) if recent => ("quiet", format!("the customer had a message less than {} days ago", s.min_days_between)),
        _ => (if account.is_some() || i.email.is_empty() { "owner" } else { "customer" }, String::new()),
    };

    let or = |options: &[&String]| options.iter().find(|o| !o.is_empty()).map_or(String::new(), |o| o.to_string());
    let others_text = others.iter().map(|o| format!("{} ({})", o.number, money(o.amount, &o.currency))).collect::<Vec<_>>().join(", ");
    let also_open = if others.is_empty() { String::new() } else { format!("\n\nAlso open: {others_text}.") };
    let hello = if i.name.is_empty() { "Hello,".into() } else { format!("Hello {},", i.name) };
    let bye = format!("If you have paid in the meantime, you can ignore this message. If you have a question, write to {}.", s.support_email);
    let next = retry.map_or("We will not try this payment method again. Please pay here:".into(), |d| format!("We will try again on {d}. You can also pay now or change the payment method here:"));
    let reason = failure.as_ref().map_or("no payment method".into(), |f| if f.advice.is_empty() { f.code.clone() } else { format!("{}, advice {}", f.code, f.advice) });
    let first_line = match (&account, route) {
        (_, "review") => "Please check this payment for fraud.".into(),
        (Some(a), _) => format!("{}, please contact your customer.", a.owner),
        _ => "There is no email address for this customer. Please find a contact.".into(),
    };
    let mut team = vec![first_line, format!("{}: {amount} for invoice {} failed (attempt {}).", or(&[&i.name, &i.email, &i.customer_id]), i.number, i.attempt),
        format!("Reason: {reason}. {}", retry.map_or("No automatic retry can solve this.".into(), |d| format!("Stripe tries again on {d}.")))];
    if !others.is_empty() { team.push(format!("Also open: {others_text}.")); }
    if cause == "secret" || cause == "risk" { team.push("Do not tell the customer the reason.".into()); }
    team.push(format!("Payment page: {}", i.pay_url));
    let follow_up = (route == "owner" || route == "customer") && retry.is_none();
    Ok(json!({
        "route": route, "cause": cause, "retryOn": retry, "followUp": follow_up, "note": note, "amountText": amount,
        "canEnd": follow_up && subscription.as_ref().is_some_and(|s| !s.ending && ["active", "past_due", "unpaid"].contains(&s.status.as_str())),
        "subject": format!("Your payment of {amount} did not go through"),
        "customerText": format!("{hello}\n\nwe could not collect {amount} for invoice {}. {}\n\n{next}\n{}{also_open}\n\n{bye}", i.number, reason_text(cause), i.pay_url),
        "reminderText": format!("{hello}\n\ninvoice {} for {amount} is still open. We cannot collect it with the payment method on file. Please pay here:\n{}\n\n{bye}", i.number, i.pay_url),
        "teamText": team.join("\n"),
        "askText": format!("{} has not paid {amount} for invoice {}. {} days and two messages have passed.\nEnd subscription {} when its current period ends?",
            or(&[&i.name, &i.customer_id]), i.number, 2 * s.follow_up_days, subscription.as_ref().map_or("", |s| &s.id)) }))
}

// Act

struct Case<'a> { data: &'a Value, out: &'a Value, team: String }

impl Case<'_> {
    fn close(&self, k: &mut Kit, step: &str, status: &str) -> Result<()> {
        k.sql_write(step, CLOSE_SQL, &[self.data["eventId"].clone(), json!(status)])?;
        Ok(())
    }

    /// Reads the invoice again. If it is no longer open, records the result.
    fn settled(&self, k: &mut Kit, step: &str) -> Result<bool> {
        let invoice = &self.data["invoice"];
        let now = stripe(k, step, &format!("invoices/{}", text(&invoice["id"])), &[], false)?;
        if now["status"] == "open" { return Ok(false); }
        let result = if now["status"] == "paid" { "recovered" } else { "closed without payment" }; // void and uncollectible are settled too
        self.close(k, "Save result", result)?;
        let who = if invoice["name"] == "" { &invoice["customerId"] } else { &invoice["name"] };
        k.slack("Report result", &self.team, &format!("Invoice {} of {} ({}): {result}.", text(&invoice["number"]), text(who), text(&self.out["amountText"])))?;
        Ok(true)
    }

    fn wait(&self, k: &Kit) {
        if k.live { sleep(Duration::from_secs(86400 * self.data["settings"]["followUpDays"].as_u64().unwrap_or(4))); }
    }

    /// Writes to whoever can solve it and gives them time, twice. True means that nothing is left to do.
    fn notify(&self, k: &mut Kit) -> Result<bool> {
        let (out, invoice) = (self.out, &self.data["invoice"]);
        let team_text = text(&out["teamText"]);
        k.sql_write("Save decision", DECIDE_SQL, &[self.data["eventId"].clone(), json!("decided"), out["route"].clone(), out["cause"].clone(), out["followUp"].clone(), out["note"].clone()])?;
        match text(&out["route"]) {
            "review" => {
                let risk = k.setting("RISK_CHANNEL", "#payment-risk");
                k.slack("Ask risk team", &risk, team_text)?;
            }
            "owner" => { k.slack("Tell account owner", &self.team, team_text)?; }
            "customer" => { k.gmail("Email customer", text(&invoice["email"]), text(&out["subject"]), text(&out["customerText"]))?; }
            _ => {}
        }
        if out["followUp"] != true { return Ok(true); }
        self.wait(k);
        if self.settled(k, "Read invoice after notice")? { return Ok(true); }
        if out["route"] == "owner" { k.slack("Remind owner", &self.team, &format!("Still open after {} days.\n{team_text}", self.data["settings"]["followUpDays"]))?; }
        else { k.gmail("Email reminder", text(&invoice["email"]), &format!("Reminder: invoice {} is still open", text(&invoice["number"])), text(&out["reminderText"]))?; }
        self.wait(k);
        self.settled(k, "Read invoice after reminder")
    }
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let case = Case { data, out, team: k.setting("TEAM_CHANNEL", "#billing") };
    if !resumed(k) && case.notify(k)? { return Ok(()); }
    if out["canEnd"] != true || !k.approval("Ask to end subscription", &case.team, text(&out["askText"]))? {
        k.slack("Hand over open debt", &case.team, &format!("The subscription was not changed and this invoice stays open. Somebody has to decide what happens next.\n{}", text(&out["teamText"])))?;
        return case.close(k, "Save as open debt", "open debt");
    }
    if case.settled(k, "Read invoice before ending")? { return Ok(()); }
    let id = text(&data["subscription"]["id"]);
    k.send("End subscription at period close", "POST", &format!("{API}/subscriptions/{id}"),
        Req { headers: &[VERSION, ("content-type", "application/x-www-form-urlencoded")], body: Some(json!({ "cancel_at_period_end": "true" })), auth: AUTH, ..Default::default() })?;
    k.slack("Report ending", &case.team, &format!("Subscription {id} ends with its current period. Please tell the customer. If the invoice is paid before, take the cancellation back in Stripe."))?;
    case.close(k, "Save as ending", "subscription ending")
}

adesk::automation!(build_input, run, act);
