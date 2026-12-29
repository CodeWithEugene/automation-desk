//! Rolling 13-week cash forecast from Xero. See ../README.md.
use adesk::chrono::{DateTime, Datelike, Days, Months, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Deserializer};
use std::collections::HashMap;

const WEEKS: i64 = 13;
const XERO: &str = "https://api.xero.com/api.xro/2.0";
const XERO_AUTH: Option<&str> = Some("bearer:XERO_ACCESS_TOKEN");
const FORECAST_COLUMNS: [&str; 6] = ["madeOn", "weekOf", "receipts", "payments", "closing", "closingIfLate"];
const DEFERRAL_COLUMNS: [&str; 7] = ["weekStart", "bill", "contact", "amount", "from", "to", "decision"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    #[serde(deserialize_with = "iso")] week_start: NaiveDate, currency: String, bank: Vec<Account>, receivables: Vec<Receivable>, payables: Vec<Payable>,
    history: Vec<Paid>, plan: Vec<Planned>, terms: Vec<Term>, previous: Option<Previous>, settings: Settings,
}

#[derive(Deserialize)]
struct Account { balance: f64 }

#[derive(Deserialize)]
struct Previous { closing: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receivable { number: String, contact: String, amount: f64, #[serde(deserialize_with = "iso")] due_date: NaiveDate, expected_date: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payable { id: String, number: String, contact: String, amount: f64, due_date: String, planned_date: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Paid { contact: String, days_late: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Planned { name: String, direction: String, amount: f64, first_date: Value, every: String, contact: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Term { contact: String, max_defer_days: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { minimum_cash: f64, doubtful_after_days: i64, slip_days: i64, urgent_weeks: usize, max_error_pct: f64 }

/// Money that moves on a day, counted from the start of the forecast. `bill` is set for real bills.
struct Move<'a> { amount: f64, day: i64, bill: Option<&'a Payable> }
struct Week { week_of: String, receipts: f64, payments: f64, closing: f64 }

fn iso<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<NaiveDate, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) }
fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn number(v: &Value) -> f64 { v.as_f64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0.0) }
fn filled(v: &Value) -> bool { v.as_str().is_some_and(|s| !s.is_empty()) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

/// 1234567.8 becomes 1,234,568.
fn show(n: f64) -> String {
    let n = round(n, 0) as i64;
    let digits = n.abs().to_string();
    let grouped = digits.char_indices().map(|(i, c)| if i > 0 && (digits.len() - i) % 3 == 0 { format!(",{c}") } else { c.to_string() }).collect::<String>();
    if n < 0 { format!("-{grouped}") } else { grouped }
}

// Collect

/// Xero writes dates as /Date(1764547200000+0000)/.
fn xero_date(v: &Value) -> Option<NaiveDate> {
    let rest = v.as_str()?.split("/Date(").nth(1)?;
    let end = rest.char_indices().find(|(i, c)| !(c.is_ascii_digit() || (*i == 0 && *c == '-'))).map_or(rest.len(), |(i, _)| i);
    Some(DateTime::from_timestamp_millis(rest[..end].parse().ok()?)?.date_naive())
}

/// Every page. Xero gives 100 invoices a page.
fn invoices(k: &mut Kit, step: &str, filter: &[(&str, &str)], tenant: &str) -> Result<Vec<Value>> {
    let (mut out, mut page) = (vec![], 1);
    loop {
        let number = page.to_string();
        let query = [filter, &[("order", "InvoiceID"), ("page", &*number)]].concat();
        let r = k.fetch(step, "GET", &format!("{XERO}/Invoices"), Req { headers: &[("xero-tenant-id", tenant)], query: &query, auth: XERO_AUTH, ..Default::default() })?;
        let rows = list(&r["Invoices"], "Invoices")?;
        out.extend(rows.iter().cloned());
        if rows.len() < 100 { return Ok(out); }
        page += 1;
    }
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, id, tenant) = (k.now(), sheet(k), k.setting("XERO_TENANT_ID", "YOUR_XERO_TENANT_ID"));
    let today = now.get(..10).ok_or("no date")?;
    let monday: NaiveDate = today.parse::<NaiveDate>()?;
    let monday = monday - Days::new(monday.weekday().num_days_from_monday().into());
    let (week_start, last_week) = (monday.to_string(), (monday - Days::new(7)).to_string());
    let earlier = k.sheet_rows("Read earlier forecasts", &id, "Forecasts")?;
    let earlier = list(&earlier, "Forecasts")?;
    if earlier.iter().any(|r| r["madeOn"] == *week_start) {
        let channel = k.setting("FINANCE_CHANNEL", "#finance");
        k.slack("Say it exists", &channel, &format!("The cash forecast for the week of {week_start} already exists. Delete its rows in the Forecasts tab to make it again."))?;
        k.stop("The forecast already exists");
    }
    // What last week's run expected to have in the bank by now.
    let previous = earlier.iter().rfind(|r| r["madeOn"] == *last_week && r["weekOf"] == *last_week).map(|r| json!({ "closing": number(&r["closing"]) }));

    let report = k.fetch("Read bank balances", "GET", &format!("{XERO}/Reports/BankSummary"), Req { headers: &[("xero-tenant-id", &*tenant)], query: &[("fromDate", today), ("toDate", today)], auth: XERO_AUTH, ..Default::default() })?;
    let bank: Vec<Value> = list(&report["Reports"][0]["Rows"], "bank report")?.iter().flat_map(|s| s["Rows"].as_array().into_iter().flatten()).filter(|r| r["RowType"] == "Row")
        .map(|r| json!({ "name": r["Cells"][0]["Value"], "balance": r["Cells"].as_array().and_then(|c| c.last()).map_or(0.0, |c| number(&c["Value"])) })).collect();
    let open: Vec<Value> = invoices(k, "Read open invoices and bills", &[("Statuses", "AUTHORISED")], &tenant)?.into_iter().filter(|i| number(&i["AmountDue"]) > 0.0 && filled(&i["DueDate"])).collect();
    let since = monday - Days::new(180);
    let filter = format!("Type==\"ACCREC\" AND DueDate>=DateTime({},{},{})", since.year(), since.month(), since.day());
    let paid = invoices(k, "Read paid invoices", &[("Statuses", "PAID"), ("where", &filter)], &tenant)?;
    let plan = k.sheet_rows("Read planned items", &id, "Plan")?;
    let terms = k.sheet_rows("Read supplier terms", &id, "Suppliers")?;

    let day = |v: &Value| xero_date(v).map(|d| d.to_string());
    let home = |i: &Value| { let rate = number(&i["CurrencyRate"]); round(number(&i["AmountDue"]) / if rate == 0.0 { 1.0 } else { rate }, 2) };
    let receivables: Vec<Value> = open.iter().filter(|i| i["Type"] == "ACCREC")
        .map(|i| json!({ "number": i["InvoiceNumber"], "contact": i["Contact"]["Name"], "amount": home(i), "dueDate": day(&i["DueDate"]), "expectedDate": day(&i["ExpectedPaymentDate"]) })).collect();
    let payables: Vec<Value> = open.iter().filter(|i| i["Type"] == "ACCPAY")
        .map(|i| json!({ "id": i["InvoiceID"], "number": if filled(&i["InvoiceNumber"]) { &i["InvoiceNumber"] } else { &i["InvoiceID"] }, "contact": i["Contact"]["Name"], "amount": home(i),
            "dueDate": day(&i["DueDate"]), "plannedDate": day(&i["PlannedPaymentDate"]) })).collect();
    let history: Vec<Value> = paid.iter().filter_map(|i| Some(json!({ "contact": i["Contact"]["Name"], "daysLate": (xero_date(&i["FullyPaidOnDate"])? - xero_date(&i["DueDate"])?).num_days() }))).collect();
    let plan: Vec<Value> = list(&plan, "Plan")?.iter().filter(|p| filled(&p["name"])).map(|p| json!({ "name": p["name"], "direction": p["direction"], "amount": number(&p["amount"]),
        "firstDate": p["firstDate"], "every": p["every"], "contact": p["contact"].as_str().filter(|c| !c.is_empty()) })).collect();
    let terms: Vec<Value> = list(&terms, "Suppliers")?.iter().filter(|t| filled(&t["contact"])).map(|t| json!({ "contact": t["contact"], "maxDeferDays": number(&t["maxDeferDays"]) as i64 })).collect();
    Ok(json!({ "now": now, "weekStart": week_start, "currency": k.setting("CURRENCY", "USD"), "previous": previous, "bank": bank, "receivables": receivables, "payables": payables, "history": history, "plan": plan, "terms": terms,
        "settings": { "minimumCash": k.setting_json("MINIMUM_CASH", json!(50000))?, "doubtfulAfterDays": k.setting_json("DOUBTFUL_AFTER_DAYS", json!(90))?, "slipDays": k.setting_json("SLIP_DAYS", json!(10))?,
            "urgentWeeks": k.setting_json("URGENT_WEEKS", json!(4))?, "maxErrorPct": k.setting_json("MAX_ERROR_PCT", json!(15))? } }))
}

