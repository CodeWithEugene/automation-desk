//! Check the discount on a HubSpot quote and get the right people to approve it. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::HashMap;

const API: &str = "https://api.hubapi.com/crm/v3/objects";
const AUTH: Option<&str> = Some("bearer:HUBSPOT_TOKEN");
const LEVELS: [&str; 4] = ["rep", "manager", "finance", "cfo"];
const COLUMNS: [&str; 13] = ["loggedAt", "quoteId", "dealId", "title", "owner", "discount", "margin", "netBase", "level", "outcome", "approvedBy", "reason", "fingerprint"];

#[derive(Deserialize)]
struct Input { now: String, reason: String, quote: Quote, lines: Vec<Line>, products: Vec<Product>, people: Vec<Person>, decisions: Vec<Decision>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Quote { id: String, title: String, status: String, expires: String, total: Option<f64>, currency: String, owner_id: String, deal_id: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line { id: String, name: String, product_id: String, quantity: f64, price: f64, amount: f64 }

#[derive(Deserialize)]
struct Product { id: String, price: Option<f64>, cost: Option<f64> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person { owner_id: String, name: String, slack_id: String, role: String, manager_id: String, deputy_id: String, away_until: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Decision { logged_at: String, quote_id: String, deal_id: String, discount: f64, net_base: f64, outcome: String, approved_by: String, fingerprint: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    portal_id: String, limits: [f64; 3], limits_large: [f64; 3], large_deal: f64, margin_finance: f64, margin_cfo: f64, line_limit: f64, approval_days: i64, min_reason: usize, rates: HashMap<String, f64>,
}

fn ms(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis()) }
fn text(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }).trim().into() }
fn number(v: &Value) -> Result<Option<f64>> { let t = text(v); Ok(if t.is_empty() { None } else { Some(t.parse()?) }) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn slack_safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn ops(k: &Kit) -> String { k.setting("OPS_CHANNEL", "#deal-desk") }

// Collect

fn read_quote(k: &mut Kit, step: &str, id: &str) -> Result<(Value, Vec<Value>)> {
    let query = [("properties", "hs_title,hs_status,hs_expiration_date,hs_quote_amount,hs_currency,hubspot_owner_id"), ("associations", "line_items,deals")];
    let q = k.fetch(step, "GET", &format!("{API}/quotes/{id}"), Req { query: &query, auth: AUTH, ..Default::default() })?;
    let inputs = rows(&q["associations"]["line items"]["results"]).iter().map(|x| json!({ "id": x["id"] })).collect();
    Ok((q, inputs))
}

fn read_lines(k: &mut Kit, step: &str, inputs: &[Value], soft: bool) -> Result<Vec<Value>> {
    let body = json!({ "properties": ["name", "quantity", "price", "amount", "hs_product_id"], "inputs": inputs });
    let found = k.fetch(step, "POST", &format!("{API}/line_items/batch/read"), Req { body: Some(body), auth: AUTH, soft, ..Default::default() })?;
    rows(&found["results"]).iter().map(|x| {
        let p = &x["properties"];
        Ok(json!({ "id": text(&x["id"]), "name": text(&p["name"]), "productId": text(&p["hs_product_id"]), "quantity": number(&p["quantity"])?.unwrap_or(1.0), "price": number(&p["price"])?.unwrap_or(0.0),
            "amount": number(&p["amount"])?.unwrap_or(0.0) }))
    }).collect()
}

fn fingerprint(currency: &str, total: Option<f64>, lines: &[Line]) -> String {
    let mut printed: Vec<String> = lines.iter().map(|l| format!("{}:{}:{}", l.id, l.quantity, l.amount)).collect();
    printed.sort();
    format!("{currency} {} {}", total.map_or("-".into(), |t| t.to_string()), printed.join("|"))
}

fn currency(p: &Value) -> String { let c = text(&p["hs_currency"]); if c.is_empty() { "USD".into() } else { c } }

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Quote submitted")?;
    let id = text(&body["quoteId"]);
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        let channel = ops(k);
        k.slack("Report a bad request", &channel, "A quote was sent for approval without a quote number. Check the HubSpot workflow that sends it.")?;
        k.stop("No quote number");
    }
    let (q, inputs) = read_quote(k, "Get quote", &id)?;
    let lines = if inputs.is_empty() { vec![] } else { read_lines(k, "Get line items", &inputs, false)? };
    let mut ids: Vec<String> = vec![];
    for l in &lines { let id = text(&l["productId"]); if !id.is_empty() && !ids.contains(&id) { ids.push(id); } }
    let mut products = vec![];
    if !ids.is_empty() {
        let body = json!({ "properties": ["price", "hs_cost_of_goods_sold"], "inputs": ids.iter().map(|i| json!({ "id": i })).collect::<Vec<_>>() });
        let found = k.fetch("Get products", "POST", &format!("{API}/products/batch/read"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
        for x in rows(&found["results"]) { products.push(json!({ "id": text(&x["id"]), "price": number(&x["properties"]["price"])?, "cost": number(&x["properties"]["hs_cost_of_goods_sold"])? })); }
    }
    let people: Vec<Value> = rows(&k.sheet_rows("Read people", &sheet(k), "People")?).iter().filter(|r| !text(&r["ownerId"]).is_empty()).map(|r| json!({ "ownerId": text(&r["ownerId"]), "name": r["name"], "slackId": r["slackId"],
        "role": r["role"], "managerId": text(&r["managerId"]), "deputyId": text(&r["deputyId"]), "awayUntil": if text(&r["awayUntil"]).is_empty() { Value::Null } else { r["awayUntil"].clone() } })).collect();
    let mut decisions = vec![];
    for r in rows(&k.sheet_rows("Read decisions", &sheet(k), "Decisions")?).iter().filter(|r| !text(&r["quoteId"]).is_empty()) {
        decisions.push(json!({ "loggedAt": r["loggedAt"], "quoteId": text(&r["quoteId"]), "dealId": text(&r["dealId"]), "discount": number(&r["discount"])?.unwrap_or(0.0), "netBase": number(&r["netBase"])?.unwrap_or(0.0),
            "outcome": r["outcome"], "approvedBy": text(&r["approvedBy"]), "fingerprint": text(&r["fingerprint"]) }));
    }
    let p = &q["properties"];
    let settings = k.setting_json("RULES", json!({ "portalId": "123456", "limits": [10, 20, 30], "limitsLarge": [5, 15, 25], "largeDeal": 50000, "marginFinance": 40, "marginCfo": 20, "lineLimit": 40, "approvalDays": 30, "minReason": 15,
        "rates": { "USD": 1, "EUR": 1.1, "KES": 0.0077 } }))?;
    Ok(json!({ "now": k.now(), "reason": text(&body["reason"]), "lines": lines, "products": products, "people": people, "decisions": decisions, "settings": settings,
        "quote": { "id": text(&q["id"]), "title": text(&p["hs_title"]), "status": text(&p["hs_status"]), "expires": text(&p["hs_expiration_date"]).chars().take(10).collect::<String>(), "total": number(&p["hs_quote_amount"])?,
            "currency": currency(p), "ownerId": text(&p["hubspot_owner_id"]), "dealId": text(&q["associations"]["deals"]["results"][0]["id"]) } }))
}

// Decide

struct Sums { full: f64, net: f64, cost: Option<f64>, custom: usize, off: Vec<(String, f64)>, whole: bool }

/// List prices come from the product library. A price that the rep typed over would hide the discount.
fn add_up(quote: &Quote, lines: &[Line], products: &[Product], rate: Option<f64>) -> Sums {
    let mut s = Sums { full: 0.0, net: 0.0, cost: Some(0.0), custom: 0, off: vec![], whole: false };
    for l in lines {
        let product = products.iter().find(|p| p.id == l.product_id);
        let library = |v: Option<f64>| rate.and_then(|r| v.map(|v| v / r));
        let price = library(product.and_then(|p| p.price));
        if price.is_none() { s.custom += 1; }
        s.cost = s.cost.zip(library(product.and_then(|p| p.cost))).map(|(sum, c)| sum + c * l.quantity);
        let full = price.unwrap_or(l.price).max(l.price) * l.quantity;
        s.full += full;
        s.net += l.amount;
        s.off.push((l.name.clone(), if full > 0.0 { round((1.0 - l.amount / full) * 100.0, 1) } else { 0.0 }));
    }
    if let Some(total) = quote.total.filter(|t| *t < s.net - 0.01) { s.net = total; s.whole = true; }
    s
}

/// 0 rep, 1 manager, 2 finance, 3 CFO. The strictest rule wins.
fn approval_level(sums: &Sums, discount: f64, margin: Option<f64>, large: bool, s: &Settings) -> (usize, Vec<String>) {
    let limits = if large { &s.limits_large } else { &s.limits };
    let (mut level, mut why) = (limits.iter().filter(|x| discount > **x).count(), vec![]);
    if level > 0 { why.push(format!("The discount of {discount:.1}% is above {}%{}", limits[level - 1], if large { " for a large deal" } else { "" })); }
    if let Some(m) = margin {
        if m < s.margin_cfo { level = 3; why.push(format!("The margin of {m:.1}% is below {}%", s.margin_cfo)); }
        else if m < s.margin_finance { level = level.max(2); why.push(format!("The margin of {m:.1}% is below {}%", s.margin_finance)); }
    }
    let deep: Vec<String> = sums.off.iter().filter(|x| x.1 > s.line_limit).map(|(name, pct)| format!("{name} ({pct:.1}%)")).collect();
    if !deep.is_empty() { level = level.max(1); why.push(format!("More than {}% off on {}", s.line_limit, deep.join(", "))); }
    if sums.cost.is_none() && discount > 0.0 { level = level.max(1); why.push("The margin is unknown, because a cost price is missing".into()); }
    (level, why)
}

fn find_approvers<'a>(rep: &Person, level: usize, people: &'a [Person], today: &str) -> (Vec<&'a Person>, Vec<&'static str>) {
    let away = |p: &Person| p.away_until.as_deref().is_some_and(|t| t >= today);
    let person = |id: &str| people.iter().find(|p| p.owner_id == id);
    let (mut found, mut missing): (Vec<&Person>, Vec<&str>) = (vec![], vec![]);
    for role in ["manager", LEVELS[level]].into_iter().take(if level > 1 { 2 } else { 1 }) {
        let mut p = if role == "manager" { person(&rep.manager_id) } else { people.iter().find(|x| x.role == role) };
        if let Some(gone) = p.filter(|p| away(p)) { p = person(&gone.deputy_id); }
        // Nobody approves their own quote.
        match p.filter(|p| p.owner_id != rep.owner_id && !away(p)) {
            None => missing.push(role),
            Some(p) => if !found.iter().any(|a| a.slack_id == p.slack_id) { found.push(p); },
        }
    }
    (found, missing)
}

fn run(data: Value) -> Result<Value> {
    let Input { now, reason, quote, lines, products, people, decisions, settings: s } = serde_json::from_value(data)?;
    let (today, rate, mut notes) = (&now[..10], s.rates.get(&quote.currency).copied(), vec![]);
    let sums = add_up(&quote, &lines, &products, rate);
    if sums.whole { notes.push("The quote total is lower than its lines, so a discount on the whole quote is included".to_string()); }
    let discount = if sums.full > 0.0 { round((1.0 - sums.net / sums.full) * 100.0, 1) } else { 0.0 };
    let margin = sums.cost.filter(|_| sums.net > 0.0).map(|c| round((1.0 - c / sums.net) * 100.0, 1));

    // Other quotes for the same deal count towards its size, so splitting a deal does not lower the approver.
    let at = ms(&now)?;
    let recent = |d: &Decision| -> Result<bool> { Ok(at - ms(&d.logged_at)? <= s.approval_days * 86_400_000) };
    let mut latest: Vec<&Decision> = vec![];
    for d in decisions.iter().filter(|d| !quote.deal_id.is_empty() && d.deal_id == quote.deal_id && d.quote_id != quote.id) {
        if !recent(d)? { continue; }
        latest.retain(|x| x.quote_id != d.quote_id);
        latest.push(d);
    }
    latest.retain(|d| d.outcome != "refused");
    if !latest.is_empty() {
        let who = if latest.len() == 1 { "Another quote".into() } else { format!("{} other quotes", latest.len()) };
        notes.push(format!("{who} for the same deal from the last {} days counted towards its size", s.approval_days));
    }
    let net_base = round(sums.net * rate.unwrap_or(1.0), 2);
    let large = net_base + latest.iter().map(|d| d.net_base).sum::<f64>() >= s.large_deal;
    let (level, why) = approval_level(&sums, discount, margin, large, &s);
    if sums.custom > 0 {
        notes.push(if rate.is_some() { format!("{} of {} lines have no price in the product library, so the price on the quote was used", sums.custom, lines.len()) }
            else { format!("There is no exchange rate for {}, so the prices on the quote were used", quote.currency) });
    }

    let print = fingerprint(&quote.currency, quote.total, &lines);
    let name = format!("<https://app.hubspot.com/contacts/{}/record/0-14/{}|{}>", s.portal_id, quote.id, slack_safe(&quote.title));
    let mut out = json!({ "action": "free", "level": LEVELS[level], "discount": discount, "margin": margin, "repSlackId": null, "approvers": [], "card": null, "repMessage": null, "opsMessage": null, "fingerprint": print, "row": null });
    let Some(rep) = people.iter().find(|p| p.owner_id == quote.owner_id) else {
        out["action"] = json!("stuck");
        out["opsMessage"] = json!(format!("Quote {name} cannot be checked. Its owner {} is not on the People tab.", if quote.owner_id.is_empty() { "(empty)" } else { &quote.owner_id }));
        return Ok(out);
    };
    out["repSlackId"] = json!(rep.slack_id);
    let row = |outcome: &str, by: &str| json!({ "loggedAt": now, "quoteId": quote.id, "dealId": quote.deal_id, "title": quote.title, "owner": rep.name, "discount": discount, "margin": margin.map_or(json!(""), |m| json!(m)),
        "netBase": net_base, "level": LEVELS[level], "outcome": outcome, "approvedBy": by, "reason": reason, "fingerprint": print });

    let same = decisions.iter().rfind(|d| d.quote_id == quote.id && d.fingerprint == print);
    let approved = match same { Some(d) if d.outcome == "approved" && recent(d)? => Some(d), _ => None };
    let fix = if ["APPROVED", "APPROVAL_NOT_NEEDED"].contains(&quote.status.as_str()) { Some("It is already published. Make a copy and change that.".to_string()) }
        else if quote.status == "PENDING_APPROVAL" { Some("It is already waiting for an answer.".into()) }
        else if lines.is_empty() { Some("It has no line items.".into()) }
        else if quote.expires.is_empty() || quote.expires.as_str() < today { Some("Its expiry date is missing or has passed.".into()) }
        else if let Some(d) = same.filter(|d| d.outcome == "refused") { Some(format!("The same prices were refused on {}. Change the quote first.", &d.logged_at[..10])) }
        else if approved.is_none() && level > 0 && reason.chars().count() < s.min_reason {
            Some(format!("It needs approval by {}. Please send it again with a reason, for example a competing offer or a longer contract.", LEVELS[level]))
        } else { None };
    if let Some(fix) = fix {
        out["action"] = json!("return");
        out["repMessage"] = json!(format!("Quote {name} was not sent for approval. {fix}"));
        return Ok(out);
    }
    if let Some(d) = approved {
        out["row"] = row("approved before", &d.approved_by);
        out["repMessage"] = json!(format!("Quote {name} was approved on {} by {} and has not changed. You can publish it.", &d.logged_at[..10], slack_safe(&d.approved_by)));
        return Ok(out);
    }
    if level == 0 {
        out["row"] = row("within limit", "");
        out["repMessage"] = json!(format!("Quote {name} needs no approval. The discount is {discount:.1}%. You can publish it."));
        return Ok(out);
    }

    let (approvers, missing) = find_approvers(rep, level, &people, today);
    if !missing.is_empty() {
        out["action"] = json!("stuck");
        out["opsMessage"] = json!(format!("Quote {name} needs approval, but nobody is available as {}. Check managers and deputies on the People tab.", missing.join(" and ")));
        return Ok(out);
    }
    if let Some(d) = decisions.iter().rfind(|d| d.quote_id == quote.id && d.outcome == "refused") { notes.push(format!("An earlier version with {:.1}% was refused on {}", d.discount, &d.logged_at[..10])); }
    let by = approvers.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(" and ");
    let mut card = vec![format!("Approve this discount? {name} by {}", slack_safe(&rep.name)),
        format!("List {c} {:.2}, offered {c} {:.2}: {discount:.1}% off. Margin {}.", sums.full, sums.net, margin.map_or("unknown".into(), |m| format!("{m:.1}%")), c = quote.currency)];
    card.extend(why.iter().map(|x| format!("- {}", slack_safe(x))));
    card.extend(notes.iter().map(|x| format!("- {x}")));
    card.push(format!("Reason from the rep: {}", slack_safe(&reason)));
    out["action"] = json!("ask");
    out["approvers"] = json!(approvers.iter().map(|a| json!({ "name": a.name, "slackId": a.slack_id })).collect::<Vec<_>>());
    out["row"] = row("approved", &by);
    out["card"] = json!(card.join("\n"));
    out["repMessage"] = json!(format!("Quote {name} was approved by {}. You can publish it. If you change a price, send it for approval again.", slack_safe(&by)));
    Ok(out)
}

// Act

fn ask(k: &mut Kit, out: &Value) -> Result<bool> {
    let (card, approvers) = (text(&out["card"]), rows(&out["approvers"]));
    if !k.approval("Ask first approver", &text(&approvers[0]["slackId"]), &card)? { return Ok(false); }
    if approvers.len() < 2 { return Ok(true); }
    k.approval("Ask second approver", &text(&approvers[1]["slackId"]), &format!("{card}\nAlready approved by {}.", text(&approvers[0]["name"])))
}

fn act(k: &mut Kit, _input: &Value, out: &Value) -> Result<()> {
    let (rep, id, tab, message) = (text(&out["repSlackId"]), text(&out["row"]["quoteId"]), sheet(k), text(&out["repMessage"]));
    let mut row = out["row"].clone();
    match out["action"].as_str() {
        Some("stuck") => { let channel = ops(k); k.slack("Tell the deal desk", &channel, &text(&out["opsMessage"]))?; return Ok(()); }
        Some("return") => { k.slack("Tell rep what to fix", &rep, &message)?; return Ok(()); }
        Some("free") => {
            k.sheet_append("Log without approval", &tab, "Decisions", &COLUMNS, &[row])?;
            k.slack("Tell rep to publish", &rep, &message)?;
            return Ok(());
        }
        _ => {}
    }
    let url = format!("{API}/quotes/{id}");
    let status = |value: &str| Req { body: Some(json!({ "properties": { "hs_status": value } })), auth: AUTH, ..Default::default() };
    k.send("Mark as waiting", "PATCH", &url, status("PENDING_APPROVAL"))?;
    if !ask(k, out)? {
        k.send("Mark as rejected", "PATCH", &url, status("REJECTED"))?;
        row["outcome"] = json!("refused");
        row["approvedBy"] = json!("");
        k.sheet_append("Log refusal", &tab, "Decisions", &COLUMNS, &[row])?;
        let names = rows(&out["approvers"]).iter().map(|a| text(&a["name"])).collect::<Vec<_>>().join(" or ");
        k.slack("Tell rep it was refused", &rep, &format!("The discount on quote {id} was refused, or nobody answered within 3 days. Talk to {names}, change the quote and send it again."))?;
        return Ok(());
    }
    let (q, inputs) = read_quote(k, "Read quote again", &id)?;
    let lines: Vec<Line> = serde_json::from_value(json!(read_lines(k, "Read lines again", &inputs, true)?))?;
    // The status APPROVED would publish it at once.
    k.send("Back to draft", "PATCH", &url, status("DRAFT"))?;
    let p = &q["properties"];
    if out["fingerprint"] != fingerprint(&currency(p), number(&p["hs_quote_amount"])?, &lines) {
        k.slack("Tell rep it changed", &rep, &format!("Quote {id} was changed while it waited, so the approval does not count. Please send it again."))?;
        return Ok(());
    }
    k.sheet_append("Log approval", &tab, "Decisions", &COLUMNS, &[row])?;
    k.slack("Tell rep it is approved", &rep, &message)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
