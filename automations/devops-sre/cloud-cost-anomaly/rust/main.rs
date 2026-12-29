//! Find unusual Google Cloud costs and say what caused them. See ../README.md.
use adesk::chrono::{Days, Months, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeMap;

const DAILY: &str = "SELECT project, service, currency, STRING_AGG(FORMAT('%s=%.2f', day, total), ',' ORDER BY day) AS days FROM (SELECT FORMAT_DATE('%F', DATE(usage_start_time)) AS day, \
IFNULL(project.id, '(no project)') AS project, service.description AS service, ANY_VALUE(currency) AS currency, SUM(cost) AS total FROM `{table}` WHERE cost_type = 'regular' \
AND DATE(usage_start_time) BETWEEN @start AND @end AND DATE(_PARTITIONTIME) >= @start GROUP BY 1, 2, 3) GROUP BY 1, 2, 3 HAVING MAX(total) >= 1 ORDER BY 1, 2";
const SKUS: &str = "SELECT FORMAT_DATE('%F', day) AS day, project, service, sku, ROUND(SUM(IF(fresh, cost, 0)), 2) AS cost, SUM(IF(fresh, units, 0)) AS units, ROUND(SUM(IF(fresh, 0, cost)), 2) AS cost_before, \
SUM(IF(fresh, 0, units)) AS units_before FROM (SELECT IF(DATE(usage_start_time) >= @recent, DATE(usage_start_time), DATE_ADD(DATE(usage_start_time), INTERVAL 7 DAY)) AS day, \
DATE(usage_start_time) >= @recent AS fresh, IFNULL(project.id, '(no project)') AS project, service.description AS service, sku.description AS sku, cost, usage.amount_in_pricing_units AS units \
FROM `{table}` WHERE cost_type = 'regular' AND DATE(_PARTITIONTIME) >= DATE_SUB(@recent, INTERVAL 7 DAY) AND (DATE(usage_start_time) BETWEEN @recent AND @end OR DATE(usage_start_time) \
BETWEEN DATE_SUB(@recent, INTERVAL 7 DAY) AND DATE_SUB(@end, INTERVAL 7 DAY))) GROUP BY 1, 2, 3, 4 HAVING cost - cost_before >= 5 ORDER BY cost - cost_before DESC LIMIT 500";
const WINDOW: usize = 63;

#[derive(Deserialize)]
struct Input { now: String, #[serde(deserialize_with = "date")] start: NaiveDate, series: Vec<Series>, skus: Vec<Sku>, owners: Vec<Owner>, expected: Vec<Accepted>, history: Vec<Told>, settings: Settings }

#[derive(Deserialize)]
struct Series { project: String, service: String, currency: String, costs: Vec<f64> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sku { #[serde(deserialize_with = "date")] day: NaiveDate, project: String, service: String, sku: String, cost: f64, units: f64, cost_before: f64, units_before: f64 }

#[derive(Deserialize, Clone)]
struct Owner { project: String, team: String, channel: String, email: String }

#[derive(Deserialize)]
struct Accepted { project: String, service: String, until: String }

#[derive(Deserialize)]
struct Told { #[serde(deserialize_with = "date")] day: NaiveDate, project: String, service: String, kind: String, excess: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { default_channel: String, finance_email: String, sensitivity: f64, min_excess: f64, new_service_limit: f64, drop_limit: f64, ask_limit: f64 }

#[derive(Clone)]
struct High { day: NaiveDate, kind: String, cost: f64, expected: f64, excess: f64, fresh: bool }

fn date<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<NaiveDate, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) }
fn cell(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.clone(), v => v.to_string() } }
fn float(v: &Value) -> Result<f64> { Ok(cell(v).parse()?) }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
fn or(v: &Value, other: &str) -> String { Some(cell(v)).filter(|s| !s.is_empty()).unwrap_or_else(|| other.into()) }

// Collect

/// Runs one BigQuery query and returns its rows as lists of values.
fn query(k: &mut Kit, step: &str, sql: &str, names: &[(&str, NaiveDate)]) -> Result<Vec<Vec<Value>>> {
    let url = format!("https://bigquery.googleapis.com/bigquery/v2/projects/{}/queries", k.setting("BILLING_PROJECT", "billing-admin"));
    let table = k.setting("BILLING_TABLE", "billing-admin.billing.gcp_billing_export_v1_XXXXXX_XXXXXX_XXXXXX");
    let params: Vec<Value> = names.iter().map(|(n, v)| json!({ "name": n, "parameterType": { "type": "DATE" }, "parameterValue": { "value": v.to_string() } })).collect();
    let body = json!({ "query": sql.replace("{table}", &table), "useLegacySql": false, "parameterMode": "NAMED", "location": k.setting("BIGQUERY_LOCATION", "EU"), "timeoutMs": 60000, "queryParameters": params });
    let r = k.fetch(step, "POST", &url, Req { body: Some(body), auth: Some("bearer:GOOGLE_CLOUD_ACCESS_TOKEN"), ..Default::default() })?;
    if r["jobComplete"] != true || !cell(&r["pageToken"]).is_empty() { return Err(format!("{step} did not return a complete answer").into()); }
    Ok(list(&r["rows"]).iter().map(|row| list(&row["f"]).iter().map(|c| c["v"].clone()).collect()).collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, sheet) = (k.now(), k.setting("SHEET_ID", "YOUR_SHEET_ID"));
    let (channel, email) = (k.setting("DEFAULT_CHANNEL", "#cloud-costs"), k.setting("FINANCE_EMAIL", "finops@example.com"));
    let mut settings = json!({ "defaultChannel": channel, "financeEmail": email });
    for (name, env, default) in [("sensitivity", "SENSITIVITY", json!(3.5)), ("minExcess", "MIN_EXCESS", json!(25)), ("newServiceLimit", "NEW_SERVICE_LIMIT", json!(50)), ("dropLimit", "DROP_LIMIT", json!(100)), ("askLimit", "ASK_LIMIT", json!(200))] {
        settings[name] = k.setting_json(env, default)?;
    }
    let mut read = |step: &str, tab: &str| -> Result<Vec<Value>> { Ok(list(&k.sheet_rows(step, &sheet, tab)?)) };
    let (owners, accepted, history) = (read("Read owners", "Owners")?, read("Read accepted increases", "Accepted")?, read("Read earlier alerts", "Alerts")?);
    let today: NaiveDate = now.get(..10).ok_or("no date")?.parse()?;
    let (start, recent, end) = (today - Days::new(WINDOW as u64), today - Days::new(3), today - Days::new(1));
    let mut series = vec![];
    for row in query(k, "Query daily costs", DAILY, &[("start", start), ("end", end)])? {
        let mut costs = [0.0; WINDOW].to_vec();
        for part in cell(&row[3]).split(',') {
            let (day, cost) = part.split_once('=').ok_or("bad day")?;
            let at = usize::try_from((day.parse::<NaiveDate>()? - start).num_days())?;
            *costs.get_mut(at).ok_or("day outside the window")? = cost.parse()?;
        }
        series.push(json!({ "project": row[0], "service": row[1], "currency": row[2], "costs": costs }));
    }
    let mut skus = vec![];
    for r in query(k, "Query SKU changes", SKUS, &[("recent", recent), ("end", end)])? {
        skus.push(json!({ "day": r[0], "project": r[1], "service": r[2], "sku": r[3], "cost": float(&r[4])?, "units": float(&r[5])?, "costBefore": float(&r[6])?, "unitsBefore": float(&r[7])? }));
    }
    let filled = |rows: &[Value], field: &str| rows.iter().filter(|r| !cell(&r[field]).is_empty()).cloned().collect::<Vec<_>>();
    let history = filled(&history, "day").iter().map(|h| Ok(json!({ "day": h["day"], "project": h["project"], "service": h["service"], "kind": h["kind"], "excess": float(&h["excess"])? }))).collect::<Result<Vec<_>>>()?;
    Ok(json!({ "now": now, "start": start.to_string(), "series": series, "skus": skus, "history": history, "settings": settings,
        "owners": filled(&owners, "project").iter().map(|o| json!({ "project": o["project"], "team": or(&o["team"], "nobody"), "channel": or(&o["channel"], &channel), "email": or(&o["email"], &email) })).collect::<Vec<_>>(),
        "expected": filled(&accepted, "project").iter().map(|e| json!({ "project": e["project"], "service": or(&e["service"], "*"), "until": cell(&e["until"]) })).collect::<Vec<_>>() }))
}

// Decide

fn money(n: f64, currency: &str) -> String { format!("{n:.2} {currency}") }
fn percent(now: f64) -> String { format!("{:+}%", round((now - 1.0) * 100.0, 0) as i64) }

fn median(values: &[f64]) -> f64 {
    let mut s = values.to_vec();
    s.sort_by(f64::total_cmp);
    let m = s.len() / 2;
    if s.len() % 2 == 1 { s[m] } else { (s[m - 1] + s[m]) / 2.0 }
}

/// Compares a day with the same weekday in earlier weeks. Median and MAD are not moved by one earlier spike.
fn judge(costs: &[f64], i: usize, start: NaiveDate, cfg: &Settings) -> Option<High> {
    let cost = costs[i];
    let day = start + Days::new(i as u64);
    let first = costs.iter().position(|c| *c > 0.0).filter(|f| *f <= i)?;
    let high = |kind: &str, expected: f64, excess: f64| Some(High { day, kind: kind.into(), cost, expected, excess, fresh: true });
    if i - first < 14 { return if cost >= cfg.new_service_limit { high("new", 0.0, cost) } else { None }; }
    let mut peers: Vec<f64> = (first..=i - 7).rev().step_by(7).take(8).map(|j| costs[j]).collect();
    if peers.len() < 4 { peers = costs[i - 14..i].to_vec(); }
    let expected = median(&peers);
    let spread = (1.4826 * median(&peers.iter().map(|p| (p - expected).abs()).collect::<Vec<_>>())).max(0.05 * expected).max(1.0);
    let excess = round(cost - expected, 2);
    let limit = expected + cfg.sensitivity * spread;
    if cost > limit && excess >= cfg.min_excess {
        // Support plans, licences and commitments are charged on one day of each month. Months stops at the last day, so a date that month does not have is ignored.
        let last = day - Months::new(1);
        let same = last.format("%d").to_string() == day.format("%d").to_string();
        let before = usize::try_from((last - start).num_days()).ok().filter(|_| same).map(|j| costs[j]);
        return high(if before.is_some_and(|b| b > limit && b >= 0.8 * cost) { "monthly" } else { "spike" }, round(expected, 2), excess);
    }
    if cost < expected - cfg.sensitivity * spread && cost < expected / 2.0 && -excess >= cfg.drop_limit { return high("drop", round(expected, 2), excess); }
    None
}

/// Says whether the increase comes from more usage, a higher price or something new.
fn explain(skus: &[&Sku], currency: &str) -> String {
    let Some(top) = skus.first() else { return "No single SKU explains it.".into() };
    let mut why = format!("{} was not used a week earlier.", top.sku);
    if top.cost_before > 0.0 && top.units_before > 0.0 && top.units > 0.0 {
        let (usage, price) = (top.units / top.units_before - 1.0, (top.cost / top.units) / (top.cost_before / top.units_before) - 1.0);
        why = if price.abs() > 0.05 && usage.abs() < 0.1 { format!("The price per unit of {} changed by {}, usage hardly moved.", top.sku, percent(1.0 + price)) } else { format!("Usage of {} changed by {}.", top.sku, percent(1.0 + usage)) };
    }
    for s in skus.iter().take(3) { why += &format!("\n- {}: {} a week earlier, now {}", s.sku, money(s.cost_before, currency), money(s.cost, currency)); }
    why
}

/// Unusual days that no earlier run has recorded.
fn fresh_days(s: &Series, told: &[&Told], data: &Input, counts: &mut (usize, usize)) -> Vec<High> {
    let last = s.costs.len() - 1;
    let mut out = vec![];
    // A day that is still incomplete can only show too little, so an increase is real at once. A drop is trusted only on the third day.
    for i in [last - 2, last - 1, last] {
        let Some(f) = judge(&s.costs, i, data.start, &data.settings) else { continue };
        let drop = f.kind == "drop";
        if (drop && i != last - 2) || told.iter().any(|h| h.day == f.day) { continue; }
        if f.kind == "monthly" { counts.0 += 1; continue; }
        if !drop && data.expected.iter().any(|e| e.project == s.project && (e.service == "*" || e.service == s.service) && f.day.to_string() <= e.until) { counts.1 += 1; continue; }
        if drop && told.iter().any(|h| h.kind == "drop" && h.day >= f.day - Days::new(7)) { continue; }
        out.push(f);
    }
    out
}

/// The latest run of high days, with gaps of at most one day.
fn episode_of(told: &[&Told], fresh: &[High]) -> Vec<High> {
    let mut high: Vec<High> = told.iter().map(|h| High { day: h.day, kind: h.kind.clone(), cost: 0.0, expected: 0.0, excess: h.excess, fresh: false }).chain(fresh.iter().cloned()).filter(|h| h.kind != "drop").collect();
    high.sort_by_key(|h| std::cmp::Reverse(h.day));
    let mut episode: Vec<High> = vec![];
    for h in high { if episode.first().is_none_or(|e| h.day + Days::new(2) >= e.day) { episode.insert(0, h); } }
    episode
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let Input { now, start, series, skus, owners, history, settings: cfg, .. } = &data;
    if !series.iter().any(|s| s.costs.iter().rev().take(2).any(|c| *c > 0.0)) {
        return Ok(json!({ "status": "stale", "message": format!("No cost data for the two days before {}. The billing export may have stopped, so nothing was checked.", &now[..10]), "alerts": [], "closings": [], "rows": [] }));
    }
    let (mut alerts, mut closings, mut rows, mut counts): (Vec<(f64, Value)>, Vec<Value>, Vec<Value>, _) = (vec![], vec![], vec![], (0, 0));
    for s in series {
        let Series { project, service, currency, costs } = s;
        let owner = owners.iter().find(|o| o.project == *project).or(owners.iter().find(|o| o.project == "*")).cloned()
            .unwrap_or(Owner { project: String::new(), team: "nobody".into(), channel: cfg.default_channel.clone(), email: cfg.finance_email.clone() });
        let told: Vec<&Told> = history.iter().filter(|h| h.project == *project && h.service == *service).collect();
        let fresh = fresh_days(s, &told, &data, &mut counts);
        let place = format!("*{service}* in *{project}*");
        rows.extend(fresh.iter().map(|f| json!({ "day": f.day.to_string(), "project": project, "service": service, "kind": f.kind, "cost": f.cost, "expected": f.expected, "excess": f.excess, "alertedOn": &now[..10] })));
        let mut alert = |f: &High, days: usize, text: String| alerts.push((f.excess, json!({ "project": project, "service": service, "team": owner.team, "channel": owner.channel, "email": owner.email,
            "day": f.day.to_string(), "kind": f.kind, "excess": f.excess, "days": days, "ask": false, "text": text })));

        if let Some(d) = fresh.iter().find(|f| f.kind == "drop") {
            alert(d, 1, format!(":chart_with_downwards_trend: {place} cost {} on {}, usually about {}. If nobody switched it off, check that it still runs.", money(d.cost, currency), d.day, money(d.expected, currency)));
        }
        let episode = episode_of(&told, &fresh);
        let Some(newest) = episode.last() else { continue };
        let days = episode.len();
        let total = round(episode.iter().map(|h| h.excess).sum(), 2);
        let before: Vec<f64> = episode.iter().filter(|h| !h.fresh).map(|h| h.excess).collect();
        if before.len() == days {
            if newest.day == *start + Days::new(costs.len() as u64 - 4) {
                closings.push(json!({ "channel": owner.channel, "text": format!(":white_check_mark: {place} is back to normal. The extra cost was {} over {days} day(s), the last on {}.", money(total, currency), newest.day) }));
            }
            continue;
        }
        // Speak on the first day, on the third, and when it doubles. Other days are only recorded.
        let peak = before.iter().copied().fold(0.0, f64::max);
        let third = before.len() < 3 && days >= 3;
        if !before.is_empty() && !third && newest.excess < 2.0 * peak { continue; }
        let mut found: Vec<&Sku> = skus.iter().filter(|x| x.project == *project && x.service == *service && x.day == newest.day).collect();
        found.sort_by(|a, b| (b.cost - b.cost_before).total_cmp(&(a.cost - a.cost_before)));
        let cost = money(newest.cost, currency);
        let lead = if newest.kind == "new" { format!(":new: {place} is new and cost {cost} on {}.", newest.day) } else { format!(":chart_with_upwards_trend: {place} cost {cost} on {}, usually about {}.", newest.day, money(newest.expected, currency)) };
        let story = if days > 1 { format!(" Day {days} of high cost, {} extra so far.", money(total, currency)) } else { String::new() };
        alert(newest, days, format!("{lead}{story}\n{}", explain(&found, currency)));
    }

    alerts.sort_by(|a, b| b.0.total_cmp(&a.0));
    // One question a day, for the most expensive case.
    if let Some((excess, top)) = alerts.first_mut() {
        if top["kind"] != "drop" && (*excess >= cfg.ask_limit || top["days"].as_u64() >= Some(3)) { top["ask"] = json!(true); }
    }
    let alerts: Vec<Value> = alerts.into_iter().map(|a| a.1).collect();
    let status = if alerts.is_empty() && closings.is_empty() && rows.is_empty() { "quiet" } else { "report" };
    Ok(json!({ "status": status, "message": format!("{} series checked: {} alert(s), {} back to normal, {} monthly charge(s), {} accepted.", series.len(), alerts.len(), closings.len(), counts.0, counts.1),
        "alerts": alerts, "closings": closings, "rows": rows }))
}

// Act

/// Who created or changed something in the project that day.
fn activity(k: &mut Kit, i: usize, alert: &Value) -> Result<String> {
    let day = cell(&alert["day"]);
    let body = json!({ "resourceNames": [format!("projects/{}", cell(&alert["project"]))], "orderBy": "timestamp desc", "pageSize": 200,
        "filter": format!("log_id(\"cloudaudit.googleapis.com/activity\") AND timestamp >= \"{day}T00:00:00Z\" AND timestamp <= \"{day}T23:59:59Z\"") });
    let log = k.fetch("Read admin activity", "POST", "https://logging.googleapis.com/v2/entries:list", Req { body: Some(body), auth: Some("bearer:GOOGLE_CLOUD_ACCESS_TOKEN"), item: Some(i), soft: true, ..Default::default() })?;
    if !log["error"].is_null() { return Ok("The audit log could not be read.".into()); }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for e in list(&log["entries"]) {
        let p = &e["protoPayload"];
        *counts.entry(format!("{} {}", or(&p["authenticationInfo"]["principalEmail"], "unknown"), cell(&p["methodName"]))).or_default() += 1;
    }
    let mut top: Vec<_> = counts.into_iter().collect();
    top.sort_by_key(|c| std::cmp::Reverse(c.1));
    if top.is_empty() { return Ok("The audit log shows no change in the project that day.".into()); }
    Ok(top.iter().take(3).fold("Changes in the project that day:".into(), |text, (what, n)| format!("{text}\n- {what} ({n})")))
}

/// Follows up the owner's answer for the most expensive case.
fn settle(k: &mut Kit, sheet: &str, c: &Value, accepted: bool) -> Result<()> {
    let (project, service, day, text) = (cell(&c["project"]), cell(&c["service"]), cell(&c["day"]), cell(&c["text"]));
    if accepted {
        let until = day.parse::<NaiveDate>()? + Days::new(k.setting_json("ACCEPT_DAYS", json!(14))?.as_u64().unwrap_or(14));
        let row = json!({ "project": project, "service": service, "until": until.to_string(), "reason": format!("Accepted in Slack for the cost of {day}") });
        k.sheet_append("Accept for two weeks", sheet, "Accepted", &["project", "service", "until", "reason"], &[row])?;
        return Ok(());
    }
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let fields = json!({ "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": format!("Unexpected cost: {service} in {project}"), "description": text });
    let ticket = k.send("Open cost ticket", "POST", &url, Req { body: Some(json!({ "fields": fields })), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    let (mut to, finance) = (cell(&c["email"]), k.setting("FINANCE_EMAIL", "finops@example.com"));
    if to != finance { to += &format!(", {finance}"); }
    k.gmail("Email owner and finance", &to, &format!("Unexpected cloud cost: {service} in {project}"), &format!("{text}\n\nThis was not confirmed as expected, so a ticket was opened: {}", cell(&ticket["key"])))?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let mut alerts = list(&out["alerts"]);
    for (i, a) in alerts.iter_mut().enumerate() { a["text"] = json!(format!("{}\n{}", cell(&a["text"]), activity(k, i, a)?)); }
    // The live program stops while it waits for an answer and is run again, so it asks before it writes anything.
    let case = alerts.iter().find(|a| a["ask"] == true);
    let mut accepted = false;
    if let Some(c) = case {
        let days = k.setting_json("ACCEPT_DAYS", json!(14))?;
        accepted = k.approval("Ask the owner", &cell(&c["channel"]), &format!("{}\n\n{}: is this expected? Approve to accept it for {days} days. Decline to open a ticket.", cell(&c["text"]), cell(&c["team"])))?;
    }
    if out["status"] == "stale" {
        let platform = k.setting("PLATFORM_CHANNEL", "#platform");
        k.slack("Warn about missing data", &platform, &format!(":warning: {}", cell(&out["message"])))?;
    }
    for a in alerts.iter().filter(|a| a["ask"] != true) { k.slack("Post to team", &cell(&a["channel"]), &cell(&a["text"]))?; }
    for c in list(&out["closings"]) { k.slack("Post all clear", &cell(&c["channel"]), &cell(&c["text"]))?; }
    if let Some(c) = case { settle(k, &sheet, c, accepted)?; }
    k.sheet_append("Save high days", &sheet, "Alerts", &["day", "project", "service", "kind", "cost", "expected", "excess", "alertedOn"], &list(&out["rows"]))?;
    k.sheet_append("Log run", &sheet, "Runs", &["ranAt", "status", "summary"], &[json!({ "ranAt": input["now"], "status": out["status"], "summary": out["message"] })])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
