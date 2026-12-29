//! Run the month-end close: who can work now, what the ledger says, when it will be finished. See ../README.md.
use adesk::chrono::{DateTime, Datelike, Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

const RUN_COLUMNS: [&str; 7] = ["period", "on", "workday", "done", "tasks", "forecast", "outcome"];
const STATUS_COLUMNS: [&str; 6] = ["period", "taskId", "status", "by", "on", "note"];
const CHECKS: [&str; 4] = ["suspense", "drafts", "bank", "balance"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { period: String, period_end: String, workday: i64, target_workday: i64, tasks: Vec<Task>, evidence: Evidence, lock_date: Option<String>, previous: Option<Previous> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Task { id: String, name: String, owner: String, due_workday: f64, days: f64, depends_on: Vec<String>, check: String, status: String }

#[derive(Deserialize)]
struct Evidence { suspense: f64, difference: f64, drafts: u64, unreconciled: u64 }

#[derive(Deserialize)]
struct Previous { outcome: String, forecast: Option<i64> }

// Collect

fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or("") }
fn number(v: &Value) -> f64 { v.as_f64().or_else(|| text(v).parse().ok()).unwrap_or(0.0) }

fn xero(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)]) -> Result<Value> {
    let tenant = k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID");
    k.fetch(step, "GET", &format!("https://api.xero.com/api.xro/2.0/{path}"), Req { headers: &[("xero-tenant-id", &tenant)], query, auth: Some("bearer:XERO_ACCESS_TOKEN"), ..Default::default() })
}

