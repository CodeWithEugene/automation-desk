//! Payroll variance check before approval. See ../README.md.
use adesk::chrono::{Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

const FINDING_COLUMNS: [&str; 6] = ["payrollId", "severity", "employeeId", "code", "message", "loggedAt"];
const SNAPSHOT_COLUMNS: [&str; 3] = ["employeeId", "fingerprint", "checkedAt"];
const LOG_COLUMNS: [&str; 4] = ["signature", "payrollId", "result", "loggedAt"];
const PAGE: usize = 100;

#[derive(Deserialize)]
struct Input { now: String, payroll: Payroll, lines: Vec<Line>, previous: Vec<Previous>, changes: Vec<Change>, accounts: Vec<Account>, snapshot: Vec<Snap>, checked: Vec<String>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payroll { id: String, period_start: String, period_end: String, check_date: String, truncated: bool }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line { employee_id: String, name: String, known: bool, terminated_on: Option<String>, excluded: bool, gross: f64, overtime_hours: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Previous { employee_id: String, gross: f64, name: String, terminated_on: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change { employee_id: String, r#type: String, amount: f64, period_end: String, entered_by: String, approved_by: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account { employee_id: String, id: String, routing: String, last: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snap { employee_id: String, fingerprint: String, checked_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_difference: f64, review_pct: f64, block_pct: f64, total_pct: f64, overtime_hours: f64 }

struct Finding { severity: &'static str, employee: String, name: String, code: &'static str, message: String }

fn finding(severity: &'static str, employee: &str, name: &str, code: &'static str, message: String) -> Finding {
    Finding { severity, employee: employee.into(), name: name.into(), code, message }
}

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }

fn plain(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }

fn number(v: &Value) -> f64 { v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0) }

// Collect

/// The next draft due, and the last processed run on the same pay schedule.
fn choose<'a>(drafts: &'a [Value], processed: &'a [Value], today: &str) -> Option<(&'a Value, &'a Value)> {
    let key = |p: &Value| (plain(&p["check_date"]), plain(&p["payroll_uuid"]));
    let draft = drafts.iter().filter(|p| plain(&p["check_date"]).as_str() >= today).min_by_key(|p| key(p))?;
    let earlier = processed.iter().filter(|p| p["pay_period"]["pay_schedule_uuid"] == draft["pay_period"]["pay_schedule_uuid"] && plain(&p["check_date"]) < plain(&draft["check_date"])).max_by_key(|p| key(p))?;
    Some((draft, earlier))
}

fn get(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)]) -> Result<Value> {
    k.fetch(step, "GET", &format!("https://api.gusto.com/v1{path}"), Req { query, auth: Some("bearer:GUSTO_ACCESS_TOKEN"), ..Default::default() })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let company = k.setting("GUSTO_COMPANY_ID", "company-uuid-example");
    let today = now.get(..10).ok_or("no date")?.to_string();
    let since = (NaiveDate::parse_from_str(&today, "%Y-%m-%d")? - Days::new(100)).to_string();
    let payrolls = format!("/companies/{company}/payrolls");
    let drafts = get(k, "List draft payrolls", &payrolls, &[("processing_statuses", "unprocessed"), ("per", "100")])?;
    let processed = get(k, "List processed payrolls", &payrolls, &[("processing_statuses", "processed"), ("start_date", &since), ("per", "100")])?;
    let chosen = choose(list(&drafts, "drafts")?, list(&processed, "processed")?, &today);
    let id = sheet(k);
    let log = k.sheet_rows("Read check log", &id, "Checks")?;
    let checked: Vec<String> = list(&log, "Checks")?.iter().map(|r| plain(&r["signature"])).filter(|s| !s.is_empty()).collect();
    let Some((next, last)) = chosen else { k.stop("No calculated draft with an earlier run to compare against") };
    let draft = get(k, "Read draft payroll", &format!("{payrolls}/{}", plain(&next["payroll_uuid"])), &[])?;
    let before = get(k, "Read last payroll", &format!("{payrolls}/{}", plain(&last["payroll_uuid"])), &[])?;
    let employees = get(k, "Read employees", &format!("/companies/{company}/employees"), &[("per", "100")])?;
    let changes = k.sheet_rows("Read approved changes", &id, "Changes")?;
    let snapshot = k.sheet_rows("Read bank snapshot", &id, "Banks")?;
    let mut people: HashMap<String, (String, Value)> = HashMap::new();
    for e in list(&employees, "employees")? {
        let gone = e["terminations"].as_array().into_iter().flatten().filter_map(|t| t["effective_date"].as_str()).max();
        let left = if e["terminated"] == true { json!(gone) } else { Value::Null };
        people.insert(plain(&e["uuid"]), (format!("{} {}", plain(&e["first_name"]), plain(&e["last_name"])), left));
    }
    let person = |id: &str| people.get(id).cloned().unwrap_or((String::new(), Value::Null));
    let compensations = list(&draft["employee_compensations"], "draft compensations")?;
    let mut accounts = vec![];
    for c in compensations {
        let employee = plain(&c["employee_uuid"]);
        let found = get(k, "Read bank accounts", &format!("/employees/{employee}/bank_accounts"), &[])?;
        accounts.extend(list(&found, "bank accounts")?.iter().filter(|a| a["employee_uuid"] == *employee).map(|a| json!({ "employeeId": a["employee_uuid"], "id": a["uuid"], "routing": a["routing_number"], "last": a["hidden_account_number"] })));
    }
    let lines: Vec<Value> = compensations.iter().map(|c| {
        let employee = plain(&c["employee_uuid"]);
        let (name, left) = person(&employee);
        let overtime: f64 = c["hourly_compensations"].as_array().into_iter().flatten().filter(|h| plain(&h["name"]).to_lowercase().contains("overtime")).map(|h| number(&h["hours"])).sum();
        json!({ "employeeId": employee, "name": name, "known": people.contains_key(&employee), "terminatedOn": left, "excluded": c["excluded"] == true, "gross": number(&c["gross_pay"]), "overtimeHours": overtime })
    }).collect();
    let previous: Vec<Value> = list(&before["employee_compensations"], "last compensations")?.iter().filter(|c| c["excluded"] != true).map(|c| {
        let (name, left) = person(&plain(&c["employee_uuid"]));
        json!({ "employeeId": c["employee_uuid"], "gross": number(&c["gross_pay"]), "name": name, "terminatedOn": left })
    }).collect();
    let mut settings = json!({});
    for (key, env, default) in [("minDifference", "MIN_DIFFERENCE", 100), ("reviewPct", "REVIEW_PCT", 10), ("blockPct", "BLOCK_PCT", 30), ("totalPct", "TOTAL_PCT", 5), ("overtimeHours", "OVERTIME_HOURS", 40)] {
        settings[key] = k.setting_json(env, json!(default))?;
    }
    let filled = |r: &&Value| !plain(&r["employeeId"]).is_empty();
    Ok(json!({ "now": now,
        "payroll": { "id": next["payroll_uuid"], "periodStart": draft["pay_period"]["start_date"], "periodEnd": draft["pay_period"]["end_date"], "checkDate": draft["check_date"],
            "truncated": compensations.len().max(list(&employees, "employees")?.len()) >= PAGE },
        "lines": lines, "previous": previous,
        "changes": list(&changes, "Changes")?.iter().filter(filled).map(|r| json!({ "employeeId": plain(&r["employeeId"]), "type": plain(&r["type"]), "amount": number(&r["amount"]),
            "periodEnd": plain(&r["periodEnd"]), "enteredBy": plain(&r["enteredBy"]), "approvedBy": plain(&r["approvedBy"]) })).collect::<Vec<_>>(),
        "accounts": accounts,
        "snapshot": list(&snapshot, "Banks")?.iter().filter(filled).map(|r| json!({ "employeeId": r["employeeId"], "fingerprint": r["fingerprint"], "checkedAt": r["checkedAt"] })).collect::<Vec<_>>(),
        "checked": checked, "settings": settings }))
}

