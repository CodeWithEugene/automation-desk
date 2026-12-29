//! Warn account owners before each renewal decision date and flag the accounts at risk. See ../README.md.
use adesk::chrono::{DateTime, NaiveDate};
use adesk::{encode, json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};

const HUBSPOT: &str = "https://api.hubapi.com/crm";
const AUTH: Option<&str> = Some("bearer:HUBSPOT_ACCESS_TOKEN");
const USAGE_SQL: &str = r#"SELECT company_id AS "companyId",
  count(DISTINCT user_id) FILTER (WHERE occurred_at >= $2::timestamptz - interval '28 days')::int AS "now",
  count(DISTINCT user_id) FILTER (WHERE occurred_at < $2::timestamptz - interval '28 days' AND occurred_at >= $2::timestamptz - interval '56 days')::int AS "before"
FROM product_events
WHERE company_id IN (SELECT jsonb_array_elements_text($1::jsonb)) AND occurred_at >= $2::timestamptz - interval '400 days' AND occurred_at < $2::timestamptz
GROUP BY company_id"#;
const HISTORY_SQL: &str = r#"SELECT company_id AS "companyId", to_char(end_date, 'YYYY-MM-DD') AS "endDate", milestone, level, to_char(alerted_on, 'YYYY-MM-DD') AS "alertedOn", sponsor
FROM renewal_alerts WHERE company_id IN (SELECT jsonb_array_elements_text($1::jsonb))"#;
const SAVE_SQL: &str = r#"INSERT INTO renewal_alerts (company_id, end_date, milestone, level, alerted_on)
SELECT "companyId", "endDate", milestone, level, "alertedOn" FROM jsonb_to_recordset($1::jsonb) AS r("companyId" text, "endDate" date, milestone int, level text, "alertedOn" date)
ON CONFLICT (company_id, end_date) DO UPDATE SET milestone = EXCLUDED.milestone, level = EXCLUDED.level, alerted_on = EXCLUDED.alerted_on
RETURNING company_id"#;
const SPONSOR_SQL: &str = r#"UPDATE renewal_alerts AS a SET sponsor = $2
FROM jsonb_to_recordset($1::jsonb) AS r("companyId" text, "endDate" date)
WHERE a.company_id = r."companyId" AND a.end_date = r."endDate" RETURNING a.company_id"#;

#[derive(Deserialize)]
struct Input { now: String, owners: Vec<Owner>, accounts: Vec<Account>, rules: Rules }

#[derive(Deserialize)]
struct Owner { id: String, name: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    id: String, name: String, owner_id: Option<String>, end_date: String, notice_days: Option<f64>, auto_renews: bool, value: Option<f64>, seats: Option<f64>, usage: Option<Usage>,
    tickets: Vec<Ticket>, unpaid_since: Vec<String>, renewal: Renewal, last: Option<Last>,
}