fn ledger_evidence(k: &mut Kit, end: NaiveDate) -> Result<Value> {
    let (y, m, d) = (end.year(), end.month(), end.day());
    let report = xero(k, "Read trial balance", "Reports/TrialBalance", &[("date", &end.to_string())])?;
    let drafts = xero(k, "Read unapproved invoices", "Invoices", &[("where", &format!("Date<=DateTime({y},{m},{d})")), ("Statuses", "DRAFT,SUBMITTED"), ("page", "1"), ("pageSize", "1000")])?;
    let range = format!("Status==\"AUTHORISED\" AND IsReconciled==false AND Date>=DateTime({y},{m},1) AND Date<=DateTime({y},{m},{d})");
    let bank = xero(k, "Read bank transactions", "BankTransactions", &[("where", &range), ("page", "1"), ("pageSize", "1000")])?;
    // Cells: account, debit, credit, debit for the year, credit for the year.
    let accounts: Vec<(&str, f64)> = list(&report["Reports"][0]["Rows"]).iter().flat_map(|s| list(&s["Rows"])).filter(|r| r["RowType"] == "Row")
        .map(|r| (text(&r["Cells"][0]["Value"]), number(&r["Cells"][3]["Value"]) - number(&r["Cells"][4]["Value"]))).collect();
    let code = format!("({})", k.setting("SUSPENSE_CODE", "850"));
    Ok(json!({ "suspense": round(accounts.iter().filter(|(n, _)| n.ends_with(&code)).map(|(_, b)| b).sum(), 2), "difference": round(accounts.iter().map(|(_, b)| b).sum(), 2),
        "drafts": list(&drafts["Invoices"]).len(), "unreconciled": list(&bank["BankTransactions"]).iter().filter(|b| b["IsReconciled"] != true).count() }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let today: NaiveDate = now.get(..10).ok_or("no date")?.parse()?;
    let region = k.setting("REGION", "GB-ENG");
    let url = format!("https://date.nager.at/api/v3/PublicHolidays/{}/{}", today.year(), k.setting("COUNTRY", "GB"));
    let holidays = k.fetch("Read public holidays", "GET", &url, Req::default())?;
    let off: HashSet<&str> = list(&holidays).iter().filter(|h| list(&h["types"]).contains(&json!("Public")) && (h["global"] == true || list(&h["counties"]).contains(&json!(region)))).map(|h| text(&h["date"])).collect();
    let works = |d: NaiveDate| d.weekday().num_days_from_monday() < 5 && !off.contains(d.to_string().as_str());
    if !works(today) { k.stop("Not a working day"); }
    let workday = (1..=today.day()).filter(|n| today.with_day(*n).is_some_and(works)).count();
    let end = today - Days::new(u64::from(today.day()));
    let period = end.format("%Y-%m").to_string();

    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let log = k.sheet_rows("Read run log", &sheet, "Runs")?;
    let runs: Vec<&Value> = list(&log).iter().filter(|r| r["period"] == period.as_str()).collect();
    if runs.iter().any(|r| r["outcome"] == "closed") { k.stop(&format!("{period} is already closed")); }
    let listed = k.sheet_rows("Read task list", &sheet, "Tasks")?;
    let changes = k.sheet_rows("Read task status", &sheet, "Status")?;
    // The last row counts.
    let status: HashMap<&str, &str> = list(&changes).iter().filter(|r| r["period"] == period.as_str()).map(|r| (text(&r["taskId"]), text(&r["status"]))).collect();
    let evidence = ledger_evidence(k, end)?;
    let organisation = xero(k, "Read lock date", "Organisation", &[])?;
    let lock = text(&organisation["Organisations"][0]["PeriodLockDate"]).strip_prefix("/Date(").and_then(|s| s.split(['+', ')']).next()?.parse().ok())
        .and_then(DateTime::from_timestamp_millis).map(|d| d.date_naive().to_string());
    let tasks: Vec<Value> = list(&listed).iter().filter(|t| !text(&t["id"]).is_empty()).map(|t| json!({ "id": t["id"], "name": t["name"], "owner": text(&t["owner"]),
        "dueWorkday": number(&t["dueWorkday"]), "days": number(&t["days"]), "dependsOn": text(&t["dependsOn"]).split(',').map(str::trim).filter(|d| !d.is_empty()).collect::<Vec<_>>(),
        "check": text(&t["check"]), "status": if status.get(text(&t["id"])) == Some(&"done") { "done" } else { "open" } })).collect();
    let previous = runs.last().map(|r| json!({ "outcome": r["outcome"], "forecast": Some(number(&r["forecast"])).filter(|f| *f != 0.0).map(|f| f as i64) }));
    Ok(json!({ "now": now, "today": today.to_string(), "period": period, "periodEnd": end.to_string(), "workday": workday, "targetWorkday": k.setting_json("TARGET_WORKDAY", json!(5))?,
        "tasks": tasks, "evidence": evidence, "lockDate": lock, "previous": previous }))
}

// Decide

/// What the ledger says about a task that somebody calls done. None means that nothing speaks against it.
fn objection(check: &str, e: &Evidence) -> Option<String> {
    match check {
        "suspense" if e.suspense.abs() >= 0.005 => Some(format!("the suspense account still holds {:.2}", e.suspense)),
        "drafts" if e.drafts > 0 => Some(format!("{} invoice(s) or bill(s) dated in the period are still draft or awaiting approval", e.drafts)),
        "bank" if e.unreconciled > 0 => Some(format!("{} bank transaction(s) in the period are not reconciled", e.unreconciled)),
        "balance" if e.difference.abs() >= 0.005 => Some(format!("the trial balance is out by {:.2}", e.difference)),
        _ => None,
    }
}

/// Orders tasks so that each comes after everything it depends on. Tasks in a loop never get a place.
fn in_order(tasks: &[Task]) -> Vec<&Task> {
    let (mut placed, mut has, mut grew) = (vec![], HashSet::new(), true);
    while grew {
        grew = false;
        for t in tasks {
            if !has.contains(&t.id) && t.depends_on.iter().all(|d| has.contains(d)) { placed.push(t); has.insert(&t.id); grew = true; }
        }
    }
    placed
}

fn plan_errors(tasks: &[Task]) -> Vec<String> {
    if tasks.is_empty() { return vec!["the Tasks tab is empty".into()]; }
    let mut errors = vec![];
    for (i, t) in tasks.iter().enumerate() {
        if tasks[..i].iter().any(|o| o.id == t.id) { errors.push(format!("{} is listed twice", t.id)); }
        if t.owner.is_empty() { errors.push(format!("{} has no owner", t.id)); }
        if t.days <= 0.0 || t.due_workday < 1.0 { errors.push(format!("{} needs a duration above 0 and a due workday from 1", t.id)); }
        if !t.check.is_empty() && !CHECKS.contains(&t.check.as_str()) { errors.push(format!("{} names the unknown check \"{}\"", t.id, t.check)); }
        errors.extend(t.depends_on.iter().filter(|d| !tasks.iter().any(|o| o.id == **d)).map(|d| format!("{} waits for {d}, which does not exist", t.id)));
    }
    if errors.is_empty() {
        let placed: HashSet<&String> = in_order(tasks).iter().map(|t| &t.id).collect();
        let stuck: Vec<&str> = tasks.iter().filter(|t| !placed.contains(&t.id)).map(|t| t.id.as_str()).collect();
        if !stuck.is_empty() { errors.push(format!("these tasks wait for each other: {}", stuck.join(", "))); }
    }
    errors
}

/// The day on which the last task ends, and the tasks that set it.
fn forecast_close<'a>(open: &[&'a Task], workday: i64) -> (Option<i64>, Vec<&'a str>) {
    let mut end: HashMap<&str, f64> = HashMap::new();
    let mut after: HashMap<&str, f64> = open.iter().map(|t| (t.id.as_str(), 0.0)).collect();
    for t in open {
        let start = t.depends_on.iter().filter_map(|d| end.get(d.as_str())).copied().fold((workday - 1) as f64, f64::max);
        end.insert(&t.id, round(start + t.days, 2));
    }
    for t in open.iter().rev() {
        let tail = round(after[t.id.as_str()] + t.days, 2);
        for d in &t.depends_on { if let Some(a) = after.get_mut(d.as_str()) { *a = a.max(tail); } }
    }
    let last = end.values().copied().fold(0.0, f64::max);
    let critical = open.iter().map(|t| t.id.as_str()).filter(|i| round(end[i] + after[i], 2) >= last).collect();
    ((!open.is_empty()).then_some(last.ceil() as i64), critical)
}

