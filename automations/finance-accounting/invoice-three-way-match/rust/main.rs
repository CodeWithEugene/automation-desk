//! Three-way match of supplier invoices against order and goods receipt. See ../README.md.
use adesk::chrono::{Days, NaiveDate};
use adesk::{encode, json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::HashMap;

const AUTH: Option<&str> = Some("header:Authorization:ERPNEXT_TOKEN"); // the whole value: "token KEY:SECRET"
const CLOSED: [&str; 4] = ["Draft", "On Hold", "Closed", "Cancelled"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, settings: Settings, invoices: Vec<Invoice>, order_lines: Vec<OrderLine>, receipts: Vec<Receipt>, billed: Vec<Billed>, posted: Vec<Posted>, earlier: Vec<Earlier> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    company_currency: String, price_tolerance_pct: f64, qty_tolerance_pct: f64, tolerance_amount: f64, max_tolerated_amount: f64, approval_amount: f64,
    chase_after_days: i64, escalate_after_days: i64, service_item_groups: Vec<String>, receiving_email: String, finance_email: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invoice { name: String, supplier: String, supplier_name: String, bill_no: String, bill_date: String, currency: String, conversion_rate: f64, charges: f64, total: f64, lines: Vec<Line> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line { item: String, qty: f64, price: f64, order: Option<String>, po_line: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrderLine { line: String, order: String, supplier: String, currency: String, status: String, buyer: String, order_net: f64, order_charges: f64, item_group: String, qty: f64, price: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt { po_line: Option<String>, accepted: f64, rejected: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Billed { po_line: Option<String>, qty: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Posted { name: String, supplier: String, bill_no: String }

#[derive(Deserialize)]
struct Earlier { invoice: String, status: String, stage: i64, reasons: String }

#[derive(Default)]
struct Found { block: Vec<String>, dispute: Vec<String>, wait: Vec<String> }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn num(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }
fn erp(k: &Kit, doctype: &str) -> String { k.setting("ERPNEXT_URL", "https://erp.example.com") + "/api/resource/" + &encode(doctype) }
fn date(s: &str) -> Result<NaiveDate> { Ok(NaiveDate::parse_from_str(s.get(..10).ok_or("no date")?, "%Y-%m-%d")?) }

// Collect

fn child(doctype: &str, names: &[(&str, &str)]) -> Vec<String> { names.iter().map(|(n, alias)| format!("`tab{doctype}`.`{n}` as {alias}")).collect() }

/// One row per child line when `fields` names a child table.
fn rows(k: &mut Kit, step: &str, doctype: &str, fields: &[&str], children: Vec<String>, filters: Value) -> Result<Vec<Value>> {
    let fields = json!(fields.iter().map(|f| f.to_string()).chain(children).collect::<Vec<_>>()).to_string();
    let (url, filters) = (erp(k, doctype), filters.to_string());
    let query = [("fields", &*fields), ("filters", &*filters), ("limit_page_length", "1000")];
    let data = list(&k.fetch(step, "GET", &url, Req { query: &query, auth: AUTH, ..Default::default() })?["data"], step)?.clone();
    if data.len() >= 1000 { return Err(format!("{step} returned 1000 rows or more. Narrow the query before trusting a match").into()); }
    Ok(data)
}

fn unique<'a>(values: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for v in values.filter_map(Value::as_str).filter(|v| !v.is_empty()) { if !out.iter().any(|o| o == v) { out.push(v.into()); } }
    if out.is_empty() { out.push(String::new()); }
    out
}

/// Price per stock unit.
fn unit(rate: &Value, factor: &Value) -> f64 { round(num(rate) / factor.as_f64().filter(|f| *f != 0.0).unwrap_or(1.0), 6) }

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let rules = k.setting_json("MATCH_RULES", json!({ "companyCurrency": "KES", "priceTolerancePct": 2, "qtyTolerancePct": 1, "toleranceAmount": 500, "maxToleratedAmount": 1000, "approvalAmount": 500000,
        "chaseAfterDays": 3, "escalateAfterDays": 7, "serviceItemGroups": ["Services"], "receivingEmail": "stores@example.com", "financeEmail": "ap@example.com" }))?;
    let url = erp(k, "Purchase Invoice");
    let query = [("fields", r#"["name"]"#), ("filters", r#"[["docstatus","=",0],["is_return","=",0]]"#), ("order_by", "bill_date asc"), ("limit_page_length", "50")];
    let drafts = k.fetch("List draft invoices", "GET", &url, Req { query: &query, auth: AUTH, ..Default::default() })?;
    let mut docs = vec![];
    for (i, d) in list(&drafts["data"], "drafts")?.iter().enumerate() {
        let one = format!("{url}/{}", encode(text(&d["name"])));
        docs.push(k.fetch("Read invoice", "GET", &one, Req { auth: AUTH, item: Some(i), ..Default::default() })?["data"].clone());
    }
    if docs.is_empty() { k.stop("No draft invoices"); }
    let orders = unique(docs.iter().flat_map(|d| d["items"].as_array().into_iter().flatten()).map(|l| &l["purchase_order"]));
    let suppliers = unique(docs.iter().map(|d| &d["supplier"]));
    let since = (date(&now)? - Days::new(365)).to_string();

    let ordered = rows(k, "Read orders", "Purchase Order", &["name", "supplier", "currency", "status", "owner", "net_total", "total_taxes_and_charges"],
        child("Purchase Order Item", &[("name", "po_line"), ("item_group", "item_group"), ("stock_qty", "stock_qty"), ("net_rate", "net_rate"), ("conversion_factor", "conversion_factor")]), json!([["name", "in", orders]]))?;
    let received = rows(k, "Read receipts", "Purchase Receipt", &["name"],
        child("Purchase Receipt Item", &[("purchase_order_item", "po_line"), ("stock_qty", "stock_qty"), ("rejected_qty", "rejected_qty"), ("conversion_factor", "conversion_factor")]),
        json!([["docstatus", "=", 1], ["Purchase Receipt Item", "purchase_order", "in", orders]]))?;
    let billed = rows(k, "Read billed lines", "Purchase Invoice", &["name"], child("Purchase Invoice Item", &[("po_detail", "po_line"), ("stock_qty", "stock_qty")]),
        json!([["docstatus", "=", 1], ["Purchase Invoice Item", "purchase_order", "in", orders]]))?;
    let posted = rows(k, "Read posted numbers", "Purchase Invoice", &["name", "supplier", "bill_no"], vec![],
        json!([["docstatus", "=", 1], ["is_return", "=", 0], ["supplier", "in", suppliers], ["posting_date", ">=", since]]))?;
    let names: Vec<&Value> = docs.iter().map(|d| &d["name"]).collect();
    let earlier = k.sql_rows("Read earlier decisions", "SELECT DISTINCT ON (invoice) invoice, status, stage, reasons FROM ap_match_log WHERE invoice IN (SELECT json_array_elements_text($1::json)) ORDER BY invoice, decided_at DESC", &[json!(names)])?;

    let or = |a: &Value, b: &Value| if text(a).is_empty() { b.clone() } else { a.clone() };
    let mut invoices = vec![];
    for d in &docs {
        let lines: Vec<Value> = list(&d["items"], "items")?.iter().map(|l| json!({ "item": or(&l["item_code"], &l["item_name"]), "qty": l["stock_qty"], "price": unit(&l["net_rate"], &l["conversion_factor"]),
            "order": l["purchase_order"], "poLine": l["po_detail"] })).collect();
        invoices.push(json!({ "name": d["name"], "supplier": d["supplier"], "supplierName": d["supplier_name"], "billNo": text(&d["bill_no"]), "billDate": or(&d["bill_date"], &d["posting_date"]),
            "currency": d["currency"], "conversionRate": d["conversion_rate"], "charges": num(&d["total_taxes_and_charges"]), "total": d["grand_total"], "lines": lines }));
    }
    Ok(json!({
        "now": now, "settings": rules, "invoices": invoices,
        "orderLines": ordered.iter().map(|o| json!({ "line": o["po_line"], "order": o["name"], "supplier": o["supplier"], "currency": o["currency"], "status": o["status"], "buyer": o["owner"], "orderNet": o["net_total"],
            "orderCharges": num(&o["total_taxes_and_charges"]), "itemGroup": text(&o["item_group"]), "qty": o["stock_qty"], "price": unit(&o["net_rate"], &o["conversion_factor"]) })).collect::<Vec<_>>(),
        "receipts": received.iter().map(|r| json!({ "poLine": r["po_line"], "accepted": r["stock_qty"], "rejected": num(&r["rejected_qty"]) * r["conversion_factor"].as_f64().filter(|f| *f != 0.0).unwrap_or(1.0) })).collect::<Vec<_>>(),
        "billed": billed.iter().map(|b| json!({ "poLine": b["po_line"], "qty": b["stock_qty"] })).collect::<Vec<_>>(),
        "posted": posted.iter().map(|p| json!({ "name": p["name"], "supplier": p["supplier"], "billNo": text(&p["bill_no"]) })).collect::<Vec<_>>(),
        "earlier": list(&earlier, "earlier decisions")?.iter().map(|e| json!({ "invoice": e["invoice"], "status": e["status"], "stage": e["stage"], "reasons": e["reasons"] })).collect::<Vec<_>>(),
    }))
}

// Decide

/// "KT/097", "kt 097" and "KT-097" are the same supplier document.
fn plain_number(s: &str) -> String { s.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect() }

fn order_problem(line: &Line, order: Option<&OrderLine>, inv: &Invoice) -> Option<String> {
    if line.po_line.as_deref().unwrap_or_default().is_empty() { return Some("no purchase order on this line".into()); }
    let Some(o) = order else { return Some(format!("order line not found on {}", line.order.as_deref().unwrap_or("null"))) };
    if o.supplier != inv.supplier { return Some(format!("{} belongs to {}", o.order, o.supplier)); }
    if CLOSED.contains(&&*o.status) { return Some(format!("{} is {}", o.order, o.status.to_lowercase())); }
    if o.currency != inv.currency { return Some(format!("invoiced in {}, ordered in {}", inv.currency, o.currency)); }
    None
}

/// Compares one line with its order and receipts. Returns the money value of the differences that were let through.
fn check_line(line: &Line, order: &OrderLine, inv: &Invoice, data: &Input, gone_now: f64, found: &mut Found) -> f64 {
    let (s, qty, item, mut tolerated) = (&data.settings, line.qty, &line.item, 0.0);
    let base = |amount: f64| round(amount * inv.conversion_rate, 2);
    let over = line.price - order.price;
    let over_pct = if order.price > 0.0 { round(over / order.price * 100.0, 2) } else if over > 0.0 { 100.0 } else { 0.0 };
    let over_value = base(over * qty);
    if over_pct > s.price_tolerance_pct || over_value > s.tolerance_amount {
        found.dispute.push(format!("{item}: price {} against {} ordered, {over_pct}% or {over_value} {} too much", round(line.price, 2), round(order.price, 2), s.company_currency));
    } else if over_value > 0.0 { tolerated += over_value; }

    // Accepted goods only. The order's own received_qty also counts rejected goods.
    let mine = || data.receipts.iter().filter(|r| r.po_line == line.po_line);
    let (accepted, rejected) = (mine().map(|r| r.accepted).sum::<f64>(), mine().map(|r| r.rejected).sum::<f64>());
    let gone = data.billed.iter().filter(|b| b.po_line == line.po_line).map(|b| b.qty).sum::<f64>() + gone_now;
    let left = (order.qty - gone).max(0.0);
    let ready = if s.service_item_groups.contains(&order.item_group) { left } else { (accepted - gone).max(0.0) };
    let short = round(qty - ready, 3);
    if short > 0.0 {
        let short_value = base(short * line.price);
        if short / qty * 100.0 <= s.qty_tolerance_pct && short_value <= s.tolerance_amount { tolerated += short_value; }
        else if qty > left { found.dispute.push(format!("{item}: {qty} invoiced, only {} ordered and not yet billed", round(left, 3))); }
        else if rejected > 0.0 && accepted + rejected - gone >= qty { found.dispute.push(format!("{item}: {short} of {qty} were rejected at receipt")); }
        else { found.wait.push(format!("{item}: {short} of {qty} not booked in yet")); }
    }
    tolerated
}

fn decide(inv: &Invoice, data: &Input, claimed: &mut HashMap<String, f64>, seen: &mut HashMap<(String, String), String>) -> Result<Value> {
    let s = &data.settings;
    let (mut found, mut taken, mut tolerated, mut expected) = (Found::default(), HashMap::<String, f64>::new(), 0.0, 0.0);
    let mut buyer: Option<&str> = None;
    let key = (inv.supplier.clone(), plain_number(&inv.bill_no));
    if key.1.is_empty() { found.block.push("supplier invoice number is missing".into()); }
    else {
        if let Some(twin) = seen.get(&key) { found.block.push(format!("same supplier and invoice number as {twin}")); }
        seen.entry(key).or_insert_with(|| inv.name.clone());
    }
    if inv.lines.is_empty() { found.block.push("the invoice has no lines".into()); }

    for line in &inv.lines {
        let id = line.po_line.clone().unwrap_or_default();
        let order = data.order_lines.iter().find(|o| o.line == id);
        if buyer.is_none() { buyer = order.map(|o| &*o.buyer).filter(|b| b.contains('@')); }
        if let Some(problem) = order_problem(line, order, inv) { found.block.push(format!("{}: {problem}", line.item)); continue; }
        let Some(order) = order else { continue };
        if order.order_net > 0.0 { expected += line.qty * line.price * order.order_charges / order.order_net; }
        let gone_now = claimed.get(&id).unwrap_or(&0.0) + taken.get(&id).unwrap_or(&0.0);
        tolerated += check_line(line, order, inv, data, gone_now, &mut found);
        *taken.entry(id).or_default() += line.qty;
    }

    if found.block.is_empty() {
        let extra = round((inv.charges - expected) * inv.conversion_rate, 2);
        if extra > s.tolerance_amount { found.dispute.push(format!("tax and charges are {extra} {} above the order's share", s.company_currency)); }
        else if extra > 0.0 { tolerated += extra; }
        tolerated = round(tolerated, 2);
        if tolerated > s.max_tolerated_amount { found.dispute.push(format!("small differences add up to {tolerated} {}, limit {}", s.company_currency, s.max_tolerated_amount)); }
    }
    let status = if !found.block.is_empty() { "block" } else if !found.dispute.is_empty() { "dispute" } else if !found.wait.is_empty() { "wait" } else { "match" };
    if status == "match" { for (line, qty) in taken { *claimed.entry(line).or_default() += qty; } } else { tolerated = 0.0; }
    let reasons = [found.block, found.dispute, found.wait].concat();
    let days = (date(&data.now)? - date(&inv.bill_date)?).num_days();
    let stage = if status != "wait" { 0 } else if days >= s.escalate_after_days { 2 } else if days >= s.chase_after_days { 1 } else { 0 };

    let last = data.earlier.iter().find(|e| e.invoice == inv.name);
    let same = last.is_some_and(|l| l.status == status && if status == "wait" { l.stage >= stage } else { l.reasons == reasons.join("; ") });
    let route = match status {
        "match" if last.is_some_and(|l| l.status == "declined") => "unchanged",
        "match" => if inv.total * inv.conversion_rate >= s.approval_amount { "approve" } else { "post" },
        _ if same => "unchanged",
        "wait" => if stage > 0 { "chase" } else { "quiet" },
        other => other,
    };

    let bill = if inv.bill_no.is_empty() { "without a number" } else { &inv.bill_no };
    let head = format!("{} invoice {bill} ({}), {} {}", inv.supplier_name, inv.name, round(inv.total, 2), inv.currency);
    let ask = match route {
        "chase" if stage == 2 => Some(format!("It has waited {days} days. Please confirm the delivery or cancel the rest of the order.")),
        "chase" => Some("If the goods arrived, please book the receipt. The invoice is matched again every hour.".into()),
        "dispute" => Some("The invoice is on hold. Please agree a credit note with the supplier, or correct the order or receipt.".into()),
        "block" => Some("The invoice is on hold and cannot be matched. Please check it before anything is posted.".into()),
        _ => None,
    };
    let body = match ask { Some(ask) => format!("{head}.\n{}{ask}", reasons.iter().map(|r| format!("- {r}\n")).collect::<String>()), None => head.clone() };
    Ok(json!({
        "invoice": inv.name, "status": status, "stage": stage, "route": route, "reasons": reasons, "tolerated": tolerated, "days": days,
        "to": if route == "chase" && stage == 1 { &s.receiving_email } else { buyer.unwrap_or(&s.finance_email) },
        "subject": format!("{}: {}, {}", if route == "chase" { "Goods not booked in" } else { "Invoice on hold" }, inv.bill_no, inv.supplier_name),
        "head": head, "text": body,
    }))
}

fn run(data: Value) -> Result<Value> {
    let mut data: Input = serde_json::from_value(data)?;
    data.invoices.sort_by_key(|i| format!("{}{}", i.bill_date, i.name));
    let (mut claimed, mut seen) = (HashMap::new(), HashMap::new()); // claimed: quantity taken by invoices matched earlier in this run
    for p in &data.posted { seen.entry((p.supplier.clone(), plain_number(&p.bill_no))).or_insert_with(|| p.name.clone()); }
    let results = data.invoices.iter().map(|inv| decide(inv, &data, &mut claimed, &mut seen)).collect::<Result<Vec<_>>>()?;
    let count = |route: &str| results.iter().filter(|r| r["route"] == route).count();
    let approvals: Vec<&Value> = results.iter().filter(|r| r["route"] == "approve").collect();
    let changes: Vec<&Value> = results.iter().filter(|r| r["route"] != "approve" && r["route"] != "unchanged").collect();
    let ask = if approvals.is_empty() { String::new() } else {
        format!("{} matched invoice(s) at or above {} {}. Order, receipt and price agree. Post them?{}", approvals.len(), data.settings.approval_amount, data.settings.company_currency,
            approvals.iter().map(|r| format!("\n- {}", text(&r["head"]))).collect::<String>())
    };
    let summary = format!("Invoice matching: {} posted, {} sent for approval, {} disputed, {} blocked, {} chased, {} waiting for goods, {} unchanged.",
        count("post"), count("approve"), count("dispute"), count("block"), count("chase"), count("quiet"), count("unchanged"));
    Ok(json!({ "results": results, "approvals": approvals, "changes": changes, "approvalText": ask, "summary": summary }))
}

// Act

fn joined(r: &Value) -> String { r["reasons"].as_array().into_iter().flatten().map(text).collect::<Vec<_>>().join("; ") }

fn update(k: &mut Kit, step: &str, r: &Value, body: Value) -> Result<()> {
    let url = format!("{}/{}", erp(k, "Purchase Invoice"), encode(text(&r["invoice"])));
    k.send(step, "PUT", &url, Req { body: Some(body), auth: AUTH, ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#accounts-payable");
    let (changes, approvals) = (list(&out["changes"], "changes")?, list(&out["approvals"], "approvals")?);
    for r in changes {
        let hold = json!({ "on_hold": 1, "hold_comment": joined(r) });
        let mail = |k: &mut Kit, step: &str| k.gmail(step, text(&r["to"]), text(&r["subject"]), text(&r["text"]));
        match text(&r["route"]) {
            "post" => update(k, "Post invoice", r, json!({ "docstatus": 1 }))?,
            "dispute" => { update(k, "Hold disputed invoice", r, hold)?; mail(k, "Email buyer")?; }
            "block" => { update(k, "Hold blocked invoice", r, hold)?; k.slack("Alert accounts payable", &channel, &format!(":warning: {}", text(&r["text"])))?; }
            "chase" => { mail(k, "Chase the receipt")?; }
            _ => {}
        }
        // After the action, so a failed action is tried again.
        k.sql_write("Save decision", "INSERT INTO ap_match_log (invoice, status, stage, reasons, decided_at) VALUES ($1, $2, $3::int, $4, $5::timestamptz) RETURNING invoice",
            &[r["invoice"].clone(), r["status"].clone(), r["stage"].clone(), json!(joined(r)), input["now"].clone()])?;
    }
    if !changes.is_empty() { k.slack("Post run summary", &channel, text(&out["summary"]))?; }
    if approvals.is_empty() { return Ok(()); }
    if k.approval("Ask finance", &channel, text(&out["approvalText"]))? {
        for r in approvals {
            update(k, "Post approved invoice", r, json!({ "docstatus": 1 }))?;
            k.sql_write("Save approval", "INSERT INTO ap_match_log (invoice, status, stage, reasons, decided_at) VALUES ($1, 'match', 0, 'approved by finance', $2::timestamptz) RETURNING invoice", &[r["invoice"].clone(), input["now"].clone()])?;
        }
    } else {
        let names: Vec<&Value> = approvals.iter().map(|r| &r["invoice"]).collect();
        k.sql_write("Save refusal", "INSERT INTO ap_match_log (invoice, status, stage, reasons, decided_at) SELECT value, 'declined', 0, 'declined by finance', $2::timestamptz FROM json_array_elements_text($1::json) RETURNING invoice", &[json!(names), input["now"].clone()])?;
        let heads: Vec<String> = approvals.iter().map(|r| format!("- {}", text(&r["head"]))).collect();
        k.slack("Confirm refusal", &channel, &format!("Not posted. These stay as drafts for accounts payable:\n{}", heads.join("\n")))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