#[derive(Deserialize)]
struct Usage { now: f64, before: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket { priority: String, created_on: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Renewal { open: bool, won_on: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Last { milestone: i64, level: String, alerted_on: String, sponsor: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules {
    milestones: Vec<i64>, early_milestones: Vec<i64>, default_notice_days: i64, high_risk: i64, medium_risk: i64, usage_drop_pct: f64, low_seat_pct: f64, overdue_days: i64,
    renewed_within_days: i64, repeat_days: i64, sponsor_days: i64, summary_weekday: i64, currency: String,
}

struct Row { a: Account, owner: Option<String>, points: i64, level: &'static str, reasons: Vec<String>, decision: i64, left: i64, stage: &'static str, milestone: Option<i64>, action: &'static str }

fn day_of(d: &str) -> Result<i64> { Ok(d.get(..10).ok_or("bad date")?.parse::<NaiveDate>()?.signed_duration_since(NaiveDate::default()).num_days()) }
fn date_of(n: i64) -> String { (NaiveDate::default() + adesk::chrono::Duration::days(n)).to_string() }
fn safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn count(n: i64, word: &str) -> String { format!("{n} {word}{}", if n == 1 { "" } else { "s" }) }
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>> { v[key].as_array().ok_or_else(|| format!("{key} is not a list").into()) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn filled(v: &Value) -> Option<&str> { v.as_str().filter(|s| !s.is_empty()) }
fn number(v: &Value) -> Option<f64> { v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()) }
fn head(v: &Value) -> Result<&str> { v.as_str().and_then(|s| s.get(..10)).ok_or_else(|| "missing date".into()) }

// Collect

fn search(k: &mut Kit, step: &str, kind: &str, body: Value, item: Option<usize>) -> Result<Value> {
    k.fetch(step, "POST", &format!("{HUBSPOT}/objects/2026-09/{kind}/search"), Req { body: Some(body), auth: AUTH, item, ..Default::default() })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, pipeline) = (k.now(), k.setting("RENEWAL_PIPELINE", "renewals"));
    let today = day_of(&now)?;
    let horizon = k.setting_json("HORIZON_DAYS", json!(270))?.as_i64().ok_or("HORIZON_DAYS is not a whole number")?;
    let page = search(k, "Find contracts", "companies", json!({
        "filterGroups": [{ "filters": [{ "propertyName": "contract_end_date", "operator": "BETWEEN", "value": ((today - 60) * 86_400_000).to_string(), "highValue": ((today + horizon) * 86_400_000).to_string() }] }],
        "sorts": [{ "propertyName": "contract_end_date", "direction": "ASCENDING" }],
        "properties": ["name", "hubspot_owner_id", "contract_end_date", "notice_days", "auto_renews", "contract_value", "contract_seats", "stripe_customer_id"], "limit": 200 }), None)?;
    if !page["paging"]["next"].is_null() { return Err("More than 200 contracts in the window: shorten HORIZON_DAYS or add paging".into()); }
    let found = list(&page, "results")?;
    let ids = json!(json!(found.iter().map(|c| &c["id"]).collect::<Vec<_>>()).to_string());
    let usage = k.sql_rows("Read product usage", USAGE_SQL, &[ids.clone(), json!(now)])?;
    let history = k.sql_rows("Read alert history", HISTORY_SQL, &[ids])?;
    let owners = k.fetch("List owners", "GET", &format!("{HUBSPOT}/owners/2026-09?limit=500"), Req { auth: AUTH, ..Default::default() })?;