fn run(data: Value) -> Result<Value> {
    let Input { period, period_end, workday, target_workday: target, tasks, evidence, lock_date, previous } = serde_json::from_value(data)?;
    let errors = plan_errors(&tasks);
    let head = format!("Close of {period}, workday {workday} (target {target})");
    if !errors.is_empty() {
        return Ok(json!({ "stage": "plan", "doneCount": 0, "taskCount": tasks.len(), "forecast": null, "critical": [], "reopened": [], "owners": [], "escalate": false, "escalation": "",
            "board": format!("{head}: the task list cannot be used.\n- {}", errors.join("\n- ")) }));
    }

    let order = in_order(&tasks);
    let (mut finished, mut reasons, mut reopened) = (HashSet::new(), HashMap::new(), vec![]);
    for t in order.iter().filter(|t| t.status == "done") {
        let early: Vec<&str> = t.depends_on.iter().map(String::as_str).filter(|d| !finished.contains(d)).collect();
        match objection(&t.check, &evidence).or_else(|| (!early.is_empty()).then(|| format!("it was signed off before {}", early.join(", ")))) {
            Some(reason) => {
                reopened.push(json!({ "taskId": t.id, "name": t.name, "owner": t.owner, "reason": reason }));
                reasons.insert(t.id.as_str(), reason);
            }
            None => { finished.insert(t.id.as_str()); }
        }
    }

    let open: Vec<&Task> = order.iter().copied().filter(|t| !finished.contains(t.id.as_str())).collect();
    let (forecast, critical) = forecast_close(&open, workday);
    let locked = lock_date.as_ref().is_some_and(|d| *d >= period_end);
    let signed = previous.as_ref().is_some_and(|p| p.outcome == "signed off" || p.outcome == "waiting for lock");
    let late_by = |t: &Task| (workday as f64 - t.due_workday).max(0.0);
    let (ready, waiting): (Vec<&Task>, Vec<&Task>) = open.iter().partition(|t| t.depends_on.iter().all(|d| finished.contains(d.as_str())));
    let describe = |t: &Task| {
        let mut marks = vec![format!("due workday {}", t.due_workday)];
        if late_by(t) > 0.0 { marks.push(format!("{} day(s) late", late_by(t))); }
        if critical.contains(&t.id.as_str()) { marks.push("sets the closing date".into()); }
        if let Some(reason) = reasons.get(t.id.as_str()) { marks.push(format!("reopened: {reason}")); }
        format!("- {} {}: {}", t.id, t.name, marks.join(", "))
    };

    let mut names: Vec<&str> = vec![];
    for t in &ready { if !names.contains(&t.owner.as_str()) { names.push(&t.owner); } }
    let owners: Vec<Value> = names.iter().map(|owner| {
        let mine: Vec<&Task> = ready.iter().copied().filter(|t| t.owner == *owner).collect();
        let blocked: Vec<String> = open.iter().filter(|t| t.owner != *owner && t.depends_on.iter().any(|d| mine.iter().any(|m| m.id == *d))).map(|t| format!("{} ({})", t.name, t.owner)).collect();
        let mut lines = vec![format!("You can work on these tasks now for the close of {period}:")];
        lines.extend(mine.iter().map(|t| describe(t)));
        if !blocked.is_empty() { lines.extend([String::new(), format!("Waiting for you: {}.", blocked.join(", "))]); }
        lines.extend([String::new(), "Add a row with status \"done\" in the Status tab when you finish one.".into()]);
        json!({ "owner": owner, "taskIds": mine.iter().map(|t| &t.id).collect::<Vec<_>>(), "text": lines.join("\n") })
    }).collect();

    let stuck: Vec<&str> = ready.iter().filter(|t| critical.contains(&t.id.as_str()) && late_by(t) >= 2.0).map(|t| t.id.as_str()).collect();
    let slipped = forecast.is_some_and(|f| f > target && previous.as_ref().and_then(|p| p.forecast) != Some(f));
    let escalate = slipped || !stuck.is_empty();
    let day = forecast.unwrap_or(0);
    let mut escalation = vec![format!("The close of {period} is heading for workday {day}. The target is {target}."), "These tasks set the date:".into()];
    escalation.extend(open.iter().filter(|t| critical.contains(&t.id.as_str())).map(|t| format!("- {} {}, {}, {} day(s)", t.id, t.name, t.owner, t.days)));
    if !stuck.is_empty() { escalation.push(format!("Late by 2 days or more: {}.", stuck.join(", "))); }

    let mut board = vec![format!("{head}: {} of {} tasks done.{}", finished.len(), tasks.len(), if open.is_empty() { String::new() } else { format!(" Forecast: workday {day}.") })];
    if let (true, false, Some(lock)) = (locked, open.is_empty(), &lock_date) { board.push(format!("The books are already locked to {lock}, but tasks are open.")); }
    if !ready.is_empty() { board.push("Can be done now:".into()); }
    board.extend(ready.iter().map(|t| format!("{} ({})", describe(t), t.owner)));
    if !waiting.is_empty() { board.push("Waiting:".into()); }
    board.extend(waiting.iter().map(|t| format!("- {} {}: needs {}", t.id, t.name, t.depends_on.iter().map(String::as_str).filter(|d| !finished.contains(d)).collect::<Vec<_>>().join(", "))));
    let stage = if !open.is_empty() { "working" } else if locked { "closed" } else if signed { "lock" } else { "signoff" };
    Ok(json!({ "stage": stage, "doneCount": finished.len(), "taskCount": tasks.len(), "forecast": forecast, "critical": critical, "reopened": reopened, "owners": owners, "escalate": escalate,
        "board": board.join("\n"), "escalation": if escalate { escalation.join("\n") } else { String::new() } }))
}