// Decide

fn cents(v: f64) -> i64 { (v * 100.0 + 0.5).floor() as i64 }

fn money(c: i64) -> String { format!("{:.2}", c as f64 / 100.0) }

fn or_id<'a>(name: &'a str, id: &'a str) -> &'a str { if name.is_empty() { id } else { name } }

fn run(data: Value) -> Result<Value> {
    let Input { now, payroll, lines, previous, changes, accounts, mut snapshot, checked, settings: cfg } = serde_json::from_value(data)?;
    let mut findings: Vec<Finding> = vec![];
    let for_run: Vec<&Change> = changes.iter().filter(|c| c.period_end == payroll.period_end).collect();
    // A change counts only when a second person approved it.
    let approves = |c: &Change| !c.approved_by.is_empty() && c.approved_by != c.entered_by;
    let has = |employee: &str, kind: &str| for_run.iter().any(|c| approves(c) && c.employee_id == employee && c.r#type == kind);
    let paid: Vec<&Line> = lines.iter().filter(|l| !l.excluded).collect();
    let before: HashMap<&str, i64> = previous.iter().map(|p| (p.employee_id.as_str(), cents(p.gross))).collect();

    if payroll.truncated { findings.push(finding("block", "", "", "truncated", "A list came back at the page limit, so part of the payroll was not checked.".into())); }
    for c in for_run.iter().filter(|c| !approves(c)) {
        let name = lines.iter().find(|l| l.employee_id == c.employee_id).map_or("", |l| &l.name);
        findings.push(finding("review", &c.employee_id, or_id(name, &c.employee_id), "self-approved", format!("The {} change was not approved by a second person, so it explains nothing.", c.r#type)));
    }

    for l in &paid {
        let (employee, gross, name) = (l.employee_id.as_str(), cents(l.gross), or_id(&l.name, &l.employee_id));
        let mut add = |severity, code, message: String| findings.push(finding(severity, employee, name, code, message));
        if !l.known { add("block", "unknown", "Paid, but there is no employee record.".into()); }
        if let Some(left) = l.terminated_on.as_ref().filter(|t| !t.is_empty() && **t < payroll.period_start) {
            if !has(employee, "termination_pay") { add("block", "terminated", format!("Left on {left}, before this pay period, and is still being paid {}.", money(gross))); }
        }
        if gross <= 0 { add("review", "zero", "Included with zero pay.".into()); }
        if l.overtime_hours > cfg.overtime_hours { add("review", "overtime", format!("{} overtime hours in the period.", l.overtime_hours)); }
        let Some(&prev) = before.get(employee) else {
            if !has(employee, "new_hire") { add("block", "new", format!("New on the payroll at {} with no approved hire.", money(gross))); }
            continue;
        };
        let explained: i64 = for_run.iter().filter(|c| approves(c) && c.employee_id == employee && ["raise", "bonus", "unpaid_leave", "other"].contains(&c.r#type.as_str())).map(|c| cents(c.amount)).sum();
        let off = gross - prev - explained;
        if off.abs() > cents(cfg.min_difference) && (off.abs() * 100) as f64 > cfg.review_pct * prev as f64 {
            let note = if explained != 0 { format!(" Approved changes account for {}.", money(explained)) } else { String::new() };
            let severity = if (off.abs() * 100) as f64 > cfg.block_pct * prev as f64 { "block" } else { "review" };
            add(severity, "variance", format!("Gross went from {} to {}; {} is unexplained.{note}", money(prev), money(gross), money(off)));
        }
    }

    for p in &previous {
        let employee = p.employee_id.as_str();
        if cents(p.gross) <= 0 || paid.iter().any(|l| l.employee_id == employee) || has(employee, "unpaid_leave") { continue; }
        if p.terminated_on.as_deref().is_none_or(str::is_empty) { findings.push(finding("review", employee, or_id(&p.name, employee), "missing", format!("Was paid {} last run and is not being paid now.", money(cents(p.gross))))); }
    }

    // Account ids reveal a replaced account; routing plus visible digits reveal two people sharing one.
    let paid_ids: HashSet<&str> = paid.iter().map(|l| l.employee_id.as_str()).collect();
    let mine = |employee: &str| {
        let mut all: Vec<String> = accounts.iter().filter(|a| a.employee_id == employee).map(|a| format!("{}:{}:{}", a.id, a.routing, a.last)).collect();
        all.sort();
        all.join(" ")
    };
    snapshot.sort_by(|a, b| a.checked_at.cmp(&b.checked_at));
    let last: HashMap<&str, &str> = snapshot.iter().map(|s| (s.employee_id.as_str(), s.fingerprint.as_str())).collect();
    for l in &paid {
        let (employee, name) = (l.employee_id.as_str(), or_id(&l.name, &l.employee_id));
        if last.get(employee).is_some_and(|f| *f != mine(employee)) && !has(employee, "bank") {
            findings.push(finding("block", employee, name, "bank-changed", "Bank details changed since the last check with no approved bank change.".into()));
        }
        if accounts.iter().filter(|a| a.employee_id == employee).any(|a| accounts.iter().any(|b| b.employee_id != employee && paid_ids.contains(b.employee_id.as_str()) && b.routing == a.routing && b.last == a.last)) {
            findings.push(finding("review", employee, name, "shared-account", "Routing number and visible account digits match another person on this run.".into()));
        }
    }

    let total: i64 = paid.iter().map(|l| cents(l.gross)).sum();
    let prev_total: i64 = previous.iter().map(|p| cents(p.gross)).sum();
    let change = (prev_total != 0).then(|| round((total - prev_total) as f64 / prev_total as f64 * 100.0, 1));
    if let Some(change) = change.filter(|_| ((total - prev_total).abs() * 100) as f64 > cfg.total_pct * prev_total as f64) {
        findings.push(finding("review", "", "", "total", format!("Total gross moved {change}%, from {} to {}.", money(prev_total), money(total))));
    }

    findings.sort_by_cached_key(|f| format!("{}|{}|{}|{}", u8::from(f.severity != "block"), f.employee, f.code, f.message));
    let signature = [payroll.id.clone(), total.to_string(), paid.len().to_string()].into_iter().chain(findings.iter().map(|f| format!("{}:{}", f.employee, f.code))).collect::<Vec<_>>().join("|");
    let verdict = if findings.iter().any(|f| f.severity == "block") { "blocked" } else if findings.is_empty() { "clean" } else { "review" };
    let moved = change.map(|c| format!(", {c}% on the last run")).unwrap_or_default();
    let mut report = vec![format!("Payroll for {} ({} to {}): {verdict}.", payroll.check_date, payroll.period_start, payroll.period_end), format!("{} people, gross {}{moved}.", paid.len(), money(total))];
    report.extend(findings.iter().map(|f| format!("- [{}] {}{}", f.severity, if f.name.is_empty() { String::new() } else { format!("{}: ", f.name) }, f.message)));
    let status = if checked.contains(&signature) { "unchanged" } else { verdict };
    Ok(json!({ "status": status, "payrollId": payroll.id, "checkDate": payroll.check_date, "signature": signature, "total": total as f64 / 100.0, "previousTotal": prev_total as f64 / 100.0, "changePct": change,
        "findings": findings.iter().map(|f| json!({ "severity": f.severity, "employeeId": f.employee, "name": f.name, "code": f.code, "message": f.message })).collect::<Vec<_>>(),
        "report": report.join("\n"),
        "findingRows": findings.iter().map(|f| json!({ "payrollId": payroll.id, "severity": f.severity, "employeeId": f.employee, "code": f.code, "message": f.message, "loggedAt": now })).collect::<Vec<_>>(),
        "snapshot": paid.iter().map(|l| json!({ "employeeId": l.employee_id, "fingerprint": mine(&l.employee_id), "checkedAt": now })).collect::<Vec<_>>() }))
}

// Act

fn log(k: &mut Kit, step: &str, result: &str, data: &Value, out: &Value) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "Checks", &LOG_COLUMNS, &[json!({ "signature": out["signature"], "payrollId": out["payrollId"], "result": result, "loggedAt": data["now"] })])?;
    Ok(())
}

fn ticket(k: &mut Kit, step: &str, summary: &str, out: &Value) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": out["report"] } });
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    if out["status"] == "unchanged" { return Ok(()); }
    let channel = k.setting("PAYROLL_CHANNEL", "#payroll");
    let (report, date) = (plain(&out["report"]), plain(&out["checkDate"]));
    let id = sheet(k);
    k.sheet_append("Record findings", &id, "Findings", &FINDING_COLUMNS, list(&out["findingRows"], "findingRows")?)?;
    if out["status"] == "blocked" {
        k.slack("Stop the run", &channel, &format!(":octagonal_sign: Do not submit yet.\n{report}"))?;
        let finance = k.setting("FINANCE_EMAIL", "finance@example.com");
        k.gmail("Email finance", &finance, &format!("Payroll {date} is blocked"), &report)?;
        ticket(k, "Open blocker ticket", &format!("Payroll {date} blocked by checks"), out)?;
        return log(k, "Log blocked run", "blocked", data, out);
    }
    if out["status"] == "review" {
        if !k.approval("Second reviewer", &channel, &format!("{report}\n\nHave you checked each line, and may this run be submitted?"))? {
            ticket(k, "Open hold ticket", &format!("Payroll {date} held by reviewer"), out)?;
            return log(k, "Log held run", "held", data, out);
        }
    } else {
        k.slack("Report clean run", &channel, &report)?;
    }
    k.sheet_append("Store bank snapshot", &id, "Banks", &SNAPSHOT_COLUMNS, list(&out["snapshot"], "snapshot")?)?;
    log(k, "Log passed run", "passed", data, out)
}

adesk::automation!(build_input, run, act);