// Decide. Days are counted from the start of the forecast.

/// Days and months between two payments. None for a single payment.
fn step(every: &str) -> Option<Option<(i64, u32)>> {
    Some(match every { "once" => None, "week" => Some((7, 0)), "2 weeks" => Some((14, 0)), "month" => Some((0, 1)), "quarter" => Some((0, 3)), "year" => Some((0, 12)), _ => return None })
}

/// Median days late, never early. None with fewer than 3 paid invoices.
fn usual_delay<'a>(rows: impl Iterator<Item = &'a Paid>) -> Option<i64> {
    let mut v: Vec<f64> = rows.map(|p| p.days_late).collect();
    if v.len() < 3 { return None; }
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    Some(round(if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 }, 0).max(0.0) as i64)
}

fn occurrences(first: NaiveDate, step: Option<(i64, u32)>, start: NaiveDate) -> Vec<i64> {
    let mut out = vec![];
    for i in 0u32.. {
        let (days, months) = step.unwrap_or((0, 0));
        let day = (first + Months::new(i * months) - start).num_days() + i64::from(i) * days; // the last day when a month is shorter
        if day >= WEEKS * 7 { break; }
        if day >= 0 { out.push(day); }
        if step.is_none() { break; }
    }
    out
}

/// Weekly totals and the running balance. `slip` makes receipts later, `moved` gives bills a new pay day.
fn project(opening: f64, start: NaiveDate, receipts: &[Move], payments: &[Move], slip: i64, moved: &HashMap<&str, i64>) -> Vec<Week> {
    let mut closing = opening;
    (0..WEEKS).map(|w| {
        let came = round(receipts.iter().filter(|r| (r.day + slip).div_euclid(7) == w).fold(0.0, |s, r| s + r.amount), 2);
        let pay_day = |p: &Move| p.bill.and_then(|b| moved.get(b.id.as_str()).copied()).unwrap_or(p.day);
        let went = round(payments.iter().filter(|p| pay_day(p).div_euclid(7) == w).fold(0.0, |s, p| s + p.amount), 2);
        closing = round(closing + came - went, 2);
        Week { week_of: (start + Days::new(w as u64 * 7)).to_string(), receipts: came, payments: went, closing }
    }).collect()
}