// Act

fn log(k: &mut Kit, step: &str, data: &Value, out: &Value, outcome: &str) -> Result<()> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append(step, &sheet, "Runs", &RUN_COLUMNS, &[json!({ "period": data["period"], "on": data["today"], "workday": data["workday"], "done": out["doneCount"], "tasks": out["taskCount"], "forecast": out["forecast"], "outcome": outcome })])?;
    Ok(())
}

fn ask_for_lock(k: &mut Kit, data: &Value, controller: &str) -> Result<()> {
    let period = text(&data["period"]);
    k.gmail("Ask to set the lock date", controller, &format!("Please lock {period} in Xero"),
        &format!("The close of {period} is signed off. Please set the lock date in Xero to {}. The next run reads the lock date and marks the period as closed.", text(&data["periodEnd"])))?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (channel, controller) = (k.setting("SLACK_CHANNEL", "#month-end"), k.setting("CONTROLLER_EMAIL", "controller@example.com"));
    let (period, board) = (text(&data["period"]), text(&out["board"]));
    match text(&out["stage"]) {
        "plan" => { k.gmail("Report plan errors", &controller, &format!("The close plan for {period} has errors"), board)?; }
        "closed" => {
            k.slack("Announce the close", &channel, &format!(":lock: {period} is closed and locked on workday {}. The target was workday {}.", data["workday"], data["targetWorkday"]))?;
            log(k, "Log close", data, out, "closed")?;
        }
        "lock" => {
            ask_for_lock(k, data, &controller)?;
            log(k, "Log missing lock", data, out, "waiting for lock")?;
        }
        "signoff" => {
            if k.approval("Ask for sign-off", &channel, &format!("{board}\nThe ledger checks agree. Controller, do you sign off {period}?"))? {
                log(k, "Log sign-off", data, out, "signed off")?;
                ask_for_lock(k, data, &controller)?;
            } else {
                k.slack("Report no sign-off", &channel, &format!("{period} was not signed off. Reopen the task that needs work in the Status tab. The question comes back on the next working day."))?;
                log(k, "Log no sign-off", data, out, "not signed off")?;
            }
        }
        _ => {
            k.slack("Post the board", &channel, board)?;
            let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
            for r in list(&out["reopened"]) {
                k.sheet_append("Reopen task", &sheet, "Status", &STATUS_COLUMNS, &[json!({ "period": period, "taskId": r["taskId"], "status": "reopened", "by": "close tracker", "on": data["today"], "note": r["reason"] })])?;
            }
            for o in list(&out["owners"]) {
                k.gmail("Email owner", text(&o["owner"]), &format!("Month-end close {period}: {} task(s) for you today", list(&o["taskIds"]).len()), text(&o["text"]))?;
            }
            if out["escalate"] == true { k.gmail("Email controller", &controller, &format!("The close of {period} is heading for workday {}", out["forecast"]), text(&out["escalation"]))?; }
            log(k, "Log working day", data, out, "working")?;
        }
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
