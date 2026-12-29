//! Check last week's Harvest time for problems, ask the person first and let payroll decide what to release.
use adesk::chrono::{Datelike, Days, NaiveDate};
use adesk::{automation, json, Deserialize, Kit, Req, Result, Serialize, Value};

const LOG: [&str; 5] = ["weekStart", "userId", "severity", "codes", "hours"];
const SETTINGS: [(&str, i64); 5] = [("dailyMax", 12), ("weeklyLimit", 40), ("mealAfterHours", 5), ("mealMinutes", 30), ("lateDays", 3)];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person { user_id: String, name: String, email: String, manager_slack: String, weekly_hours: f64, exempt: bool, meal_rule: bool }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry { user_id: String, date: String, hours: f64, started: Option<String>, ended: Option<String>, project: String, notes: String, running: bool, created_at: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { daily_max: f64, weekly_limit: f64, meal_after_hours: i64, meal_minutes: i64, late_days: i64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Overtime { user_id: String, week_start: String, hours: f64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Past { user_id: String, week_start: String, severity: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Leave { user_id: String, date: String }
#[derive(Deserialize)]
struct Week { start: String, end: String }
#[derive(Deserialize)]
struct Input { week: Week, truncated: bool, employees: Vec<Person>, entries: Vec<Entry>, leave: Vec<Leave>, overtime: Vec<Overtime>, holidays: Vec<String>, history: Vec<Past>, settings: Settings }
#[derive(Serialize)]
struct Finding { severity: &'static str, code: &'static str, date: String, detail: String }

fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn number(v: &Value) -> f64 { v.as_f64().or_else(|| cell(v).trim().parse().ok()).unwrap_or(0.0) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn as_json(n: f64) -> Value { if n.fract() == 0.0 { json!(n as i64) } else { json!(n) } }
fn day(s: &str) -> Option<NaiveDate> { NaiveDate::parse_from_str(s, "%Y-%m-%d").ok() }
fn shift(s: &str, n: i64) -> String {
    let moved = day(s).and_then(|d| if n >= 0 { d.checked_add_days(Days::new(n as u64)) } else { d.checked_sub_days(Days::new(n.unsigned_abs())) });
    moved.map(|d| d.to_string()).unwrap_or_default()
}

// Collect

fn yes(v: &Value) -> bool { *v == true || cell(v).to_lowercase() == "yes" }

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let today = day(now.get(..10).ok_or("no date")?).ok_or("bad date")?;
    let start = shift(&today.to_string(), -i64::from(today.weekday().num_days_from_monday()) - 7);
    let (end, earlier) = (shift(&start, 6), shift(&start, -7));
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let mut settings = adesk::Map::new();
    for (name, default) in SETTINGS { settings.insert(name.into(), k.setting_json(name, json!(default))?); }
    let history = k.sheet_rows("Read weekly log", &sheet, "Checks")?;
    let employees = k.sheet_rows("Read employees", &sheet, "Employees")?;
    let leave = k.sheet_rows("Read approved leave", &sheet, "LeaveDays")?;
    let overtime = k.sheet_rows("Read overtime approvals", &sheet, "Overtime")?;
    let account = k.setting("HARVEST_ACCOUNT_ID", "100000");
    let agent = k.setting("HARVEST_USER_AGENT", "automation-desk (payroll@example.com)");
    let headers = [("Harvest-Account-Id", account.as_str()), ("user-agent", agent.as_str())];
    let query = [("from", earlier.as_str()), ("to", end.as_str()), ("per_page", "2000")];
    let page = k.fetch("Fetch time entries", "GET", "https://api.harvestapp.com/v2/time_entries", Req { headers: &headers, query: &query, auth: Some("bearer:HARVEST_TOKEN"), ..Default::default() })?;
    let country = k.setting("COUNTRY", "US");
    let holidays = k.fetch("Fetch public holidays", "GET", &format!("https://date.nager.at/api/v3/PublicHolidays/{}/{country}", &start[..4]), Req::default())?;
    let with_user = |v: &Value| rows(v).iter().filter(|r| !cell(&r["userId"]).is_empty()).cloned().collect::<Vec<_>>();
    let history: Vec<Value> = with_user(&history).iter().map(|r| json!({ "weekStart": r["weekStart"], "userId": cell(&r["userId"]), "severity": r["severity"] })).collect();
    let employees: Vec<Value> = with_user(&employees).iter().map(|e| json!({ "userId": cell(&e["userId"]), "name": e["name"], "email": e["email"], "managerSlack": e["managerSlack"],
        "weeklyHours": as_json(number(&e["weeklyHours"])), "exempt": yes(&e["exempt"]), "mealRule": yes(&e["mealRule"]) })).collect();
    let entries: Vec<Value> = rows(&page["time_entries"]).iter().map(|e| json!({ "userId": cell(&e["user"]["id"]), "date": e["spent_date"], "hours": e["hours"], "started": e["started_time"],
        "ended": e["ended_time"], "project": cell(&e["project"]["name"]), "notes": cell(&e["notes"]), "running": e["is_running"] == true, "createdAt": e["created_at"] })).collect();
    let done = history.iter().any(|h| h["weekStart"] == start.as_str());
    let truncated = !page["next_page"].is_null();
    let leave: Vec<Value> = with_user(&leave).iter().map(|l| json!({ "userId": cell(&l["userId"]), "date": l["date"] })).collect();
    let overtime: Vec<Value> = with_user(&overtime).iter().map(|o| json!({ "userId": cell(&o["userId"]), "weekStart": o["weekStart"], "hours": as_json(number(&o["hours"])) })).collect();
    let public: Vec<Value> = rows(&holidays).iter().filter(|h| h["global"] == true && rows(&h["types"]).iter().any(|t| t == "Public")).map(|h| h["date"].clone()).collect();
    Ok(json!({ "now": now, "week": { "start": start, "end": end }, "done": done, "truncated": truncated, "employees": employees, "entries": entries, "leave": leave,
        "overtime": overtime, "holidays": public, "history": history, "settings": settings }))
}

// Decide

fn clock(text: Option<&str>) -> Option<i64> {
    let t = text?.trim().to_lowercase();
    let (body, half) = match t.strip_suffix("am") { Some(b) => (b, Some(0)), None => match t.strip_suffix("pm") { Some(b) => (b, Some(12)), None => (t.as_str(), None) } };
    let (h, m) = body.trim_end().split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 { return None; }
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    Some(half.map_or(h, |add| h % 12 + add) * 60 + m)
}

fn total(rows: &[&Entry]) -> f64 { adesk::round(rows.iter().map(|e| e.hours).sum(), 2) }

fn timed(rows: &[&Entry]) -> Vec<(i64, i64)> {
    let mut spans: Vec<(i64, i64)> = rows.iter().filter_map(|e| Some((clock(e.started.as_deref())?, clock(e.ended.as_deref())?))).filter(|(a, b)| b > a).collect();
    spans.sort_unstable();
    spans
}

fn overlaps(spans: &[(i64, i64)]) -> bool {
    let mut reach = 0;
    spans.iter().any(|&(from, to)| { let hit = from < reach; reach = reach.max(to); hit })
}

fn longest(spans: &[(i64, i64)], meal: i64) -> i64 {
    let (mut best, mut current): (i64, Option<(i64, i64)>) = (0, None);
    for &(from, to) in spans {
        let next = match current { Some((a, b)) if from - b < meal => (a, b.max(to)), _ => (from, to) };
        best = best.max(next.1 - next.0);
        current = Some(next);
    }
    best
}

/// Findings for one day. Returns true when the day ran too long without a meal break.
fn check_day(findings: &mut Vec<Finding>, person: &Person, data: &Input, date: &str, today: &[&Entry], leave: &[&str]) -> bool {
    let s = &data.settings;
    let mut add = |severity, code, detail: String| findings.push(Finding { severity, code, date: date.into(), detail });
    let off_day = day(date).is_some_and(|d| d.weekday().num_days_from_monday() >= 5) || data.holidays.iter().any(|h| h == date);
    if today.is_empty() {
        if !off_day && !leave.contains(&date) && person.weekly_hours >= 35.0 { add("medium", "missing_day", "no time logged on a working day".into()); }
        return false;
    }
    let hours = total(today);
    if today.iter().any(|e| e.running) { add("high", "running_timer", "a timer is still running".into()); }
    if hours > s.daily_max { add("high", "long_day", format!("{hours} hours in one day, above {}", s.daily_max)); }
    if leave.contains(&date) { add("medium", "leave_conflict", format!("{hours} hours logged on a day of approved leave")); }
    else if off_day { add("low", "off_day_work", format!("{hours} hours on a weekend or holiday")); }
    let spans = timed(today);
    if overlaps(&spans) { add("high", "overlap", "two entries cover the same time".into()); }
    let seen: std::collections::HashSet<String> = today.iter().map(|e| format!("{}|{}|{}|{}", e.project, e.notes, e.hours, e.started.as_deref().unwrap_or_default())).collect();
    if seen.len() < today.len() { add("medium", "duplicate", "the same entry appears twice".into()); }
    person.meal_rule && longest(&spans, s.meal_minutes) > s.meal_after_hours * 60
}

fn check(person: &Person, data: &Input, days: &[String]) -> (f64, f64, Vec<Finding>) {
    let (week, s) = (&data.week, &data.settings);
    let every: Vec<&Entry> = data.entries.iter().filter(|e| e.user_id == person.user_id).collect();
    let mine: Vec<&Entry> = every.iter().filter(|e| e.date >= week.start && e.date <= week.end).copied().collect();
    let leave: Vec<&str> = data.leave.iter().filter(|l| l.user_id == person.user_id).map(|l| l.date.as_str()).collect();
    let mut findings = vec![];
    let meal = days.iter().filter(|d| {
        let today: Vec<&Entry> = mine.iter().filter(|e| &e.date == *d).copied().collect();
        check_day(&mut findings, person, data, d, &today, &leave)
    }).count();
    let mut add = |severity, code, detail: String| findings.push(Finding { severity, code, date: String::new(), detail });
    if meal > 0 { add("medium", "no_meal_break", format!("{meal} day(s) with more than {} hours without a {} minute break", s.meal_after_hours, s.meal_minutes)); }
    let hours = total(&mine);
    let approved: f64 = data.overtime.iter().filter(|o| o.user_id == person.user_id && o.week_start == week.start).map(|o| o.hours).sum::<f64>() + 0.0;
    let overtime = if person.exempt { 0.0 } else { adesk::round((hours - s.weekly_limit).max(0.0), 2) };
    if overtime > approved { add("high", "unapproved_overtime", format!("{overtime} overtime hours, {approved} approved")); }
    let signature = |list: &[&Entry], offset: i64| {
        let mut out: Vec<String> = list.iter().map(|e| format!("{}|{}|{}|{}", shift(&e.date, offset), e.project, e.hours, e.started.as_deref().unwrap_or_default())).collect();
        out.sort();
        out
    };
    let previous: Vec<&Entry> = every.iter().filter(|e| e.date < week.start).copied().collect();
    if mine.len() >= 5 && signature(&mine, 0) == signature(&previous, 7) { add("low", "copied_week", "identical to the week before".into()); }
    let late = mine.iter().filter(|e| matches!((day(&e.created_at[..e.created_at.len().min(10)]), day(&e.date)), (Some(c), Some(d)) if (c - d).num_days() > s.late_days)).count();
    if late >= 3 { add("low", "late_entry", format!("{late} entries were added more than {} days after the work", s.late_days)); }
    findings.sort_by_key(|f| match f.severity { "high" => 0, "medium" => 1, _ => 2 });
    (hours, overtime, findings)
}

fn run(input: Value) -> Result<Value> {
    let data: Input = adesk::Deserialize::deserialize(&input)?;
    let (week, s) = (&data.week, &data.settings);
    let days: Vec<String> = (0..7).map(|i| shift(&week.start, i)).collect();
    let (mut people, mut asks, mut digests, mut repeats, mut ready, mut held, mut log) = (vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    let blocked = data.truncated || data.employees.is_empty();
    for person in data.employees.iter().filter(|_| !blocked) {
        let (hours, overtime, findings) = check(person, &data, &days);
        let worst = findings.first().map(|f| f.severity);
        let route = match worst { Some("high") => "review", Some("medium") => "ask", Some(_) => "note", None => "clean" };
        if route == "review" || route == "ask" {
            let mut lines = vec![format!("Hello {},", person.name), String::new(), format!("Please look at these points in your time for {} to {}:", week.start, week.end)];
            lines.extend(findings.iter().filter(|f| f.severity != "low").map(|f| if f.date.is_empty() { format!("- {}", f.detail) } else { format!("- {}: {}", f.date, f.detail) }));
            lines.extend([String::new(), "Correct the entries, or reply to say why they are right. Nothing has been changed, and hours you worked will be paid.".into()]);
            asks.push(json!({ "email": person.email, "subject": format!("Please check your timesheet for {}", week.start), "text": lines.join("\n") }));
        }
        let cutoff = shift(&week.start, -21);
        let past: std::collections::HashSet<&str> = data.history.iter().filter(|h| h.user_id == person.user_id && h.severity == "high" && h.week_start < week.start && h.week_start >= cutoff)
            .map(|h| h.week_start.as_str()).collect();
        if route == "review" && past.len() >= 2 { repeats.push(person.name.clone()); }
        if route == "review" { held.push(person.name.clone()); } else { ready.push(person.name.clone()); }
        log.push(json!({ "weekStart": week.start, "userId": person.user_id, "severity": worst.unwrap_or("none"), "codes": findings.iter().map(|f| f.code).collect::<Vec<_>>().join(", "), "hours": as_json(hours) }));
        people.push(json!({ "userId": person.user_id, "name": person.name, "email": person.email, "managerSlack": person.manager_slack, "route": route, "hours": as_json(hours),
            "overtime": as_json(overtime), "findings": findings }));
    }
    let mut managers: Vec<String> = vec![];
    for p in &people { let m = cell(&p["managerSlack"]); if !managers.contains(&m) { managers.push(m); } }
    for manager in managers {
        let team: Vec<String> = people.iter().filter(|p| p["managerSlack"] == manager.as_str() && p["route"] != "clean").map(|p| {
            let details = rows(&p["findings"]).iter().map(|f| cell(&f["detail"])).collect::<Vec<_>>().join("; ");
            format!("{}, {} h ({}): {details}", cell(&p["name"]), cell(&p["hours"]), cell(&p["route"]))
        }).collect();
        if !team.is_empty() { digests.push(json!({ "channel": manager, "text": format!("Timesheets for week of {}:\n{}", week.start, team.join("\n")) })); }
    }
    let status = if blocked { "blocked" } else if people.iter().any(|p| p["route"] != "clean") { "findings" } else { "clean" };
    let list = |v: &[String]| if v.is_empty() { "nobody".to_string() } else { v.join(", ") };
    let (summary, repeat_text, ready_text) = if blocked {
        let why = if data.truncated { "Harvest returned more than one page of entries" } else { "the employee list is empty" };
        (format!("Timesheet check for {} did not run: {why}.", week.start), String::new(), String::new())
    } else {
        (format!("Week of {}: {} ready for payroll, {} to review ({} h overtime line).", week.start, ready.len(), held.len(), s.weekly_limit),
         format!("Serious timesheet findings in at least 3 of the last 4 weeks: {}.", repeats.join(", ")),
         format!("Ready for payroll, week of {}: {}.\nNeeds review first: {}.\nRelease the ready list to payroll?", week.start, list(&ready), list(&held)))
    };
    Ok(json!({ "status": status, "weekStart": week.start, "weekEnd": week.end, "people": people, "asks": asks, "managerDigests": digests, "repeats": repeats, "ready": ready,
        "held": held, "logRows": log, "summary": summary, "repeatText": repeat_text, "readyText": ready_text }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let payroll = k.setting("PAYROLL_CHANNEL", "#payroll");
    let week = cell(&out["weekStart"]);
    if data["done"] == true {
        k.slack("Say it was checked", &payroll, &format!("The week of {} was already checked. Remove its rows from the Checks tab to run it again.", cell(&data["week"]["start"])))?;
        return Ok(());
    }
    if out["status"] == "blocked" {
        k.slack("Report blocked check", &payroll, &format!(":warning: {}", cell(&out["summary"])))?;
        return Ok(());
    }
    for a in rows(&out["asks"]) { k.gmail("Ask to check entries", &cell(&a["email"]), &cell(&a["subject"]), &cell(&a["text"]))?; }
    for d in rows(&out["managerDigests"]) { k.slack("Send manager digest", &cell(&d["channel"]), &cell(&d["text"]))?; }
    if !rows(&out["repeats"]).is_empty() {
        let hr = k.setting("HR_CHANNEL", "#people-ops");
        k.slack("Tell HR about repeats", &hr, &cell(&out["repeatText"]))?;
    }
    k.sheet_append("Append weekly log", &sheet, "Checks", &LOG, rows(&out["logRows"]))?;
    if k.approval("Ask payroll to release", &payroll, &cell(&out["readyText"]))? {
        let names = |key: &str| { let v = rows(&out[key]).iter().map(cell).collect::<Vec<_>>().join(", "); if v.is_empty() { "nobody".to_string() } else { v } };
        let to = k.setting("PAYROLL_EMAIL", "payroll@example.com");
        k.gmail("Email payroll list", &to, &format!("Timesheets ready, week of {week}"), &format!("{}\nReady: {}\nHeld for review: {}", cell(&out["summary"]), names("ready"), names("held")))?;
    } else {
        k.slack("Say payroll is not released", &payroll, &format!("The list for {week} was not released. Run payroll checks by hand before the deadline."))?;
    }
    Ok(())
}

automation!(build_input, run, act);