    let (mut accounts, mut billed) = (vec![], 0);
    for (i, c) in found.iter().enumerate() {
        let (p, id) = (&c["properties"], text(c, "id"));
        let company = json!({ "propertyName": "associations.company", "operator": "EQ", "value": id });
        let tickets = search(k, "Find open tickets", "tickets", json!({ "filterGroups": [{ "filters": [company, { "propertyName": "closed_date", "operator": "NOT_HAS_PROPERTY" }] }],
            "properties": ["hs_ticket_priority", "createdate"], "limit": 100 }), Some(i))?;
        let deals = search(k, "Find renewal deals", "deals", json!({ "filterGroups": [{ "filters": [company, { "propertyName": "pipeline", "operator": "EQ", "value": pipeline }] }],
            "properties": ["closedate", "hs_is_closed_won", "hs_is_closed_lost"], "limit": 100 }), Some(i))?;
        let mut unpaid = vec![];
        if let Some(customer) = filled(&p["stripe_customer_id"]) { // without a customer ID Stripe would list everybody
            let bills = k.fetch("Fetch open invoices", "GET", &format!("https://api.stripe.com/v1/invoices?customer={}&status=open&limit=100", encode(customer)), Req { auth: Some("bearer:STRIPE_API_KEY"), item: Some(billed), ..Default::default() })?;
            billed += 1;
            for v in list(&bills, "data")? {
                // Stripe leaves due_date empty when it charges a card automatically.
                let t = v["due_date"].as_i64().or(v["created"].as_i64()).and_then(|t| DateTime::from_timestamp(t, 0)).ok_or("invoice without a date")?;
                unpaid.push(t.date_naive().to_string());
            }
            unpaid.sort();
        }
        let end = head(&p["contract_end_date"])?;
        let seen = usage.as_array().into_iter().flatten().find(|u| u["companyId"] == id);
        let last = history.as_array().into_iter().flatten().find(|h| h["companyId"] == id && h["endDate"] == end);
        let (mut open, mut won) = (false, None);
        for d in list(&deals, "results")?.iter().map(|d| &d["properties"]) {
            if d["hs_is_closed_won"] == "true" { won = won.max(Some(head(&d["closedate"])?)); } else if d["hs_is_closed_lost"] != "true" { open = true; }
        }
        accounts.push(json!({
            "id": id, "name": filled(&p["name"]).map(String::from).unwrap_or(format!("Company {id}")), "ownerId": filled(&p["hubspot_owner_id"]), "endDate": end, "noticeDays": number(&p["notice_days"]),
            "autoRenews": p["auto_renews"] == "true", "value": number(&p["contract_value"]), "seats": number(&p["contract_seats"]), "usage": seen.map(|u| json!({ "now": u["now"], "before": u["before"] })),
            "tickets": list(&tickets, "results")?.iter().map(|t| Ok(json!({ "priority": filled(&t["properties"]["hs_ticket_priority"]).unwrap_or("NONE"), "createdOn": head(&t["properties"]["createdate"])? }))).collect::<Result<Vec<_>>>()?,
            "unpaidSince": unpaid, "renewal": { "open": open, "wonOn": won },
            "last": last.map(|h| json!({ "milestone": h["milestone"], "level": h["level"], "alertedOn": h["alertedOn"], "sponsor": h["sponsor"] })) }));
    }
    let named = |o: &Value| Some([filled(&o["firstName"]), filled(&o["lastName"])].into_iter().flatten().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty()).unwrap_or(text(o, "email").into());
    let rules = k.setting_json("RULES", json!({ "milestones": [90, 60, 30, 14, 7], "earlyMilestones": [180, 120], "defaultNoticeDays": 60, "highRisk": 5, "mediumRisk": 2, "usageDropPct": 30, "lowSeatPct": 50, "overdueDays": 30,
        "renewedWithinDays": 180, "repeatDays": 7, "sponsorDays": 60, "summaryWeekday": 1, "currency": "USD" }))?;
    Ok(json!({ "now": now, "owners": list(&owners, "results")?.iter().map(|o| json!({ "id": o["id"], "name": named(o) })).collect::<Vec<_>>(), "accounts": accounts, "rules": rules }))
}

// Decide

/// Evidence that the customer may leave. Every point carries its reason.
fn judge(a: &Account, today: i64, rules: &Rules) -> Result<(i64, Vec<String>)> {
    let mut found: Vec<(i64, String)> = vec![];
    match &a.usage {
        None => found.push((1, "no usage data".into())),
        Some(u) if u.now == 0.0 => found.push((4, "nobody used the product in 28 days".into())),
        Some(u) => {
            let change = if u.before > 0.0 { round((u.now / u.before - 1.0) * 100.0, 0) } else { 0.0 };
            if change <= -rules.usage_drop_pct { found.push((3, format!("active users down {}% ({} to {})", -change, u.before, u.now))); }
            else if change <= -rules.usage_drop_pct / 2.0 { found.push((1, format!("active users down {}%", -change))); }
            if let Some(seats) = a.seats.filter(|s| *s > 0.0 && u.now / s * 100.0 < rules.low_seat_pct) { found.push((2, format!("{} of {seats} seats used", u.now))); }
        }
    }
    let urgent = a.tickets.iter().filter(|t| t.priority == "HIGH" || t.priority == "URGENT").count() as i64;
    let mut old = 0;
    for t in &a.tickets { if today - day_of(&t.created_on)? > 14 { old += 1; } }
    if urgent > 0 { found.push((2, format!("{} open", count(urgent, "urgent ticket")))); }
    if old > 0 { found.push((1, format!("{} open for over 14 days", count(old, "ticket")))); }
    let late = match a.unpaid_since.first() { Some(d) => today - day_of(d)?, None => 0 };
    if late > 0 { found.push((if late > rules.overdue_days { 2 } else { 1 }, format!("invoice {} overdue", count(late, "day")))); }
    Ok((found.iter().map(|f| f.0).sum(), found.into_iter().map(|f| f.1).collect()))
}

/// The date that matters is the last day on which the customer can still leave or must sign.
fn place(a: &Account, today: i64, level: &str, rules: &Rules) -> Result<(i64, i64, &'static str, Option<i64>)> {
    let end = day_of(&a.end_date)?;
    let decision = if a.auto_renews { end - a.notice_days.map_or(rules.default_notice_days, |n| n as i64) } else { end };
    let left = decision - today;
    let renewed = match &a.renewal.won_on { Some(w) => day_of(w)? >= end - rules.renewed_within_days, None => false };
    let early: &[i64] = if level == "high" { &rules.early_milestones } else { &[] };
    let (stage, milestone) = if renewed { ("renewed", Some(-1)) } else if left < 0 { (if a.auto_renews { "rolled" } else { "lapsed" }, Some(0)) }
        else { ("open", rules.milestones.iter().chain(early).copied().filter(|m| left <= *m).min()) };
    Ok((decision, left, stage, milestone))
}

fn action(a: &Account, stage: &'static str, milestone: Option<i64>, level: &str, today: i64, rules: &Rules) -> Result<&'static str> {
    let Some(m) = milestone else { return Ok("none") };
    let Some(last) = a.last.as_ref().filter(|l| m >= l.milestone) else { return Ok(if stage == "open" { "milestone" } else { stage }) };
    if stage == "open" && level == "high" && last.level != "high" { return Ok("risk rose"); }
    if stage == "lapsed" && today - day_of(&last.alerted_on)? >= rules.repeat_days { return Ok("lapsed"); }
    Ok("none")
}

fn describe(r: &Row, rules: &Rules) -> String {
    let (a, decision, end) = (&r.a, date_of(r.decision), &r.a.end_date);
    let guess = if a.auto_renews && a.notice_days.is_none() { format!(" Notice period is missing, so {} days is assumed.", rules.default_notice_days) } else { String::new() };
    let why = if r.reasons.is_empty() { "No risk signs.".into() } else { format!("Risk {}: {}.", r.level, r.reasons.join("; ")) };
    match r.stage {
        "renewed" => return format!("renewal was won on {}, but the contract still ends {end}. Please enter the new end date.", a.renewal.won_on.as_deref().unwrap_or_default()),
        "rolled" => return format!("notice deadline {decision} has passed, so the contract rolls over after {end}. Please confirm and enter the new end date.{guess}"),
        "lapsed" => return format!("contract ended {} ago ({end}) with no renewal won. {why}", count(-r.left, "day")),
        _ => {}
    }
    let left = count(r.left, "day");
    let when = if a.auto_renews { format!("{left} until the notice deadline {decision} (contract ends {end})") } else { format!("{left} until the contract ends on {end}") };
    format!("{when}. {why}{}{guess}", if r.action == "risk rose" { " The risk is new since the last alert." } else { "" })
}

fn run(data: Value) -> Result<Value> {
    let Input { now, owners, accounts, rules } = serde_json::from_value(data)?;
    let today = day_of(&now)?;
    let names: HashMap<&str, &str> = owners.iter().map(|o| (o.id.as_str(), o.name.as_str())).collect();
    let due_at = |n: i64| format!("{}T09:00:00.000Z", date_of(n + match (n + 4) % 7 { 6 => 2, 0 => 1, _ => 0 })); // 1970-01-01 was a Thursday, and 0 is Sunday
    let money = |v: Option<f64>| v.map_or("value unknown".into(), |v| format!("{} {}", rules.currency, round(v, 0)));

    let mut rows = vec![];
    for a in accounts {
        let (points, reasons) = judge(&a, today, &rules)?;
        let level = if points >= rules.high_risk { "high" } else if points >= rules.medium_risk { "medium" } else { "low" };
        let (decision, left, stage, milestone) = place(&a, today, level, &rules)?;
        let action = action(&a, stage, milestone, level, today, &rules)?;
        rows.push(Row { owner: a.owner_id.clone().filter(|o| names.contains_key(o.as_str())), a, points, level, reasons, decision, left, stage, milestone, action });
    }
    rows.sort_by(|x, y| (x.left, &x.a.id).cmp(&(y.left, &y.a.id)));
    let line = |r: &Row| describe(r, &rules);
    let bullet = |r: &Row| format!("• *{}* ({}): {}", safe(&r.a.name), money(r.a.value), line(r));
    let total = |rows: &[&Row]| money(Some(rows.iter().filter_map(|r| r.a.value).sum()));

    let due: Vec<&Row> = rows.iter().filter(|r| r.action != "none").collect();
    let groups: BTreeSet<(bool, Option<&str>)> = due.iter().map(|r| (r.owner.is_none(), r.owner.as_deref())).collect();
    let messages: Vec<Value> = groups.into_iter().map(|(orphan, owner)| {
        let mine: Vec<&&Row> = due.iter().filter(|r| r.owner.as_deref() == owner).collect();
        let n = count(mine.len() as i64, "contract");
        let mut lines = vec![owner.map_or(format!("*No active owner*: {n} to assign"), |o| format!("*{}*: {n} to act on", safe(names[o])))];
        lines.extend(mine.into_iter().map(|r| bullet(r)));
        json!({ "ownerId": owner, "orphan": orphan, "text": lines.join("\n") })
    }).collect();

    let decided = |r: &Row| r.a.last.as_ref().and_then(|l| l.sponsor.as_deref()).is_some_and(|s| s == "approved" || s == "declined");
    let asked: Vec<&Row> = rows.iter().filter(|r| r.stage == "open" && r.level == "high" && r.left <= rules.sponsor_days && !decided(r)).collect();
    let mut ask = vec![];
    if !asked.is_empty() {
        ask.push(format!("{} worth {} must be decided within {} days. Assign the executive sponsor?", count(asked.len() as i64, "high-risk renewal"), total(&asked), rules.sponsor_days));
        ask.extend(asked.iter().map(|r| bullet(r)));
    }
    let near: Vec<&Row> = rows.iter().filter(|r| r.stage == "open" && r.left <= 90).collect();
    let at = |level: &str| near.iter().copied().filter(|r| r.level == level).collect::<Vec<_>>();
    let lapsed: Vec<&Row> = rows.iter().filter(|r| r.stage == "lapsed").collect();
    let summary = ((today + 4) % 7 == rules.summary_weekday).then(|| [("*Renewals decided in the next 90 days*", near.clone()), ("High risk", at("high")), ("Medium risk", at("medium")), ("Lapsed without a renewal", lapsed)]
        .iter().map(|(head, group)| format!("{head}: {} worth {}", group.len(), total(group))).collect::<Vec<_>>().join("\n"));
    let subject = |r: &Row| match r.action { "milestone" => "Prepare renewal", "risk rose" => "Renewal at risk", "lapsed" => "Contract has lapsed", "rolled" => "Confirm rollover", _ => "Update contract end date" };
    let soon = |r: &Row, days: i64| r.stage == "open" && r.left <= days;
    Ok(json!({
        "accounts": rows.iter().map(|r| json!({ "id": r.a.id, "name": r.a.name, "stage": r.stage, "level": r.level, "points": r.points, "reasons": r.reasons, "decisionDate": date_of(r.decision), "daysLeft": r.left, "milestone": r.milestone, "action": r.action })).collect::<Vec<_>>(),
        "newDeals": due.iter().filter(|r| (r.stage == "open" || r.stage == "lapsed") && !r.a.renewal.open).map(|r| json!({ "companyId": r.a.id, "name": format!("{} renewal {}", r.a.name, r.a.end_date), "amount": r.a.value,
            "closeDate": date_of(if r.stage == "lapsed" { today } else { r.decision }), "ownerId": r.owner })).collect::<Vec<_>>(),
        "tasks": due.iter().map(|r| json!({ "companyId": r.a.id, "ownerId": r.owner, "subject": format!("{}: {}", subject(r), r.a.name), "body": line(r),
            "priority": if r.level == "high" || r.stage == "lapsed" || soon(r, 14) { "HIGH" } else { "MEDIUM" }, "dueAt": due_at(if soon(r, 7) { today } else { today + 2 }) })).collect::<Vec<_>>(),
        "messages": messages,
        "saves": due.iter().map(|r| json!({ "companyId": r.a.id, "endDate": r.a.end_date, "milestone": r.milestone, "level": r.level, "alertedOn": date_of(today) })).collect::<Vec<_>>(),
        "sponsor": { "text": ask.join("\n"), "accounts": asked.iter().map(|r| json!({ "companyId": r.a.id, "endDate": r.a.end_date, "subject": format!("Sponsor call: {}", r.a.name), "body": line(r), "priority": "HIGH", "dueAt": due_at(today + 2) })).collect::<Vec<_>>() },
        "summary": summary }))
}

// Act

fn create(k: &mut Kit, step: &str, kind: &str, mut props: Value, company: &Value, owner: &Value, link: u32) -> Result<()> {
    if !owner.is_null() { props["hubspot_owner_id"] = owner.clone(); }
    let body = json!({ "properties": props, "associations": [{ "to": { "id": company }, "types": [{ "associationCategory": "HUBSPOT_DEFINED", "associationTypeId": link }] }] });
    k.send(step, "POST", &format!("{HUBSPOT}/objects/2026-09/{kind}"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
    Ok(())
}

fn task(k: &mut Kit, step: &str, t: &Value, owner: &Value) -> Result<()> {
    let props = json!({ "hs_timestamp": t["dueAt"], "hs_task_subject": t["subject"], "hs_task_body": t["body"], "hs_task_priority": t["priority"], "hs_task_status": "NOT_STARTED" });
    create(k, step, "tasks", props, &t["companyId"], owner, 192)
}

fn act(k: &mut Kit, _: &Value, out: &Value) -> Result<()> {
    let (channel, managers) = (k.setting("CHANNEL", "#renewals"), k.setting("MANAGER_CHANNEL", "#cs-leadership"));
    let (pipeline, stage) = (k.setting("RENEWAL_PIPELINE", "renewals"), k.setting("RENEWAL_STAGE", "renewal_open"));
    for d in list(out, "newDeals")? {
        let mut props = json!({ "dealname": d["name"], "pipeline": pipeline, "dealstage": stage, "closedate": d["closeDate"] });
        if !d["amount"].is_null() { props["amount"] = d["amount"].clone(); }
        create(k, "Create renewal deal", "deals", props, &d["companyId"], &d["ownerId"], 341)?;
    }
    for t in list(out, "tasks")? { task(k, "Create owner task", t, &t["ownerId"])?; }
    for m in list(out, "messages")? { k.slack("Tell account owners", if m["orphan"] == true { &managers } else { &channel }, text(m, "text"))?; }
    k.sql_write("Save alert history", SAVE_SQL, &[json!(out["saves"].to_string())])?; // after the messages, so a crash repeats rather than loses
    if let Some(summary) = out["summary"].as_str() { k.slack("Post weekly summary", &managers, summary)?; }

    let asked = list(&out["sponsor"], "accounts")?;
    if asked.is_empty() { return Ok(()); }
    let agreed = k.approval("Ask for a sponsor", &managers, text(&out["sponsor"], "text"))?;
    let sponsor = json!(k.setting("SPONSOR_OWNER_ID", "900"));
    if agreed { for t in asked { task(k, "Create sponsor task", t, &sponsor)?; } }
    let keys: Value = asked.iter().map(|t| json!({ "companyId": t["companyId"], "endDate": t["endDate"] })).collect();
    k.sql_write("Record sponsor decision", SPONSOR_SQL, &[json!(keys.to_string()), json!(if agreed { "approved" } else { "declined" })])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
