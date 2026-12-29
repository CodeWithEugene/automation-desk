//! Watch sales by state against each state's economic nexus threshold. See ../README.md.
use adesk::chrono::{Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use std::collections::{BTreeSet, HashMap};

const STATUS_COLUMNS: [&str; 7] = ["runAt", "state", "status", "window", "sales", "orders", "percent"];
const RUN_COLUMNS: [&str; 2] = ["runAt", "result"];
const QUERY: &str = "query($q: String!) { shopifyqlQuery(query: $q) { tableData { columns { name } rows } parseErrors } }";

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn channel(k: &Kit) -> String { k.setting("SLACK_CHANNEL", "#finance") }
/// Whole numbers stay whole, as they do in JSON from JavaScript.
fn value(n: f64) -> Value { if n.fract() == 0.0 { json!(n as i64) } else { json!(n) } }
fn f(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }

fn number(v: &Value) -> Value {
    value(v.as_f64().or_else(|| s(v).trim().parse().ok()).filter(|n: &f64| n.is_finite()).unwrap_or(0.0))
}
fn yes(v: &Value) -> bool { *v == true || s(v).eq_ignore_ascii_case("true") }
fn first7(v: &Value) -> String { s(v).chars().take(7).collect() }

// Collect

fn rows(k: &mut Kit, step: &str, tab: &str) -> Result<Vec<Value>> {
    let id = sheet(k);
    Ok(list(&k.sheet_rows(step, &id, tab)?).into_iter().filter(|r| !s(&r["state"]).is_empty()).collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let year: i32 = now.get(..4).ok_or("no year")?.parse()?;
    let first = NaiveDate::from_ymd_opt(year, now.get(5..7).ok_or("no month")?.parse()?, 1).ok_or("bad date")?;
    let (since, until) = (format!("{}-01-01", year - 1), (first - Days::new(1)).to_string());
    let rule_rows = rows(k, "Read state rules", "Rules")?;
    let registrations = rows(k, "Read registrations", "Registrations")?;
    let other = rows(k, "Read other channels", "Other sales")?;
    let latest_rows = rows(k, "Read last status", "Status")?;

    let ql = format!("FROM sales SHOW gross_sales, net_sales, taxes, orders WHERE shipping_country = 'United States' GROUP BY month, shipping_region SINCE {since} UNTIL {until} ORDER BY month LIMIT 5000");
    let url = format!("https://{}.myshopify.com/admin/api/2026-10/graphql.json", k.setting("SHOPIFY_SHOP", "example-shop"));
    let answer = k.fetch("Query Shopify sales", "POST", &url, Req { body: Some(json!({ "query": QUERY, "variables": { "q": ql } })), auth: Some("header:X-Shopify-Access-Token:SHOPIFY_TOKEN"), ..Default::default() })?;
    let report = &answer["data"]["shopifyqlQuery"];
    let errors = &report["parseErrors"];
    if errors.as_array().is_none_or(|e| !e.is_empty()) {
        let said = if errors.is_null() { answer.get("errors").cloned().unwrap_or(json!("nothing")) } else { errors.clone() };
        k.slack("Report broken query", &channel(k), &format!(":warning: The sales tax check did not run. Shopify answered: {said}"))?;
        let id = sheet(k);
        k.sheet_append("Log failed run", &id, "Runs", &RUN_COLUMNS, &[json!({ "runAt": now, "result": "query failed" })])?;
        k.stop("query failed");
    }

    let rules: Vec<Value> = rule_rows.iter().map(|r| json!({ "state": r["state"], "salesThreshold": number(&r["salesThreshold"]), "salesOp": r["salesOp"], "txnThreshold": number(&r["txnThreshold"]),
        "join": r["join"], "window": r["window"], "basis": r["basis"], "marketplaceCounts": yes(&r["marketplaceCounts"]), "checkedOn": if s(&r["checkedOn"]).is_empty() { Value::Null } else { r["checkedOn"].clone() } })).collect();
    let mut sales: Vec<Value> = list(&report["tableData"]["rows"]).iter().filter(|r| !s(&r["shipping_region"]).is_empty()).map(|r| json!({ "state": r["shipping_region"], "month": first7(&r["month"]),
        "gross": number(&r["gross_sales"]), "net": number(&r["net_sales"]), "taxes": number(&r["taxes"]), "orders": number(&r["orders"]), "channel": "shopify" })).collect();
    sales.extend(other.iter().map(|r| json!({ "state": r["state"], "month": first7(&r["month"]), "gross": number(&r["sales"]), "net": number(&r["sales"]), "taxes": 0, "orders": number(&r["orders"]),
        "channel": if yes(&r["marketplace"]) { "marketplace" } else { "other" } })));
    let mut memory: Vec<Value> = vec![];
    for r in &latest_rows {
        match memory.iter_mut().find(|m| m["state"] == r["state"]) {
            Some(m) => m["status"] = r["status"].clone(),
            None => memory.push(json!({ "state": r["state"], "status": r["status"] })),
        }
    }
    let registered: Vec<&Value> = registrations.iter().map(|r| &r["state"]).collect();
    Ok(json!({ "now": now, "rules": rules, "registrations": registered, "sales": sales, "memory": memory, "settings": {
        "nearRatio": k.setting_json("NEAR_RATIO", json!(0.8))?, "minMonthsToProject": k.setting_json("MIN_MONTHS_TO_PROJECT", json!(3))?, "staleRuleDays": k.setting_json("STALE_RULE_DAYS", json!(180))? } }))
}

// Decide

fn month_no(m: &str) -> i64 {
    let part = |r: std::ops::Range<usize>| m.get(r).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    part(0..4) * 12 + part(5..7) - 1
}

struct Span { label: String, first: i64, last: i64, current: bool }

/// The periods a rule looks at, ending with the last complete month.
fn windows(kind: &str, now_month: i64) -> Option<Vec<Span>> {
    let (done, year) = (now_month - 1, now_month.div_euclid(12));
    let span = |label: &str, first: i64, last: i64, current: bool| Span { label: label.into(), first, last, current };
    let last_year = span(&(year - 1).to_string(), (year - 1) * 12, (year - 1) * 12 + 11, false);
    match kind {
        "previous_year" => Some(vec![last_year]),
        "current_or_previous_year" => Some(if done >= year * 12 { vec![span(&year.to_string(), year * 12, done, true), last_year] } else { vec![last_year] }),
        "rolling_12" => Some(vec![span("last 12 months", done - 11, done, false)]),
        "ny_quarters" => {
            let mut end = done;
            while ![1, 4, 7, 10].contains(&end.rem_euclid(12)) { end -= 1; } // quarters end in February, May, August and November
            Some(vec![span("last four sales tax quarters", end - 11, end, false)])
        }
        _ => None,
    }
}

struct Found { window: String, sales: f64, orders: f64, crossed: bool, ratio: f64 }

fn judge(rule: &Value, rows: &[&Value], spans: &[Span], cfg: &Value) -> Option<(Found, bool)> {
    let (mut best, mut projected): (Option<Found>, bool) = (None, false);
    let (limit, txns) = (f(&rule["salesThreshold"]), f(&rule["txnThreshold"]));
    for span in spans {
        let inside: Vec<&&Value> = rows.iter().filter(|r| (span.first..=span.last).contains(&month_no(s(&r["month"])))).collect();
        let field = if rule["basis"] == "net" { "net" } else { "gross" };
        let amount = round(inside.iter().map(|r| f(&r[field])).sum::<f64>(), 2);
        let orders: f64 = inside.iter().map(|r| f(&r["orders"])).sum();
        let sales_met = if rule["salesOp"] == "over" { amount > limit } else { amount >= limit };
        let txn_met = txns > 0.0 && orders >= txns;
        let both = rule["join"] == "and" && txns > 0.0;
        let crossed = if both { sales_met && txn_met } else { sales_met || txn_met };
        let by_sales = amount / limit;
        let ratio = if txns > 0.0 { if both { by_sales.min(orders / txns) } else { by_sales.max(orders / txns) } } else { by_sales };
        if best.as_ref().is_none_or(|b| (crossed && !b.crossed) || (crossed == b.crossed && ratio > b.ratio)) {
            best = Some(Found { window: span.label.clone(), sales: amount, orders, crossed, ratio });
        }
        let months = (span.last - span.first + 1) as f64;
        if span.current && !both && months >= f(&cfg["minMonthsToProject"]) && amount * 12.0 / months > limit { projected = true; }
    }
    best.map(|b| (b, projected))
}

fn rank(status: &str) -> u8 { match status { "projected" => 1, "near" => 2, "crossed" => 3, _ => 0 } }

fn run(data: Value) -> Result<Value> {
    let (now, cfg) = (s(&data["now"]), &data["settings"]);
    let (rules, sales) = (list(&data["rules"]), list(&data["sales"]));
    let now_month = month_no(now);
    let registered = list(&data["registrations"]);
    let before: HashMap<String, String> = list(&data["memory"]).iter().map(|m| (s(&m["state"]).into(), s(&m["status"]).into())).collect();
    let today = NaiveDate::parse_from_str(now.get(..10).ok_or("no date")?, "%Y-%m-%d")?;
    let (mut states, mut alerts, mut stale, mut invalid) = (Vec::<Value>::new(), Vec::<Value>::new(), Vec::<String>::new(), Vec::<String>::new());
    for rule in &rules {
        let state = s(&rule["state"]);
        let old = match rule["checkedOn"].as_str() {
            Some(d) => (today - NaiveDate::parse_from_str(d, "%Y-%m-%d")?).num_days() as f64 > f(&cfg["staleRuleDays"]),
            None => true,
        };
        if old { stale.push(state.into()); }
        let Some(spans) = windows(s(&rule["window"]), now_month).filter(|_| f(&rule["salesThreshold"]) > 0.0) else { invalid.push(state.into()); continue };
        let rows: Vec<&Value> = sales.iter().filter(|r| r["state"] == state && (r["channel"] != "marketplace" || rule["marketplaceCounts"] == true)).collect();
        let (best, projected) = judge(rule, &rows, &spans, cfg).ok_or("no period")?;
        let status = if registered.iter().any(|r| r == state) { "registered" } else if best.crossed { "crossed" }
            else if best.ratio >= f(&cfg["nearRatio"]) { "near" } else if projected { "projected" } else { "ok" };
        let percent = (best.ratio * 100.0).floor() as i64;
        states.push(json!({ "state": state, "status": status, "window": best.window, "sales": value(best.sales), "orders": value(best.orders), "percent": percent }));

        let collected = round(sales.iter().filter(|r| r["state"] == state && r["channel"] == "shopify" && month_no(s(&r["month"])) == now_month - 1).map(|r| f(&r["taxes"])).sum::<f64>(), 2);
        if status != "registered" && collected > 0.0 {
            alerts.push(json!({ "kind": "collecting", "route": 0, "state": state, "text": format!("{state}: {collected} tax was charged last month, but no registration is recorded") }));
        }
        if status != "registered" && rank(status) > rank(before.get(state).map_or("", String::as_str)) {
            let figures = format!("{} sales and {} orders in {}", best.sales, best.orders, best.window);
            let (route, text) = match status {
                "crossed" => (1, format!("{state}: threshold crossed with {figures}. Ask your accountant about registering")),
                "near" => (2, format!("{state}: {percent}% of the threshold with {figures}")),
                _ => (2, format!("{state}: on course to cross the threshold this year ({figures})")),
            };
            alerts.push(json!({ "kind": status, "route": route, "state": state, "text": text }));
        }
    }
    alerts.sort_by_key(|a| a["route"].as_u64());
    let unmapped: BTreeSet<&str> = sales.iter().map(|r| s(&r["state"])).filter(|st| !rules.iter().any(|r| r["state"] == *st)).collect();
    let unmapped: Vec<&str> = unmapped.into_iter().collect();

    let owing: Vec<&str> = states.iter().filter(|x| x["status"] == "crossed").map(|x| s(&x["state"])).collect();
    let mut lines = vec![format!("Sales tax thresholds as of {} (complete months only)", &now[..10]), String::new()];
    lines.extend(states.iter().map(|x| format!("{}: {}, {}% ({} sales, {} orders, {})", s(&x["state"]), s(&x["status"]), x["percent"], f(&x["sales"]), f(&x["orders"]), s(&x["window"]))));
    if !owing.is_empty() { lines.extend([String::new(), format!("Crossed and not registered: {}", owing.join(", "))]); }
    if !unmapped.is_empty() { lines.extend([String::new(), format!("Sales with no rule row: {}", unmapped.join(", "))]); }
    if !invalid.is_empty() { lines.extend([String::new(), format!("Rule rows that could not be read: {}", invalid.join(", "))]); }
    if rules.is_empty() { lines.extend([String::new(), "The rules table is empty, so nothing was checked.".into()]); }
    Ok(json!({ "states": states, "alerts": alerts, "stale": stale, "invalid": invalid, "unmapped": unmapped, "digest": lines.join("\n") }))
}

// Act

fn ticket(k: &mut Kit, step: &str, summary: &str, text: &str) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": text } });
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (now, channel, id) = (s(&data["now"]), channel(k), sheet(k));
    let alerts = list(&out["alerts"]);
    for a in &alerts {
        let (state, text) = (s(&a["state"]), s(&a["text"]));
        match a["route"].as_u64() {
            Some(0) => {
                k.slack("Warn about tax collected", &channel, &format!(":rotating_light: {text}"))?;
                ticket(k, "Ticket the collected tax", &format!("Sales tax charged without registration: {state}"), text)?;
            }
            Some(1) => {
                ticket(k, "Ticket the registration", &format!("Review sales tax registration: {state}"), text)?;
                let to = k.setting("ACCOUNTANT_EMAIL", "accountant@example.com");
                k.gmail("Ask the accountant", &to, &format!("Sales tax threshold crossed: {state}"), &format!("{text}.\n\nPlease confirm whether and from what date we must register and collect."))?;
            }
            _ => { k.slack("Heads-up in Slack", &channel, text)?; }
        }
    }
    let states = list(&out["states"]);
    let rows: Vec<Value> = states.iter().map(|x| { let mut row = x.clone(); row["runAt"] = json!(now); row }).collect();
    k.sheet_append("Save status", &id, "Status", &STATUS_COLUMNS, &rows)?;
    let to = k.setting("FINANCE_EMAIL", "finance@example.com");
    k.gmail("Email the monthly table", &to, &format!("Sales tax thresholds, {}", &now[..10]), s(&out["digest"]))?;
    let stale: Vec<String> = list(&out["stale"]).iter().map(|x| s(x).into()).collect();
    if !stale.is_empty() {
        k.slack("Ask to recheck rules", &channel, &format!("Please recheck the sales tax rules for {}: they were last verified more than {} days ago, or never.", stale.join(", "), data["settings"]["staleRuleDays"]))?;
    }
    k.sheet_append("Log run", &id, "Runs", &RUN_COLUMNS, &[json!({ "runAt": now, "result": format!("{} alert(s), {} state(s)", alerts.len(), states.len()) })])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
