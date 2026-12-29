//! Refund eligibility check with the evidence and the exact amount. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeMap;

const ZENDESK_AUTH: Option<&str> = Some("basic:ZENDESK_EMAIL_TOKEN:ZENDESK_API_TOKEN");
const SHOPIFY_AUTH: Option<&str> = Some("header:X-Shopify-Access-Token:SHOPIFY_ACCESS_TOKEN");
const LOG: [&str; 7] = ["loggedAt", "ticketId", "orderName", "status", "amount", "doubts", "detail"];
const BLOCKING: [&str; 4] = ["NEEDS_RESPONSE", "UNDER_REVIEW", "LOST", "ACCEPTED"];

const FIND: &str = "query($q: String!) { orders(first: 5, query: $q) { nodes { id name email cancelledAt presentmentCurrencyCode totalRefundedSet { presentmentMoney { amount } } disputes { status } \
fulfillments(first: 20) { createdAt deliveredAt fulfillmentLineItems(first: 50) { nodes { lineItem { id } } } } lineItems(first: 50) { nodes { id sku title refundableQuantity product { productType } } } } } }";
const QUOTE: &str = "query($id: ID!, $lines: [RefundLineItemInput!], $shipping: Boolean) { order(id: $id) { suggestedRefund(refundLineItems: $lines, refundShipping: $shipping) { amountSet { presentmentMoney { amount } } \
suggestedTransactions { gateway amountSet { presentmentMoney { amount } } parentTransaction { id } } } } }";
const OTHERS: &str = "query($q: String!) { orders(first: 50, reverse: true, query: $q) { nodes { name totalPriceSet { shopMoney { amount } } totalRefundedSet { shopMoney { amount } } refunds(first: 10) { createdAt } } } }";
const AGAIN: &str = "query($id: ID!) { order(id: $id) { totalRefundedSet { presentmentMoney { amount } } disputes { status } } }";
const REFUND: &str = "mutation($input: RefundInput!, $key: String!) { refundCreate(input: $input) @idempotent(key: $key) { refund { id totalRefundedSet { presentmentMoney { amount } } } userErrors { field message } } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { ticket: Ticket, photos: u64, order_name: Option<String>, previous: Option<Previous>, problem: Option<String>, order: Option<Order>, items: Vec<Item>, unknown: Vec<String>,
    quote: Option<Quote>, history: Vec<Earlier>, policy: Vec<Rule>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket { id: i64, email: String, reason: String, created_at: String, returned: bool }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Previous { status: String, logged_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Order { id: String, name: String, email: String, currency: String, cancelled_at: Option<String>, refunded_cents: i64, disputes: Vec<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item { title: String, product_type: String, quantity: i64, refundable_quantity: i64, shipped_at: Option<String>, delivered_at: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Quote { amount_cents: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Earlier { total_cents: i64, refunded_cents: i64, refunded_at: Vec<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule { product_type: String, window_days: i64, final_sale: bool }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { agent_limit_cents: i64, keep_item_cents: i64, claim_days: i64, lost_after_days: i64, #[serde(rename = "maxRefundsIn90Days")] max_refunds: usize, max_refund_share_pct: i64 }

enum Check { Block(String), Ask(&'static str), Wait(String), Doubt(String), Fact(String) }

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn cents(amount: &Value) -> Result<i64> { Ok(round(amount.as_str().ok_or("no amount")?.parse::<f64>()? * 100.0, 0) as i64) }
fn number(k: &Kit, name: &str, default: i64) -> Result<i64> { k.setting_json(name, json!(default))?.as_i64().ok_or_else(|| format!("{name} is not a whole number").into()) }
fn ticket_url(k: &Kit, id: &Value) -> String { format!("{}/api/v2/tickets/{id}", k.setting("ZENDESK_URL", "https://example.zendesk.com")) }
fn ask_shopify(k: &mut Kit, step: &str, query: &str, variables: Value) -> Result<Value> {
    let url = k.setting("SHOPIFY_URL", "https://example.myshopify.com/admin/api/2026-10/graphql.json");
    k.fetch(step, "POST", &url, Req { body: Some(json!({ "query": query, "variables": variables })), auth: SHOPIFY_AUTH, ..Default::default() })
}

// Collect

/// "MUG-02 x2, TEA-01" becomes two items. An empty field means the whole order.
fn read_items(form: &str) -> Result<BTreeMap<String, i64>> {
    let mut asked = BTreeMap::new();
    for part in form.to_uppercase().split([',', ';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let counted = part.rsplit_once(" X").map(|(sku, tail)| (sku, tail.trim())).filter(|(sku, tail)| !sku.is_empty() && (1..=4).contains(&tail.len()) && tail.bytes().all(|b| b.is_ascii_digit()) && tail.parse() != Ok(0));
        let (sku, count) = match counted { Some((sku, tail)) => (sku.trim(), tail.parse()?), None => (part, 1) };
        *asked.entry(sku.to_string()).or_insert(0) += count;
    }
    Ok(asked)
}

/// The items the customer means, with their delivery dates. None for the order when Shopify does not have it.
struct Match { problem: Option<String>, order: Option<Value>, items: Vec<Value>, unknown: Vec<String>, priced: bool }

fn match_items(answer: &Value, order_name: &str, asked: &BTreeMap<String, i64>) -> Result<Match> {
    let orders = &answer["data"]["orders"];
    let problem = orders.is_null().then(|| format!("Shopify did not answer: {}", answer["errors"][0]["message"].as_str().unwrap_or("unknown error")));
    let Some(found) = list(&orders["nodes"]).iter().find(|o| text(o, "name").eq_ignore_ascii_case(order_name)) else { return Ok(Match { problem, order: None, items: vec![], unknown: vec![], priced: false }) };
    let mut lines = vec![];
    for l in list(&found["lineItems"]["nodes"]) {
        let parcels: Vec<&Value> = list(&found["fulfillments"]).iter().filter(|f| list(&f["fulfillmentLineItems"]["nodes"]).iter().any(|n| n["lineItem"]["id"] == l["id"])).collect();
        let arrived = parcels.iter().all(|f| f["deliveredAt"].is_string());
        lines.push(json!({ "id": l["id"], "sku": text(l, "sku").to_uppercase(), "title": l["title"], "productType": text(&l["product"], "productType"), "refundableQuantity": l["refundableQuantity"],
            "shippedAt": parcels.iter().filter_map(|f| f["createdAt"].as_str()).max(), "deliveredAt": parcels.iter().filter_map(|f| f["deliveredAt"].as_str()).max().filter(|_| arrived) }));
    }
    let with = |line: &Value, quantity: Value| { let mut line = line.clone(); line["quantity"] = quantity; line };
    let find = |sku: &str| lines.iter().find(|l| text(l, "sku") == sku);
    let items: Vec<Value> = if asked.is_empty() { lines.iter().filter(|l| l["refundableQuantity"].as_i64() > Some(0)).map(|l| with(l, l["refundableQuantity"].clone())).collect() }
        else { asked.iter().filter_map(|(sku, n)| Some(with(find(sku)?, json!(n)))).collect() };
    let priced = !items.is_empty() && items.iter().all(|i| i["quantity"].as_i64() <= i["refundableQuantity"].as_i64());
    let order = json!({ "id": found["id"], "name": found["name"], "email": text(found, "email"), "currency": found["presentmentCurrencyCode"], "cancelledAt": found["cancelledAt"],
        "refundedCents": cents(&found["totalRefundedSet"]["presentmentMoney"]["amount"])?, "disputes": list(&found["disputes"]).iter().map(|d| d["status"].clone()).collect::<Vec<_>>() });
    Ok(Match { problem, order: Some(order), items, unknown: asked.keys().filter(|s| find(s).is_none()).cloned().collect(), priced })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let id = k.event("Refund requested")?["ticket_id"].clone();
    let id: i64 = id.as_i64().or(id.as_str().and_then(|s| s.parse().ok())).ok_or("ticket_id is not a number")?;
    let (url, now, tab) = (ticket_url(k, &json!(id)), k.now(), sheet(k));
    let answer = k.fetch("Fetch ticket", "GET", &url, Req { query: &[("include", "users")], auth: ZENDESK_AUTH, ..Default::default() })?;
    let ticket = &answer["ticket"];
    let comments = k.fetch("Fetch comments", "GET", &format!("{url}/comments"), Req { query: &[("sort_order", "desc")], auth: ZENDESK_AUTH, ..Default::default() })?;
    let field = |id: i64| list(&ticket["custom_fields"]).iter().find(|f| f["id"] == id).map(|f| f["value"].as_str().map(String::from).unwrap_or_else(|| if f["value"].is_null() { String::new() } else { f["value"].to_string() })).unwrap_or_default().trim().to_string();
    let digits: String = field(number(k, "ORDER_FIELD", 3601)?).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let order_name = (!digits.is_empty()).then(|| format!("#{digits}"));
    let (reason, asked) = (field(number(k, "REASON_FIELD", 3602)?), read_items(&field(number(k, "ITEMS_FIELD", 3603)?))?);
    let photos = list(&comments["comments"]).iter().filter(|c| c["author_id"] == ticket["requester_id"]).flat_map(|c| list(&c["attachments"])).filter(|a| text(a, "content_type").starts_with("image/")).count();
    let log = k.sheet_rows("Read refund log", &tab, "Decisions")?;
    let settled = list(&log).iter().find(|r| (r["ticketId"] == id || r["ticketId"] == *id.to_string()) && r["status"] == "refunded");

    let mut m = Match { problem: None, order: None, items: vec![], unknown: vec![], priced: false };
    if let (Some(name), None) = (&order_name, settled) { m = match_items(&ask_shopify(k, "Find order", FIND, json!({ "q": format!("name:{name}") }))?, name, &asked)?; }
    let (mut quote, mut history, mut policy) = (None, vec![], vec![]);
    if let (Some(order), true) = (&m.order, m.priced) {
        let lines: Vec<Value> = m.items.iter().map(|i| json!({ "lineItemId": i["id"], "quantity": i["quantity"], "restockType": "NO_RESTOCK" })).collect();
        let answer = ask_shopify(k, "Ask Shopify for the amount", QUOTE, json!({ "id": order["id"], "lines": lines, "shipping": reason != "changed_mind" }))?;
        let s = &answer["data"]["order"]["suggestedRefund"];
        if !s.is_null() {
            let parts: Vec<Value> = list(&s["suggestedTransactions"]).iter().map(|t| json!({ "gateway": t["gateway"], "amount": t["amountSet"]["presentmentMoney"]["amount"], "parentId": t["parentTransaction"]["id"] })).collect();
            quote = Some(json!({ "amountCents": cents(&s["amountSet"]["presentmentMoney"]["amount"])?, "transactions": parts }));
        }
        for o in list(&ask_shopify(k, "Find other orders", OTHERS, json!({ "q": format!("email:{}", order["email"]) }))?["data"]["orders"]["nodes"]) {
            history.push(json!({ "name": o["name"], "totalCents": cents(&o["totalPriceSet"]["shopMoney"]["amount"])?, "refundedCents": cents(&o["totalRefundedSet"]["shopMoney"]["amount"])?,
                "refundedAt": list(&o["refunds"]).iter().map(|r| r["createdAt"].clone()).collect::<Vec<_>>() }));
        }
        for r in list(&k.sheet_rows("Read policy", &tab, "Policy")?).iter().filter(|r| !text(r, "productType").is_empty()) {
            let window = r["windowDays"].as_i64().or(text(r, "windowDays").parse().ok()).ok_or("windowDays is not a number")?;
            policy.push(json!({ "productType": r["productType"], "windowDays": window, "finalSale": text(r, "finalSale").eq_ignore_ascii_case("yes") }));
        }
    }
    let email = list(&answer["users"]).iter().find(|u| u["id"] == ticket["requester_id"]).map(|u| text(u, "email")).unwrap_or_default();
    let returned = k.setting("RETURNED_TAG", "item-returned");
    Ok(json!({ "now": now, "photos": photos, "orderName": order_name,
        "ticket": { "id": ticket["id"], "email": email, "reason": reason, "createdAt": ticket["created_at"], "returned": list(&ticket["tags"]).iter().any(|t| *t == *returned) },
        "previous": settled.map(|r| json!({ "status": r["status"], "loggedAt": r["loggedAt"] })), "problem": m.problem, "order": m.order, "items": m.items, "unknown": m.unknown, "quote": quote, "history": history, "policy": policy,
        "settings": { "agentLimitCents": number(k, "AGENT_LIMIT_CENTS", 5000)?, "keepItemCents": number(k, "KEEP_ITEM_CENTS", 1000)?, "claimDays": number(k, "CLAIM_DAYS", 30)?, "lostAfterDays": number(k, "LOST_AFTER_DAYS", 14)?,
            "maxRefundsIn90Days": number(k, "MAX_REFUNDS_IN_90_DAYS", 3)?, "maxRefundSharePct": number(k, "MAX_REFUND_SHARE_PCT", 50)? } }))
}

// Decide

fn days(from: &str, to: &str) -> Result<i64> { Ok((DateTime::parse_from_rfc3339(to)? - DateTime::parse_from_rfc3339(from)?).num_seconds().div_euclid(86400)) }
fn money(cents: i64, currency: &str) -> String { format!("{:.2} {currency}", cents as f64 / 100.0) }
fn date(iso: &str) -> &str { iso.get(..10).unwrap_or(iso) }
fn bullets(lines: &[String], prefix: &str) -> Vec<String> { lines.iter().map(|l| format!("- {prefix}{l}")).collect() }

/// What the policy says about one item, with a sentence for the evidence list.
fn check_item(item: &Item, d: &Input) -> Result<Check> {
    let (name, asked_at, s) = (format!("{} x{}", item.title, item.quantity), &d.ticket.created_at, &d.settings);
    if item.quantity > item.refundable_quantity { return Ok(Check::Block(format!("{name}: only {} can still be refunded", item.refundable_quantity))); }
    if d.ticket.reason == "not_received" {
        if let Some(at) = &item.delivered_at { return Ok(Check::Doubt(format!("{name}: the carrier reports delivery on {}", date(at)))); }
        let Some(shipped) = &item.shipped_at else { return Ok(Check::Doubt(format!("{name}: not shipped yet, so stop the shipment first"))) };
        let waited = days(shipped, asked_at)?;
        return Ok(if waited < s.lost_after_days { Check::Wait(format!("{name}: shipped {waited} days before the request, counted as lost after {}", s.lost_after_days)) }
            else { Check::Fact(format!("{name}: shipped {waited} days before the request and never delivered")) });
    }
    let Some(delivered) = &item.delivered_at else { return Ok(Check::Doubt(format!("{name}: no delivery date, so the time limit cannot be checked"))) };
    let (since, changed_mind) = (days(delivered, asked_at)?, d.ticket.reason == "changed_mind");
    let rule = d.policy.iter().find(|p| p.product_type.to_lowercase() == item.product_type.to_lowercase()).or(d.policy.iter().find(|p| p.product_type == "default"));
    let limit = if changed_mind { rule.map_or(0, |r| r.window_days) } else { s.claim_days };
    if changed_mind && rule.is_some_and(|r| r.final_sale) {
        return Ok(Check::Block(format!("{name}: {} is final sale", if item.product_type.is_empty() { "this product" } else { &item.product_type })));
    }
    if since > limit { return Ok(Check::Block(format!("{name}: asked {since} days after delivery, the limit is {limit}"))); }
    if !changed_mind && d.photos == 0 { return Ok(Check::Ask("a photo that shows the problem")); }
    Ok(Check::Fact(format!("{name}: asked {since} days after delivery, the limit is {limit}")))
}

/// Patterns that need a second look. They are never a reason to refuse by themselves.
fn habits(history: &[Earlier], asked_at: &str, s: &Settings) -> Result<Vec<String>> {
    let (mut recent, mut out) = (0, vec![]);
    for at in history.iter().flat_map(|o| &o.refunded_at) { if days(at, asked_at)? < 90 { recent += 1; } }
    let (spent, back) = (history.iter().map(|o| o.total_cents).sum::<i64>(), history.iter().map(|o| o.refunded_cents).sum::<i64>());
    let share = if spent > 0 { round(back as f64 / spent as f64 * 100.0, 0) as i64 } else { 0 };
    if recent > s.max_refunds { out.push(format!("{recent} refunds in the last 90 days")); }
    if history.len() >= 3 && share > s.max_refund_share_pct { out.push(format!("{share}% of what this customer spent was refunded")); }
    Ok(out)
}

fn reason_text(reason: &str) -> Option<&'static str> {
    Some(match reason { "changed_mind" => "changed their mind", "damaged" => "arrived damaged", "wrong_item" => "wrong item", "not_received" => "did not arrive", _ => return None })
}

fn finish(d: &Input, outcome: &str, reply: Option<String>, why: Option<String>, facts: Vec<String>, doubts: Vec<String>) -> Value {
    let (amount, payable) = (d.quote.as_ref().map_or(0, |q| q.amount_cents), ["agent", "lead"].contains(&outcome));
    let price = d.order.as_ref().map(|o| money(amount, &o.currency)).unwrap_or_default();
    let heading = match outcome {
        "agent" => format!("Within policy: refund {price}."), "lead" => format!("Needs a lead: refund {price}."), "return_first" => "Within policy, after the item is back.".into(), "ask" => "Something is missing.".into(),
        "wait" => "Too early to refund.".into(), "decline" => "Outside the policy.".into(), "dispute" => "Do not refund. A payment dispute is open or lost.".into(), "manual" => "Check this one by hand.".into(), _ => "Already handled.".to_string(),
    };
    let order = d.order.as_ref().map(|o| format!(", order {}", o.name)).unwrap_or_default();
    let mut lines = vec![format!("Refund request in ticket {}{order} ({}). {heading}", d.ticket.id, reason_text(&d.ticket.reason).unwrap_or("no reason given"))];
    lines.extend(why.map(|w| format!("- {w}")));
    lines.extend(bullets(&facts, ""));
    lines.extend(bullets(&doubts, "Check: "));
    json!({ "route": match outcome { "agent" => 0, "lead" => 1, "done" => 3, _ => 2 }, "outcome": outcome, "amountCents": if payable { amount } else { 0 }, "facts": facts, "doubts": doubts, "reply": reply, "summary": lines.join("\n"),
        "idempotencyKey": d.order.as_ref().map(|o| format!("refund-{}-{}-{}", d.ticket.id, o.id.rsplit('/').next().unwrap_or_default(), o.refunded_cents)) })
}

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let early = |outcome: &str, reply: &str, why: String| Ok(finish(&d, outcome, (!reply.is_empty()).then(|| reply.to_string()), Some(why), vec![], vec![]));
    if let Some(p) = &d.previous { return early("done", "", format!("This ticket was already settled as {} on {}", p.status, date(&p.logged_at))); }
    if let Some(p) = &d.problem { return early("manual", "", p.clone()); }
    if reason_text(&d.ticket.reason).is_none() { return early("ask", "Could you tell us why you would like a refund?", "The form has no reason".into()); }
    let Some(order_name) = &d.order_name else { return early("ask", "Could you send us your order number? It is in your confirmation email.", "The form has no order number".into()) };
    // Nothing about the order may reach somebody who only knows its number.
    let Some(order) = d.order.as_ref().filter(|o| o.email.to_lowercase() == d.ticket.email.to_lowercase()) else {
        let why = if d.order.is_some() { "The order belongs to a different email address".into() } else { format!("Shopify has no order {order_name}") };
        return early("ask", &format!("We could not match order {order_name} to your email address. Could you check the number, or write to us from the address you ordered with?"), why);
    };
    if let Some(status) = order.disputes.iter().find(|s| BLOCKING.contains(&s.as_str())) {
        return early("dispute", "Your bank is already handling a claim for this payment, so we cannot refund it separately. We will reply to your bank with what we know.",
            format!("Dispute status is {status}. A refund now could pay the customer twice"));
    }
    if !d.unknown.is_empty() {
        let missing = d.unknown.join(", ");
        return early("ask", &format!("Which items is this about? We could not find {missing} in order {}.", order.name), format!("Not in the order: {missing}"));
    }
    if d.items.is_empty() { return early("decline", &format!("Everything in order {} has already been refunded.", order.name), "Nothing is left to refund".into()); }

    let (mut facts, mut blocks, mut asks, mut unsure, mut waits) = (vec![], vec![], vec![], vec![], false);
    for item in &d.items {
        match check_item(item, &d)? {
            Check::Block(t) => blocks.push(t),
            Check::Ask(t) => if !asks.contains(&t) { asks.push(t) },
            Check::Wait(t) => { facts.push(t); waits = true; }
            Check::Doubt(t) => unsure.push(t),
            Check::Fact(t) => facts.push(t),
        }
    }
    if blocks.len() == d.items.len() {
        let reply = format!("We checked your request for order {}, and our refund policy does not cover it:\n{}\nIf something is wrong with the product itself, tell us and we will look again.", order.name, bullets(&blocks, "").join("\n"));
        facts.extend(blocks);
        return Ok(finish(&d, "decline", Some(reply), None, facts, vec![]));
    }
    if !asks.is_empty() {
        let asks = asks.join(" and ");
        return Ok(finish(&d, "ask", Some(format!("We are sorry about this. Could you send us {asks}?")), Some(format!("Missing: {asks}")), facts, vec![]));
    }
    if waits {
        let reply = format!("Your parcel is still on its way. If it has not arrived {} days after it was shipped, write to us and we will refund you.", d.settings.lost_after_days);
        return Ok(finish(&d, "wait", Some(reply), None, facts, vec![]));
    }
    let Some(quote) = d.quote.as_ref().filter(|q| q.amount_cents > 0) else { return Ok(finish(&d, "manual", None, Some("Shopify suggests no refund for these items".into()), facts, vec![])) };

    // From here on the request is payable. Doubts decide who has to agree.
    let mut doubts: Vec<String> = blocks.iter().map(|b| format!("outside policy: {b}")).collect();
    doubts.extend(unsure);
    doubts.extend(habits(&d.history, &d.ticket.created_at, &d.settings)?);
    if let Some(at) = &order.cancelled_at { doubts.push(format!("the order was cancelled on {}", date(at))); }
    if let Some(status) = order.disputes.first() { doubts.push(format!("an earlier dispute ended as {status}")); }
    if quote.amount_cents > d.settings.agent_limit_cents { doubts.push(format!("the amount is above {}", money(d.settings.agent_limit_cents, &order.currency))); }
    if d.ticket.reason == "changed_mind" && !d.ticket.returned && quote.amount_cents > d.settings.keep_item_cents {
        return Ok(finish(&d, "return_first", Some("You can return this order. Please send the items back in their original condition. We refund you as soon as they reach us.".into()), None, facts, doubts));
    }
    let reply = format!("We have refunded {} to your original payment method. Your bank may need a few days to show it.", money(quote.amount_cents, &order.currency));
    Ok(finish(&d, if doubts.is_empty() { "agent" } else { "lead" }, Some(reply), None, facts, doubts))
}

// Act

/// Look at the order again, then refund. Returns the status and a detail for the log.
fn pay(k: &mut Kit, input: &Value, out: &Value) -> Result<(&'static str, String)> {
    let (order, ticket) = (&input["order"], &input["ticket"]);
    let answer = ask_shopify(k, "Look at order again", AGAIN, json!({ "id": order["id"] }))?;
    let current = &answer["data"]["order"];
    if current.is_null() || cents(&current["totalRefundedSet"]["presentmentMoney"]["amount"])? != order["refundedCents"].as_i64().unwrap_or(-1) || list(&current["disputes"]).len() != list(&order["disputes"]).len() {
        return Ok(("changed", "The order changed while the request waited. Look at it again and resend.".into()));
    }
    let lines: Vec<Value> = list(&input["items"]).iter().map(|i| json!({ "lineItemId": i["id"], "quantity": i["quantity"], "restockType": "NO_RESTOCK" })).collect();
    let transactions: Vec<Value> = list(&input["quote"]["transactions"]).iter().map(|t| json!({ "orderId": order["id"], "kind": "REFUND", "gateway": t["gateway"], "amount": t["amount"], "parentId": t["parentId"] })).collect();
    let body = json!({ "query": REFUND, "variables": { "key": out["idempotencyKey"], "input": { "orderId": order["id"], "currency": order["currency"], "notify": false,
        "note": format!("Ticket {}: {}", ticket["id"], text(ticket, "reason")), "refundLineItems": lines, "shipping": { "fullRefund": ticket["reason"] != "changed_mind" }, "transactions": transactions } } });
    let url = k.setting("SHOPIFY_URL", "https://example.myshopify.com/admin/api/2026-10/graphql.json");
    let answer = k.send("Create refund", "POST", &url, Req { body: Some(body), auth: SHOPIFY_AUTH, ..Default::default() })?;
    let created = &answer["data"]["refundCreate"];
    if let Some(id) = created["refund"]["id"].as_str() { return Ok(("refunded", id.into())); }
    let errors = if created.is_null() { &answer["errors"] } else { &created["userErrors"] };
    Ok(("failed", format!("Shopify refused the refund: {}", list(errors).iter().map(|e| text(e, "message")).collect::<Vec<_>>().join("; "))))
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (tab, ticket_id) = (sheet(k), &input["ticket"]["id"]);
    if out["outcome"] == "done" {
        k.sheet_append("Log repeat", &tab, "Decisions", &LOG, &[json!({ "loggedAt": input["now"], "ticketId": ticket_id, "status": "repeat", "detail": "Already settled" })])?;
        return Ok(());
    }
    let (mut status, mut detail, mut reply) = (text(out, "outcome"), String::new(), out["reply"].as_str());
    if out["route"].as_i64() < Some(2) {
        let (step, channel) = if out["route"] == 0 { ("Ask support agent", k.setting("AGENT_CHANNEL", "#refunds")) } else { ("Ask support lead", k.setting("LEAD_CHANNEL", "#refund-leads")) };
        let question = text(out, "summary").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        (status, detail) = if k.approval(step, &channel, &format!("{question}\n\nRefund it now?"))? { pay(k, input, out)? } else { ("not_approved", "Nobody approved the refund. Decide by hand, then write the reply.".into()) };
        if status != "refunded" { reply = None; }
    }
    let doubts = list(&out["doubts"]).iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ");
    let amount = (status == "refunded").then(|| out["amountCents"].as_f64().unwrap_or(0.0) / 100.0);
    k.sheet_append("Log decision", &tab, "Decisions", &LOG, &[json!({ "loggedAt": input["now"], "ticketId": ticket_id, "orderName": input["orderName"], "status": status, "amount": amount, "doubts": doubts, "detail": detail })])?;
    let mut note = text(out, "summary").to_string();
    if !detail.is_empty() { note += &format!("\n\n{detail}"); }
    if let Some(reply) = reply { note += &format!("\n\nSuggested reply:\n{reply}"); }
    let url = ticket_url(k, ticket_id);
    k.send("Add private note", "PUT", &url, Req { body: Some(json!({ "ticket": { "comment": { "body": note, "public": false } } })), auth: ZENDESK_AUTH, ..Default::default() })?;
    k.send("Tag ticket", "PUT", &format!("{url}/tags"), Req { body: Some(json!({ "tags": [format!("refund-{status}")] })), auth: ZENDESK_AUTH, ..Default::default() })?;
    if ["dispute", "failed", "changed"].contains(&status) {
        let what = if detail.is_empty() { "A payment dispute is open or lost. Answer it with the evidence in the ticket." } else { &detail };
        let channel = k.setting("PAYMENTS_CHANNEL", "#payments");
        k.slack("Tell payments team", &channel, &format!(":warning: Refund for ticket {ticket_id} was not made ({status}). {what}"))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