/// Position of the lowest balance, the earliest one on a tie.
fn lowest(weeks: &[Week]) -> usize { (0..weeks.len()).reduce(|best, i| if weeks[i].closing < weeks[best].closing { i } else { best }).unwrap_or(0) }

fn check(bank: &[Account], plan: &[Planned]) -> Vec<String> {
    let mut problems = vec![];
    if bank.is_empty() { problems.push("Xero returned no bank balances".to_string()); }
    for p in plan {
        if step(&p.every).is_none() { problems.push(format!("{}: \"{}\" is not a known interval", p.name, p.every)); }
        if p.amount <= 0.0 { problems.push(format!("{}: the amount must be above 0", p.name)); }
        if text(&p.first_date).len() != 10 || text(&p.first_date).parse::<NaiveDate>().is_err() { problems.push(format!("{}: the first date must look like 2026-01-31", p.name)); }
        if !["in", "out"].contains(&p.direction.as_str()) { problems.push(format!("{}: the direction must be in or out", p.name)); }
    }
    problems
}

fn run(data: Value) -> Result<Value> {
    let Input { week_start: start, currency, bank, receivables, payables, history, plan, terms, previous, settings: cfg } = serde_json::from_value(data)?;
    let floor = cfg.minimum_cash;
    let problems = check(&bank, &plan);
    if !problems.is_empty() {
        let listed = problems.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n");
        return Ok(json!({ "status": "blocked", "weekStart": start.to_string(), "problems": problems, "weeks": [], "chase": [], "deferrals": [], "message": format!("The cash forecast for the week of {start} was not made.\n{listed}") }));
    }
    let offset = |d: &str| -> Result<i64> { Ok((d.parse::<NaiveDate>()? - start).num_days()) };
    let date = |n: i64| (start + Days::new(n as u64)).to_string();

    // Customers pay when they usually pay, not when the invoice says.
    let (mut receipts, mut doubtful, mut overdue) = (vec![], vec![], vec![]);
    for r in &receivables {
        let due = (r.due_date - start).num_days();
        if due < 0 { overdue.push((r, -due)); }
        if -due > cfg.doubtful_after_days { doubtful.push(r.amount); continue; }
        let usual = due + usual_delay(history.iter().filter(|h| h.contact == r.contact)).or_else(|| usual_delay(history.iter())).unwrap_or(0);
        let promised = r.expected_date.as_deref().map(offset).transpose()?.filter(|d| *d >= 0);
        receipts.push(Move { amount: r.amount, day: promised.unwrap_or(if usual >= 0 { usual } else { 7 }), bill: None });
    }
    let mut payments = vec![];
    for b in &payables { payments.push(Move { amount: b.amount, day: offset(b.planned_date.as_ref().unwrap_or(&b.due_date))?.max(0), bill: Some(b) }); }
    for p in &plan {
        for day in occurrences(text(&p.first_date).parse()?, step(&p.every).flatten(), start) {
            // When the real bill has arrived, the planned one would count twice.
            let billed = || payments.iter().any(|m| m.bill.is_some_and(|b| Some(&b.contact) == p.contact.as_ref()) && (m.day - day).abs() <= 10);
            if p.direction == "in" { receipts.push(Move { amount: p.amount, day, bill: None }); }
            else if !billed() { payments.push(Move { amount: p.amount, day, bill: None }); }
        }
    }

    let opening = round(bank.iter().fold(0.0, |s, b| s + b.balance), 2);
    let mut moved = HashMap::new();
    let base = project(opening, start, &receipts, &payments, 0, &moved);
    let stressed = project(opening, start, &receipts, &payments, cfg.slip_days, &moved);
    let low_week = lowest(&base);
    let (low, late) = (&base[low_week], &stressed[lowest(&stressed)]);
    let breach = base.iter().position(|w| w.closing < floor);
    let error = previous.filter(|p| p.closing > 0.0).map(|p| round((opening / p.closing - 1.0) * 100.0, 1));
    let unreliable = error.is_some_and(|e| e.abs() > cfg.max_error_pct);
    let status = match breach {
        Some(w) => if w < cfg.urgent_weeks { "urgent" } else { "act" },
        None => if late.closing < floor || unreliable { "watch" } else { "ok" },
    };

    // Move bills past the low week, largest first, and never later than the supplier accepts.
    let (mut deferrals, mut asked, target) = (vec![], vec![], (low_week as i64 + 1) * 7);
    let mut gap = if breach.is_some() { floor - low.closing } else { 0.0 };
    let mut movable: Vec<(&Payable, i64)> = payments.iter().filter_map(|m| Some((m.bill?, m.day)))
        .filter(|(b, day)| *day < target && terms.iter().find(|t| t.contact == b.contact).is_some_and(|t| day + t.max_defer_days >= target)).collect();
    movable.sort_by(|(a, _), (b, _)| b.amount.total_cmp(&a.amount).then(a.number.cmp(&b.number)));
    for (b, day) in movable {
        if gap <= 0.0 { break; }
        moved.insert(b.id.as_str(), target);
        gap -= b.amount;
        asked.push(format!("- {}, {}: {currency} {}, from {} to {}", b.number, b.contact, show(b.amount), date(day), date(target)));
        deferrals.push(json!({ "id": b.id, "number": b.number, "contact": b.contact, "amount": b.amount, "from": date(day), "to": date(target) }));
    }
    let after = project(opening, start, &receipts, &payments, 0, &moved);
    let low_after = after[lowest(&after)].closing;
    overdue.sort_by(|(a, _), (b, _)| b.amount.total_cmp(&a.amount).then(a.number.cmp(&b.number)));
    overdue.truncate(10);
    let doubtful_total = doubtful.iter().fold(0.0, |s, a| s + a);

    let mut message = vec![format!("13-week cash forecast from {start}, in {currency}"),
        format!("Cash today: {}. Lowest: {} in the week of {}. If customers pay {} days later: {} in the week of {}. Floor: {}.", show(opening), show(low.closing), low.week_of, cfg.slip_days, show(late.closing), late.week_of, show(floor))];
    if let Some(w) = breach { message.push(format!("Cash falls below the floor in the week of {}. The gap at the lowest point is {}.", base[w].week_of, show(floor - low.closing))); }
    if let Some(e) = error { message.push(format!("Cash today is {e:.1}% away from last week's forecast{}.", if unreliable { format!(", above the {}% limit. Find out what was missed", cfg.max_error_pct) } else { String::new() })); }
    if !doubtful.is_empty() { message.push(format!("Not counted: {} invoice(s) worth {}, more than {} days overdue.", doubtful.len(), show(doubtful_total), cfg.doubtful_after_days)); }
    let mut table = vec!["Week of | In | Out | Closing | Closing if late".to_string()];
    table.extend(base.iter().zip(&stressed).map(|(w, s)| [w.week_of.clone(), show(w.receipts), show(w.payments), show(w.closing), show(s.closing)].join(" | ")));
    let weeks: Vec<Value> = base.iter().zip(&stressed).map(|(w, s)| json!({ "madeOn": start.to_string(), "weekOf": w.week_of, "receipts": w.receipts, "payments": w.payments, "closing": w.closing, "closingIfLate": s.closing })).collect();
    let chase: Vec<Value> = overdue.iter().map(|(r, days)| json!({ "number": r.number, "contact": r.contact, "amount": r.amount, "daysOverdue": days })).collect();
    let chased: Vec<String> = overdue.iter().map(|(r, days)| format!("- {}, {}: {currency} {}, {days} days overdue", r.number, r.contact, show(r.amount))).collect();
    Ok(json!({ "status": status, "weekStart": start.to_string(), "problems": [], "opening": opening, "lowest": low.closing, "lowestWeek": low.week_of, "lowestIfLate": late.closing, "errorPct": error,
        "doubtfulTotal": round(doubtful_total, 2), "weeks": weeks, "chase": chase, "deferrals": deferrals, "lowAfter": low_after, "message": message.join("\n"), "table": table.join("\n"),
        "chaseText": format!("Overdue invoices to chase this week, largest first:\n{}", chased.join("\n")),
        "askText": format!("Move these supplier payments to protect cash?\n{}\nThe lowest balance would go from {} to {} (floor {}). Agree the new dates with the suppliers first.", asked.join("\n"), show(low.closing), show(low_after), show(floor)) }))
}

