//! WhatsApp order status answers with handover. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};

const HUMAN: [&str; 17] = ["agent", "human", "person", "refund", "cancel", "return", "change", "address", "wrong", "damaged", "broken", "missing", "complaint", "not received", "never arrived", "not arrived", "didn't arrive"];
const STATUS: [&str; 9] = ["where", "track", "status", "deliver", "shipped", "order", "arrive", "parcel", "package"];
const LOG: [&str; 6] = ["messageId", "from", "at", "outcome", "order", "reason"];
const QUERY: &str = "query($byName: String!, $byPhone: String!) { byName: orders(first: 1, query: $byName) { nodes { ...O } } byPhone: customers(first: 2, query: $byPhone) { nodes { orders(first: 5, sortKey: CREATED_AT, reverse: true) { nodes { ...O } } } } } fragment O on Order { name createdAt cancelledAt phone shippingAddress { phone } fulfillments(first: 5) { estimatedDeliveryAt inTransitAt deliveredAt trackingInfo { company number url } } }";

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn arr(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn digits(t: &str) -> String { t.chars().filter(char::is_ascii_digit).collect() }
fn order_number(t: &str) -> Option<&str> { t.split(|c: char| !c.is_ascii_digit()).find(|n| (4..=8).contains(&n.len())) }
fn last(t: &str, n: usize) -> String { let all: Vec<char> = t.chars().collect(); all[all.len().saturating_sub(n)..].iter().collect() }
fn day(t: &Value) -> &str { s(t).get(..10).unwrap_or_default() }
fn ts(t: &Value) -> f64 { DateTime::parse_from_rfc3339(s(t)).map(|d| d.timestamp_millis() as f64 / 1000.0).unwrap_or(f64::NAN) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("WhatsApp message")?;
    let value = &body["entry"][0]["changes"][0]["value"];
    let m = &value["messages"][0];
    let channel = k.setting("SUPPORT_CHANNEL", "#support");
    if s(&m["from"]).is_empty() {
        if let Some(f) = arr(&value["statuses"]).iter().find(|x| x["status"] == "failed") {
            let why = f["errors"][0]["title"].as_str().unwrap_or("no reason given");
            k.slack("Warn failed delivery", &channel, &format!(":warning: WhatsApp did not deliver a message to the number ending {}: {why}", last(s(&f["recipient_id"]), 4)))?;
        }
        k.stop("Not a customer message");
    }
    let at = DateTime::from_timestamp(s(&m["timestamp"]).parse()?, 0).ok_or("bad timestamp")?.format("%Y-%m-%dT%H:%M:%S.000Z").to_string();
    let text: String = s(&m["text"]["body"]).chars().take(1000).collect();
    let message = json!({ "id": m["id"], "from": m["from"], "type": m["type"], "text": text, "at": at });
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let rows = k.sheet_rows("Read message log", &sheet, "Messages")?;
    let rows: Vec<&Value> = arr(&rows).iter().filter(|r| !s(&r["messageId"]).is_empty()).collect();
    if rows.iter().any(|r| r["messageId"] == message["id"]) { k.stop("This message was already handled"); }
    let text_of = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
    let history: Vec<Value> = rows.iter().filter(|r| text_of(&r["from"]) == s(&message["from"])).map(|r| json!({ "from": text_of(&r["from"]), "at": r["at"], "outcome": r["outcome"] })).collect();
    let url = k.setting("SHOP_URL", "https://example.myshopify.com") + "/admin/api/2026-10/graphql.json";
    let variables = json!({ "byName": format!("name:{}", order_number(&text).unwrap_or("0")), "byPhone": format!("phone:+{}", digits(s(&message["from"]))) });
    let reply = k.fetch("Find orders", "POST", &url, Req { body: Some(json!({ "query": QUERY, "variables": variables })), auth: Some("header:X-Shopify-Access-Token:SHOPIFY_TOKEN"), ..Default::default() })?;
    let data = &reply["data"];
    let mut found: Vec<Value> = vec![];
    for o in arr(&data["byName"]["nodes"]).iter().chain(arr(&data["byPhone"]["nodes"]).iter().flat_map(|c| arr(&c["orders"]["nodes"]))) {
        let shipments: Vec<Value> = arr(&o["fulfillments"]).iter().map(|f| {
            let t = &f["trackingInfo"][0];
            json!({ "company": t["company"], "number": t["number"], "url": t["url"], "estimatedDeliveryAt": f["estimatedDeliveryAt"], "inTransitAt": f["inTransitAt"], "deliveredAt": f["deliveredAt"] })
        }).collect();
        let phones: Vec<&str> = [&o["phone"], &o["shippingAddress"]["phone"]].into_iter().filter_map(Value::as_str).filter(|p| !p.is_empty()).collect();
        let order = json!({ "name": o["name"], "createdAt": o["createdAt"], "cancelledAt": o["cancelledAt"], "phones": phones, "shipments": shipments });
        match found.iter_mut().find(|x| x["name"] == o["name"]) { Some(x) => *x = order, None => found.push(order) }
    }
    Ok(json!({ "now": k.now(), "message": message, "history": history, "orders": found, "settings": {
        "maxRepliesPerHour": k.setting_json("MAX_REPLIES_PER_HOUR", json!(5))?, "staleTransitDays": k.setting_json("STALE_TRANSIT_DAYS", json!(4))?,
        "dispatchDays": k.setting_json("DISPATCH_DAYS", json!(3))?, "windowHours": k.setting_json("WINDOW_HOURS", json!(24))? } }))
}

// Decide

fn same_phone(a: &str, b: &str) -> bool { let (a, b) = (digits(a), digits(b)); a.len() >= 9 && b.len() >= 9 && last(&a, 9) == last(&b, 9) }
fn closed(o: &Value) -> bool { !o["cancelledAt"].is_null() || (!arr(&o["shipments"]).is_empty() && arr(&o["shipments"]).iter().all(|x| !x["deliveredAt"].is_null())) }

fn run(data: Value) -> Result<Value> {
    let (now, message, cfg) = (ts(&data["now"]), &data["message"], &data["settings"]);
    let limit = |key: &str| cfg[key].as_f64().unwrap_or(0.0);
    let done = |action: &str, reply: &str, reason: &str, order: Value, status: &str| -> Result<Value> {
        let late = (now - ts(&message["at"])) / 3600.0 >= limit("windowHours");
        let channel = if reply.is_empty() { "none" } else if !late { "text" } else if !status.is_empty() { "template" } else { "none" };
        Ok(json!({ "action": action, "channel": channel, "reply": if channel == "none" { "" } else { reply }, "reason": reason,
            "escalate": action == "handoff" || (late && !reply.is_empty() && channel == "none"), "order": order, "status": status }))
    };
    let lower = s(&message["text"]).to_lowercase();
    let text = lower.trim();
    let words: Vec<&str> = text.split(|c: char| !(c.is_ascii_lowercase() || c == '\'')).collect();
    let has = |terms: &[&'static str]| terms.iter().copied().find(|w| if w.contains(' ') { text.contains(w) } else { words.iter().any(|x| x.starts_with(w)) });

    if text == "stop" || text == "unsubscribe" { return done("optout", "You will get no more messages from us unless you write first.", "asked to stop", Value::Null, ""); }
    let sent = arr(&data["history"]).iter().filter(|h| h["from"] == message["from"] && h["outcome"] != "quiet" && now - ts(&h["at"]) < 3600.0).count();
    if sent as f64 >= limit("maxRepliesPerHour") { return done("quiet", "", &format!("{sent} replies to this number in the last hour"), Value::Null, ""); }
    if message["type"] != "text" { return done("handoff", "Thanks. A colleague will look at what you sent.", &format!("sent {}, not text", s(&message["type"])), Value::Null, ""); }
    if let Some(human) = has(&HUMAN) { return done("handoff", "Thanks. A colleague will take this over and reply here.", &format!("mentions \"{human}\""), Value::Null, ""); }
    let number = order_number(text);
    if number.is_none() && has(&STATUS).is_none() { return done("handoff", "Thanks. A colleague will read your message and reply here.", "not an order status question", Value::Null, ""); }

    let own: Vec<&Value> = arr(&data["orders"]).iter().filter(|o| arr(&o["phones"]).iter().any(|p| same_phone(s(p), s(&message["from"])))).collect();
    let order = if let Some(number) = number {
        match own.iter().find(|o| digits(s(&o["name"])) == number) {
            Some(o) => *o,
            None => return done("ask", &format!("I could not match order {number} to this phone number. Please check the number, or reply AGENT for a person."), "order not matched to the sender", Value::Null, ""),
        }
    } else {
        let open: Vec<&Value> = own.iter().copied().filter(|o| !closed(o)).collect();
        if open.len() > 1 {
            let names = open.iter().map(|o| s(&o["name"])).collect::<Vec<_>>().join(", ");
            return done("ask", &format!("You have {} open orders: {names}. Which one do you mean?", open.len()), "more than one open order", Value::Null, "");
        }
        match open.first().copied().or_else(|| own.iter().copied().max_by_key(|o| s(&o["createdAt"]))) {
            Some(o) => o,
            None => return done("ask", "I found no order for this phone number. Please send the order number from your confirmation email.", "no order for this phone", Value::Null, ""),
        }
    };

    let say = |action: &str, status: &str, reason: &str| done(action, &format!("Order {}: {status}", s(&order["name"])), reason, order["name"].clone(), status);
    if !order["cancelledAt"].is_null() { return say("reply", &format!("it was cancelled on {}. Reply AGENT if that is not what you expected.", day(&order["cancelledAt"])), "cancelled"); }
    let shipments = arr(&order["shipments"]);
    if shipments.is_empty() {
        let age = (now - ts(&order["createdAt"])) / 86400.0;
        if age > limit("dispatchDays") { return say("handoff", "it has not shipped yet and is later than usual. A colleague will check and reply here.", &format!("not shipped after {} days", age.floor())); }
        return say("reply", "we are preparing it. You will get the tracking link when it ships.", "not shipped yet");
    }
    let waiting: Vec<&Value> = shipments.iter().filter(|x| x["deliveredAt"].is_null()).collect();
    let Some(p) = waiting.first() else {
        let when = shipments.iter().map(|x| s(&x["deliveredAt"])).max().unwrap_or_default();
        return say("reply", &format!("it was delivered on {}. If you do not have it, reply MISSING.", when.get(..10).unwrap_or_default()), "delivered");
    };
    let link = if s(&p["url"]).is_empty() { String::new() } else { format!(" {}", s(&p["url"])) };
    let track = format!("{} {}{link}", p["company"].as_str().unwrap_or("Carrier"), s(&p["number"])).trim().to_string();
    let parts = if shipments.len() > 1 { format!(" {} of {} parcels have arrived.", shipments.len() - waiting.len(), shipments.len()) } else { String::new() };
    let eta = !s(&p["estimatedDeliveryAt"]).is_empty();
    let overdue = eta && now - ts(&p["estimatedDeliveryAt"]) > 86400.0;
    let silent = !eta && !s(&p["inTransitAt"]).is_empty() && now - ts(&p["inTransitAt"]) > limit("staleTransitDays") * 86400.0;
    if overdue || silent {
        let why = if overdue { format!("estimate {} has passed", day(&p["estimatedDeliveryAt"])) } else { format!("in transit since {} with no estimate", day(&p["inTransitAt"])) };
        return say("handoff", &format!("the parcel looks delayed. Tracking: {track}. A colleague will chase the carrier and reply here.{parts}"), &why);
    }
    let expected = if eta { format!(", expected {}", day(&p["estimatedDeliveryAt"])) } else { String::new() };
    say("reply", &format!("it is on its way{expected}. Tracking: {track}.{parts}"), "in transit")
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let message = &data["message"];
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let url = format!("https://graph.facebook.com/v27.0/{}/messages", k.setting("PHONE_NUMBER_ID", "106540352242922"));
    let wa = Some("bearer:WHATSAPP_TOKEN");
    if out["channel"] == "text" {
        let body = json!({ "messaging_product": "whatsapp", "recipient_type": "individual", "to": message["from"], "type": "text", "text": { "preview_url": false, "body": out["reply"] } });
        k.send("Send WhatsApp reply", "POST", &url, Req { body: Some(body), auth: wa, ..Default::default() })?;
    } else if out["channel"] == "template" {
        let template = json!({ "name": k.setting("TEMPLATE_NAME", "order_status_update"), "language": { "code": "en_US" },
            "components": [{ "type": "body", "parameters": [{ "type": "text", "text": out["order"] }, { "type": "text", "text": out["status"] }] }] });
        let body = json!({ "messaging_product": "whatsapp", "recipient_type": "individual", "to": message["from"], "type": "template", "template": template });
        k.send("Send WhatsApp template", "POST", &url, Req { body: Some(body), auth: wa, ..Default::default() })?;
    }
    if out["escalate"] == true {
        let url = k.setting("ZENDESK_URL", "https://example.zendesk.com") + "/api/v2/tickets";
        let reply = if s(&out["reply"]).is_empty() { "nothing" } else { s(&out["reply"]) };
        let note = format!("From +{}\nThey wrote: {}\nWe answered: {reply}", s(&message["from"]), s(&message["text"]));
        let body = json!({ "ticket": { "subject": format!("WhatsApp: {}", s(&out["reason"])), "external_id": message["id"], "tags": ["whatsapp-handover"], "comment": { "public": false, "body": note } } });
        let ticket = k.send("Open handover ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:ZENDESK_USER:ZENDESK_API_TOKEN"), ..Default::default() })?;
        let channel = k.setting("SUPPORT_CHANNEL", "#support");
        k.slack("Alert support team", &channel, &format!("WhatsApp handover, ticket {}: {}. Number ending {}.", ticket["ticket"]["id"], s(&out["reason"]), last(s(&message["from"]), 4)))?;
    }
    if out["action"] == "optout" { k.sheet_append("Record opt-out", &sheet, "OptOuts", &["from", "at"], &[json!({ "from": message["from"], "at": data["now"] })])?; }
    k.sheet_append("Log message", &sheet, "Messages", &LOG, &[json!({ "messageId": message["id"], "from": message["from"], "at": data["now"], "outcome": out["action"], "order": out["order"], "reason": out["reason"] })])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
