//! Chase overdue Xero invoices, one message per customer. See ../README.md.
use adesk::chrono::{DateTime, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const XERO: &str = "https://api.xero.com/api.xro/2.0";
const AUTH: Option<&str> = Some("bearer:XERO_ACCESS_TOKEN");
const LOG_COLUMNS: [&str; 9] = ["contactId", "name", "currency", "stage", "status", "route", "overdue", "sentOn", "reason"];

#[derive(Deserialize)]
struct Input { today: String, settings: Settings, invoices: Vec<Invoice>, credits: Vec<Credit>, contacts: Vec<Contact>, rules: Vec<Rule>, disputes: Vec<Dispute>, log: Vec<Entry> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    stage_days: Vec<i64>, min_days_between: i64, promise_grace_days: i64, cheque_grace_days: i64, dispute_days: i64,
    min_amount: f64, credit_block_pct: f64, interest_currency: String, base_rate_pct: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invoice { id: String, number: String, contact_id: String, contact: String, currency: String, due: String, amount_due: f64, expected: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credit { contact_id: String, currency: String, amount: f64 }

#[derive(Deserialize)]
struct Contact { id: String, email: String }

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Rule { contact_id: String, segment: String, owner_email: String, pay_method: String, hold: String, hold_until: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dispute { number: String, reason: String, opened_on: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry { contact_id: String, currency: String, stage: i64, status: String, sent_on: String }

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    contact_id: String, name: String, email: String, owner_email: String, currency: String, overdue: f64, days: i64, invoice_id: String, invoice_ids: Vec<String>,
    route: String, stage: i64, status: String, reason: String, subject: String, text: String,
}

#[derive(Serialize, Deserialize)]
struct Final { #[serde(flatten)] action: Action, charges: Option<f64> }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Waiting { contact_id: String, name: String, currency: String, reason: String }

enum Verdict { Wait(Waiting), Act(Action), Final(Final) }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn text(v: &Value) -> &str { v.as_str().unwrap_or("") }

// Collect

fn read(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)], item: Option<usize>) -> Result<Value> {
    let tenant = k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID");
    k.fetch(step, "GET", &format!("{XERO}/{path}"), Req { headers: &[("xero-tenant-id", &tenant)], query, auth: AUTH, item, ..Default::default() })
}

fn page(k: &mut Kit, step: &str, path: &str, filter: &str, extra: &[(&str, &str)]) -> Result<Vec<Value>> {
    let mut query = vec![("where", filter)];
    query.extend(extra);
    query.extend([("page", "1"), ("pageSize", "1000")]);
    let reply = read(k, step, path, &query, None)?;
    let rows = list(&reply[path], path)?;
    if rows.len() >= 1000 { return Err(format!("{step} is cut off at 1000 rows").into()); }
    Ok(rows.clone())
}

/// Xero writes some dates only as /Date(1773100800000+0000)/.
fn ms_day(v: &Value) -> Option<String> {
    let digits: String = v.as_str()?.strip_prefix("/Date(")?.chars().enumerate().take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && *c == '-')).map(|(_, c)| c).collect();
    Some(DateTime::from_timestamp_millis(digits.parse().ok()?)?.date_naive().to_string())
}

fn sheet_list(k: &mut Kit, step: &str, tab: &str, field: &str) -> Result<Vec<Value>> {
    let id = sheet(k);
    let rows = k.sheet_rows(step, &id, tab)?;
    Ok(list(&rows, tab)?.iter().filter(|r| !text(&r[field]).is_empty()).cloned().collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let today = now.get(..10).ok_or("no date")?.to_string();
    let parts: Vec<String> = today.split('-').map(|p| p.trim_start_matches('0').to_string()).collect();
    let filter = format!("Type==\"ACCREC\" AND AmountDue>0 AND DueDate<DateTime({})", parts.join(","));
    let invoices: Vec<Value> = page(k, "Read overdue invoices", "Invoices", &filter, &[("Statuses", "AUTHORISED"), ("order", "DueDate ASC")])?.iter().map(|i| json!({
        "id": i["InvoiceID"], "number": i["InvoiceNumber"], "contactId": i["Contact"]["ContactID"], "contact": i["Contact"]["Name"], "currency": i["CurrencyCode"],
        "due": text(&i["DueDateString"]).get(..10), "amountDue": i["AmountDue"], "expected": ms_day(&i["ExpectedPaymentDate"]) })).collect();
    let mut credits = vec![];
    for (step, path, kind) in [("Read credit notes", "CreditNotes", "ACCRECCREDIT"), ("Read overpayments", "Overpayments", "RECEIVE-OVERPAYMENT"), ("Read prepayments", "Prepayments", "RECEIVE-PREPAYMENT")] {
        let rows = page(k, step, path, &format!("Type==\"{kind}\" AND Status==\"AUTHORISED\""), &[])?;
        credits.extend(rows.iter().filter(|c| c["RemainingCredit"].as_f64() > Some(0.0)).map(|c| json!({ "contactId": c["Contact"]["ContactID"], "currency": c["CurrencyCode"], "amount": c["RemainingCredit"] })));
    }
    let rules: Vec<Value> = sheet_list(k, "Read customer rules", "Customers", "contactId")?.iter().map(|r| json!({ "contactId": r["contactId"], "segment": text(&r["segment"]),
        "ownerEmail": text(&r["ownerEmail"]), "payMethod": text(&r["payMethod"]), "hold": text(&r["hold"]), "holdUntil": text(&r["holdUntil"]) })).collect();
    let disputes: Vec<Value> = sheet_list(k, "Read disputes", "Disputes", "number")?.iter().map(|r| json!({ "number": r["number"], "reason": text(&r["reason"]), "openedOn": r["openedOn"] })).collect();
    let log: Vec<Value> = sheet_list(k, "Read contact log", "Contact log", "contactId")?.iter().map(|r| json!({ "contactId": r["contactId"], "currency": r["currency"],
        "stage": r["stage"].as_i64().or_else(|| text(&r["stage"]).parse().ok()), "status": r["status"], "sentOn": r["sentOn"] })).collect();
    if invoices.is_empty() { k.stop("Nothing is overdue"); }
    let mut ids: Vec<&str> = vec![];
    for i in &invoices { if !ids.contains(&text(&i["contactId"])) { ids.push(text(&i["contactId"])); } }
    let reply = read(k, "Read customer emails", "Contacts", &[("IDs", &ids.join(","))], None)?;
    let contacts: Vec<Value> = list(&reply["Contacts"], "Contacts")?.iter().map(|c| json!({ "id": c["ContactID"], "email": text(&c["EmailAddress"]) })).collect();
    Ok(json!({ "now": now, "today": today, "invoices": invoices, "credits": credits, "rules": rules, "disputes": disputes, "log": log, "contacts": contacts, "settings": {
        "stageDays": k.setting_json("STAGE_DAYS", json!([3, 14, 30, 45]))?, "minDaysBetween": k.setting_json("MIN_DAYS_BETWEEN", json!(7))?, "promiseGraceDays": k.setting_json("PROMISE_GRACE_DAYS", json!(2))?,
        "chequeGraceDays": k.setting_json("CHEQUE_GRACE_DAYS", json!(5))?, "disputeDays": k.setting_json("DISPUTE_DAYS", json!(14))?, "minAmount": k.setting_json("MIN_AMOUNT", json!(25))?,
        "creditBlockPct": k.setting_json("CREDIT_BLOCK_PCT", json!(10))?, "interestCurrency": k.setting("INTEREST_CURRENCY", "GBP"), "baseRatePct": k.setting_json("BASE_RATE_PCT", json!(3.75))? } }))
}

// Decide

fn days_between(a: &str, b: &str) -> Result<i64> {
    let day = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d");
    Ok((day(b)? - day(a)?).num_days())
}

fn money(currency: &str, n: f64) -> String {
    let fixed = format!("{n:.2}");
    let (whole, cents) = fixed.split_once('.').unwrap_or((&fixed, "00"));
    let grouped: String = whole.chars().enumerate().flat_map(|(i, c)| (i > 0 && (whole.len() - i).is_multiple_of(3)).then_some(',').into_iter().chain([c])).collect();
    format!("{currency} {grouped}.{cents}")
}

/// UK statutory interest at 8 points over base rate, plus the fixed sum for each invoice.
fn late_charges(invoices: &[&Invoice], today: &str, base_rate: f64) -> Result<f64> {
    let mut sum = 0.0;
    for i in invoices {
        let interest = round(i.amount_due * (8.0 + base_rate) * days_between(&i.due, today)? as f64 / 36500.0, 2);
        sum += interest + if i.amount_due < 1000.0 { 40.0 } else if i.amount_due < 10000.0 { 70.0 } else { 100.0 };
    }
    Ok(round(sum, 2))
}

fn judge(invoices: &[&Invoice], data: &Input) -> Result<Verdict> {
    let (today, s, first) = (data.today.as_str(), &data.settings, invoices[0]);
    let (name, currency) = (&first.contact, &first.currency);
    let none = Rule::default();
    let rule = data.rules.iter().find(|r| r.contact_id == first.contact_id).unwrap_or(&none);
    let promised_later = |i: &Invoice| i.expected.as_ref().is_some_and(|e| *e > i.due);
    let (mut disputed, mut promised, mut chase) = (0, 0, vec![]);
    for &i in invoices {
        if data.disputes.iter().any(|d| d.number == i.number) { disputed += 1; }
        else if promised_later(i) && days_between(i.expected.as_deref().unwrap_or(today), today)? <= s.promise_grace_days { promised += 1; }
        else { chase.push(i); }
    }
    let wait = |reason: String| Ok(Verdict::Wait(Waiting { contact_id: first.contact_id.clone(), name: name.clone(), currency: currency.clone(), reason }));
    let Some(oldest) = chase.first() else { return wait(format!("{disputed} disputed and {promised} promised, nothing left to chase")) };

    let overdue = round(chase.iter().map(|i| i.amount_due).sum(), 2);
    let days = days_between(&oldest.due, today)?;
    let broken = chase.iter().any(|i| promised_later(i));
    let counted = days - if rule.pay_method == "cheque" { s.cheque_grace_days } else { 0 };
    let mut earned = s.stage_days.iter().filter(|d| counted >= **d).count() as i64;
    if broken && earned > 0 { earned = 4.min(earned + 1); }
    // Contacts before the oldest open invoice fell due belong to an earlier, settled debt.
    let history: Vec<&Entry> = data.log.iter().filter(|r| r.contact_id == first.contact_id && r.currency == *currency && r.sent_on >= oldest.due).collect();
    let last_on = history.iter().map(|r| r.sent_on.as_str()).max().unwrap_or("");
    let last_stage = history.iter().filter(|r| r.status == "sent").map(|r| r.stage).max().unwrap_or(0);
    let stage = earned.min(last_stage + 1);

    if !rule.hold.is_empty() && (rule.hold_until.is_empty() || rule.hold_until.as_str() >= today) { return wait(format!("on hold: {}", rule.hold)); }
    if overdue < s.min_amount { return wait(format!("{} is below the minimum", money(currency, overdue))); }
    if stage == 0 { return wait(format!("{days} days late, inside the grace period")); }
    if !last_on.is_empty() && days_between(last_on, today)? < s.min_days_between { return wait(format!("last contact was on {last_on}")); }

    let credit = round(data.credits.iter().filter(|c| c.contact_id == first.contact_id && c.currency == *currency).map(|c| c.amount).sum(), 2);
    let email = data.contacts.iter().find(|c| c.id == first.contact_id).map_or("", |c| c.email.as_str());
    let mut lines = vec![];
    for i in &chase { lines.push(format!("- {}, due {}, {} days late: {}", i.number, i.due, days_between(&i.due, today)?, money(currency, i.amount_due))); }
    let (lines, amount) = (lines.join("\n"), money(currency, overdue));
    let action = |route: &str, at: i64, status: &str, reason: String, subject: String, text: String| Action {
        contact_id: first.contact_id.clone(), name: name.clone(), email: email.into(), owner_email: rule.owner_email.clone(), currency: currency.clone(), overdue, days,
        invoice_id: oldest.id.clone(), invoice_ids: chase.iter().map(|i| i.id.clone()).collect(), route: route.into(), stage: at, status: status.into(), reason, subject, text };
    let task = |route: &str, at: i64, status: &str, subject: String, why: &str| {
        Ok(Verdict::Act(action(route, at, status, why.into(), subject, format!("{name} owes {amount}, oldest {days} days late. {why}\n{lines}"))))
    };

    if credit > 0.0 && credit * 100.0 >= overdue * s.credit_block_pct {
        return task("ledger", last_stage, "internal", String::new(), &format!("{} of credit is not allocated. Allocate it before anyone writes to the customer.", money(currency, credit)));
    }
    if email.is_empty() { return task("ledger", last_stage, "internal", String::new(), "Xero has no email address for this customer. Add one so that reminders can go out."); }
    if last_stage == 4 { return task("call", stage, "sent", String::new(), "The final notice has run out. Decide with the controller whether to start formal recovery."); }
    if rule.segment == "key" && stage >= 2 && !rule.owner_email.is_empty() {
        return task("owner", stage, "sent", format!("Key account {name} owes {amount}"), &format!("This is a key account, so nothing was sent to the customer. Please speak to them (step {stage} of 4)."));
    }
    if stage == 3 {
        return task("call", stage, "sent", String::new(), if broken { "A promised payment date has passed. Call the customer and agree a new date." } else { "Two reminders had no effect. Call the customer and agree a date." });
    }

    let (title, opening) = match stage {
        1 => ("Payment reminder", "Our records show that the invoices below are past their due date. If your payment is on its way, please ignore this message.".to_string()),
        2 => ("Second reminder", format!("We wrote to you on {last_on} and the invoices below are still open.{} Please pay them this week, or reply with the date on which you will pay.",
            if broken { " The payment date we had noted has also passed." } else { "" })),
        _ => ("Final notice", "This is our final notice before we consider formal recovery. Please pay the invoices below within 7 days, or reply today if something is wrong.".to_string()),
    };
    let charges = if stage == 4 && *currency == s.interest_currency { Some(late_charges(&chase, today, s.base_rate_pct)?) } else { None };
    let mut text = vec![format!("Hello {name},"), String::new(), opening, String::new(), lines.clone(), String::new(), format!("Total overdue: {amount}")];
    if credit > 0.0 { text.push(format!("You also have {} of credit with us. Tell us if we should set it against these invoices.", money(currency, credit))); }
    if disputed + promised > 0 { text.push(format!("We left out {} invoice(s) that are in dispute or have an agreed payment date.", disputed + promised)); }
    if let Some(c) = charges { text.push(format!("UK law on late commercial payments lets us claim interest and fixed costs. Today that would be {}. It is not included above.", money(currency, c))); }
    let reason = if broken { "Broken promise".to_string() } else { format!("{days} days late") };
    let action = action(if stage == 4 { "final" } else { "email" }, stage, "sent", reason, format!("{title}: {amount} overdue"), text.join("\n"));
    Ok(if stage == 4 { Verdict::Final(Final { action, charges }) } else { Verdict::Act(action) })
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let today = &data.today;
    let mut ordered: Vec<&Invoice> = data.invoices.iter().filter(|i| i.due < *today && i.amount_due > 0.0).collect();
    ordered.sort_by_key(|i| format!("{}{}", i.due, i.number));
    let mut accounts: Vec<Vec<&Invoice>> = vec![];
    for &i in &ordered {
        match accounts.iter_mut().find(|a| a[0].contact_id == i.contact_id && a[0].currency == i.currency) { Some(a) => a.push(i), None => accounts.push(vec![i]) }
    }
    let (mut actions, mut finals, mut waiting) = (vec![], vec![], vec![]);
    for a in &accounts {
        match judge(a, &data)? { Verdict::Wait(w) => waiting.push(w), Verdict::Act(x) => actions.push(x), Verdict::Final(f) => finals.push(f) }
    }
    let count = |route: &str| actions.iter().filter(|a: &&Action| a.route == route).count();
    // Invoices older than this in dispute are a problem of ours, not of the customer.
    let mut stale = vec![];
    for d in data.disputes.iter().filter(|d| ordered.iter().any(|i| i.number == d.number)) {
        let age = days_between(&d.opened_on, today)?;
        if age > data.settings.dispute_days { stale.push(format!("{} ({age} days): {}", d.number, d.reason)); }
    }
    let mut ask = vec![];
    if !finals.is_empty() {
        ask.push(format!("Send {} final notice(s)?", finals.len()));
        ask.extend(finals.iter().map(|Final { action: f, charges }| format!("- {}: {}, oldest {} days late{}", f.name, money(&f.currency, f.overdue), f.days,
            charges.map(|c| format!(", claimable charges {}", money(&f.currency, c))).unwrap_or_default())));
        ask.push("Balances are read again before anything is sent.".into());
    }
    let mut summary = vec![format!("Overdue run for {today}: {} account(s). {} reminder(s), {} call(s), {} for account owners, {} ledger fix(es), {} final notice(s) to approve, {} left alone.",
        accounts.len(), count("email"), count("call"), count("owner"), count("ledger"), finals.len(), waiting.len())];
    summary.extend(waiting.iter().map(|w| format!("- {} ({}): {}", w.name, w.currency, w.reason)));
    if !stale.is_empty() { summary.push("Disputes open too long:".into()); }
    summary.extend(stale.iter().map(|d| format!("- {d}")));
    Ok(json!({ "actions": actions, "finals": finals, "waiting": waiting, "staleDisputes": stale, "approvalText": ask.join("\n"), "summary": summary.join("\n") }))
}

// Act

fn note(k: &mut Kit, step: &str, invoice: &str, details: &str) -> Result<()> {
    let tenant = k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID");
    let body = json!({ "HistoryRecords": [{ "Details": details }] });
    k.send(step, "PUT", &format!("{XERO}/Invoices/{invoice}/History"), Req { headers: &[("xero-tenant-id", &tenant)], body: Some(body), auth: AUTH, ..Default::default() })?;
    Ok(())
}

fn log_contact(k: &mut Kit, step: &str, today: &str, a: &Action) -> Result<()> {
    let mut row = serde_json::to_value(a)?;
    row["sentOn"] = json!(today);
    let id = sheet(k);
    k.sheet_append(step, &id, "Contact log", &LOG_COLUMNS, &[row])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (channel, today) = (k.setting("SLACK_CHANNEL", "#receivables"), text(&input["today"]));
    k.slack("Post run summary", &channel, text(&out["summary"]))?;
    let actions: Vec<Action> = serde_json::from_value(out["actions"].clone())?;
    let mut position = 0;
    for a in &actions {
        match a.route.as_str() {
            "email" => {
                let reply = read(k, "Get payment link", &format!("Invoices/{}/OnlineInvoice", a.invoice_id), &[], Some(position))?;
                position += 1;
                let link = reply["OnlineInvoices"][0]["OnlineInvoiceUrl"].as_str().ok_or("no payment link")?;
                k.gmail("Send reminder", &a.email, &a.subject, &format!("{}\n\nPay the oldest invoice online: {link}", a.text))?;
                note(k, "Note reminder in Xero", &a.invoice_id, &format!("Reminder {} emailed to {}", a.stage, a.email))?;
            }
            "call" => { k.slack("Post call task", &channel, &format!(":telephone_receiver: {}", a.text))?; }
            "owner" => { k.gmail("Email account owner", &a.owner_email, &a.subject, &a.text)?; }
            _ => { k.slack("Post ledger task", &channel, &format!(":ledger: {}", a.text))?; }
        }
        log_contact(k, "Log contact", today, a)?; // last, so a failed message is tried again
    }

    let finals: Vec<Final> = serde_json::from_value(out["finals"].clone())?;
    let finals: Vec<Action> = finals.into_iter().map(|f| f.action).collect();
    if finals.is_empty() { return Ok(()); }
    let names = |rows: &[&Action]| rows.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
    if !k.approval("Ask the controller", &channel, text(&out["approvalText"]))? {
        for f in &finals { log_contact(k, "Log refusal", today, &Action { stage: 3, status: "declined".into(), reason: "Not approved in Slack".into(), ..f.clone() })?; }
        k.slack("Hand back to receivables", &channel, &format!("Final notices were not approved for {}. Agree the next step with the controller. The question returns after {} days.",
            names(&finals.iter().collect::<Vec<_>>()), input["settings"]["minDaysBetween"]))?;
        return Ok(());
    }
    let ids = finals.iter().flat_map(|f| f.invoice_ids.iter().map(String::as_str)).collect::<Vec<_>>().join(",");
    let fresh = read(k, "Read balances again", "Invoices", &[("IDs", &ids), ("page", "1"), ("pageSize", "1000")], None)?;
    let cents = |n: f64| round(n * 100.0, 0) as i64;
    let balance: HashMap<&str, i64> = list(&fresh["Invoices"], "Invoices")?.iter().filter(|i| i["Status"] == "AUTHORISED").map(|i| (text(&i["InvoiceID"]), cents(i["AmountDue"].as_f64().unwrap_or(0.0)))).collect();
    let (same, changed): (Vec<&Action>, Vec<&Action>) = finals.iter().partition(|f| f.invoice_ids.iter().map(|i| balance.get(i.as_str()).unwrap_or(&0)).sum::<i64>() == cents(f.overdue));
    for f in same {
        k.gmail("Send final notice", &f.email, &f.subject, &f.text)?;
        note(k, "Note final notice in Xero", &f.invoice_id, &format!("Final notice emailed to {}", f.email))?;
        log_contact(k, "Log final notice", today, &Action { reason: "Approved in Slack".into(), ..f.clone() })?;
    }
    if !changed.is_empty() { k.slack("Report stopped notices", &channel, &format!("No final notice went to {}. The balance changed after the question was asked.", names(&changed)))?; }
    Ok(())
}

adesk::automation!(build_input, run, act);