// Act

fn open_issue(k: &mut Kit, step: &str, summary: &str, text: &str) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": text } });
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn move_bills(k: &mut Kit, out: &Value, channel: &str) -> Result<()> {
    let yes = k.approval("Ask to move payments", channel, text(&out["askText"]))?;
    let (id, tenant, bills) = (sheet(k), k.setting("XERO_TENANT_ID", "YOUR_XERO_TENANT_ID"), list(&out["deferrals"], "deferrals")?);
    let rows: Vec<Value> = bills.iter().map(|d| json!({ "weekStart": out["weekStart"], "bill": d["number"], "contact": d["contact"], "amount": d["amount"], "from": d["from"], "to": d["to"], "decision": if yes { "moved" } else { "kept" } })).collect();
    k.sheet_append("Log each decision", &id, "Deferrals", &DEFERRAL_COLUMNS, &rows)?;
    for d in bills.iter().filter(|_| yes) {
        let body = json!({ "InvoiceID": d["id"], "PlannedPaymentDate": d["to"] });
        k.send("Set planned payment date", "POST", &format!("{XERO}/Invoices/{}", text(&d["id"])), Req { headers: &[("xero-tenant-id", &*tenant)], body: Some(body), auth: XERO_AUTH, ..Default::default() })?;
    }
    Ok(())
}

fn act(k: &mut Kit, _input: &Value, out: &Value) -> Result<()> {
    let (finance, management) = (k.setting("FINANCE_CHANNEL", "#finance"), k.setting("MANAGEMENT_CHANNEL", "#management"));
    let any = |key: &str| out[key].as_array().is_some_and(|l| !l.is_empty());
    let (status, message, table, week) = (text(&out["status"]), text(&out["message"]), text(&out["table"]), text(&out["weekStart"]));
    if status == "blocked" {
        k.slack("Explain the gap", &finance, &format!(":warning: {message}"))?;
        return open_issue(k, "Open data task", &format!("Fix cash forecast data, week of {week}"), message);
    }
    // A live run stops at the question, so it comes first here. The rerun with the answer then does the rest once.
    if any("deferrals") { move_bills(k, out, &management)?; }
    match status {
        "ok" => { k.slack("Post weekly note", &finance, message)?; }
        "watch" => { k.slack("Post watch note", &finance, &format!(":eyes: Little room if payments slip or the forecast is off.\n{message}\n\n{table}"))?; }
        _ => {
            if status == "urgent" {
                let (to, weeks) = (k.setting("DIRECTORS_EMAIL", "directors@example.com"), k.setting_json("URGENT_WEEKS", json!(4))?);
                k.gmail("Email directors", &to, &format!("Cash falls below the floor within {weeks} weeks"), &format!("{message}\n\n{table}"))?;
                open_issue(k, "Open cash meeting task", &format!("Hold a cash meeting this week, low point {}", text(&out["lowestWeek"])), message)?;
            }
            k.slack("Warn management", &management, &format!(":rotating_light: {message}\n\n{table}"))?;
        }
    }
    if status != "ok" && any("chase") {
        let to = k.setting("COLLECTIONS_EMAIL", "collections@example.com");
        k.gmail("Send chase list", &to, &format!("Invoices to chase, week of {week}"), text(&out["chaseText"]))?;
    }
    let id = sheet(k);
    k.sheet_append("Save the forecast", &id, "Forecasts", &FORECAST_COLUMNS, list(&out["weeks"], "weeks")?)?; // last, so a failed run is repeated
    Ok(())
}

adesk::automation!(build_input, run, act);
