//! Check a leave request against policy, balance and team cover, get the right person's decision and book it.
use adesk::chrono::{Datelike, Days, NaiveDate, Weekday};
use adesk::{automation, encode, json, Deserialize, Kit, Req, Result, Value};

const LOG: [&str; 8] = ["loggedAt", "requestId", "employeeId", "type", "start", "end", "days", "status"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request { request_id: String, employee_id: String, r#type: String, start: String, end: String, half_day: bool }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Policy { r#type: String, notice_days: i64, max_days: i64, needs_balance: bool, needs_approval: bool }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { max_away_share: f64, hr_channel: String }
#[derive(Deserialize)]
struct Input { today: String, request: Request, employees: Vec<Value>, policies: Vec<Policy>, blackouts: Vec<Value>, log: Vec<Value>, holidays: Vec<String>, settings: Settings }

fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn number(v: &Value) -> f64 { v.as_f64().or_else(|| cell(v).trim().parse().ok()).unwrap_or(0.0) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
/// Days are whole or half; write 3 rather than 3.0, as JavaScript does.
fn as_json(n: f64) -> Value { if n.fract() == 0.0 { json!(n as i64) } else { json!(n) } }

// Collect

fn yes(v: &Value) -> bool { *v == true || cell(v).to_lowercase() == "yes" }

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Leave request")?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let country = k.setting("COUNTRY", "US");
    let settings = json!({ "maxAwayShare": k.setting_json("MAX_AWAY_SHARE", json!(0.4))?, "hrChannel": k.setting("HR_CHANNEL", "#people-ops") });
    let employees = k.sheet_rows("Read employees", &sheet, "Employees")?;
    let policies = k.sheet_rows("Read policies", &sheet, "Policies")?;
    let blackouts = k.sheet_rows("Read blackouts", &sheet, "Blackouts")?;
    let log = k.sheet_rows("Read leave log", &sheet, "Leave")?;
    let now = k.now();
    let text = |name: &str| cell(&body[name]);
    let start = text("start");
    let year: String = start.chars().take(4).collect();
    let year = if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) { year } else { now.chars().take(4).collect() };
    let request = json!({ "requestId": text("requestId"), "employeeId": text("employeeId"), "type": text("type").to_lowercase(), "start": start, "end": text("end"), "halfDay": body["halfDay"] == true });
    let holidays = k.fetch("Fetch public holidays", "GET", &format!("https://date.nager.at/api/v3/PublicHolidays/{year}/{country}"), Req::default())?;
    let keep = |v: &Value, key: &str| rows(v).iter().filter(|r| !cell(&r[key]).is_empty()).cloned().collect::<Vec<_>>();
    let policies: Vec<Value> = keep(&policies, "type").iter().map(|p| json!({ "type": p["type"], "noticeDays": number(&p["noticeDays"]) as i64, "maxDays": number(&p["maxDays"]) as i64,
        "needsBalance": yes(&p["needsBalance"]), "needsApproval": yes(&p["needsApproval"]) })).collect();
    let public: Vec<Value> = rows(&holidays).iter().filter(|h| h["global"] == true && rows(&h["types"]).iter().any(|t| t == "Public")).map(|h| h["date"].clone()).collect();
    Ok(json!({ "now": now, "today": now.get(..10), "request": request, "employees": keep(&employees, "employeeId"), "policies": policies,
        "blackouts": keep(&blackouts, "team"), "log": keep(&log, "requestId"), "holidays": public, "settings": settings }))
}

// Decide

fn parse(text: &str) -> Option<NaiveDate> { NaiveDate::parse_from_str(text, "%Y-%m-%d").ok().filter(|d| d.to_string() == text) }
fn counted(row: &Value) -> bool { ["approved", "recorded", "waiting"].iter().any(|s| row["status"] == *s) }
fn overlaps(row: &Value, start: &str, end: &str) -> bool { cell(&row["start"]).as_str() <= end && cell(&row["end"]).as_str() >= start }
fn is_away(log: &[Value], id: &str, day: &str) -> bool {
    log.iter().any(|row| cell(&row["employeeId"]) == id && (row["status"] == "approved" || row["status"] == "recorded") && overlaps(row, day, day))
}

fn working_days(mut day: NaiveDate, end: NaiveDate, holidays: &[String]) -> Vec<String> {
    let mut out = vec![];
    while day <= end {
        if !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) && !holidays.contains(&day.to_string()) { out.push(day.to_string()); }
        let Some(next) = day.checked_add_days(Days::new(1)) else { break };
        day = next;
    }
    out
}

fn policy_checks(data: &Input, employee: &Value, policy: &Policy, working: &[String], days: f64, mine: &[&Value]) -> (Vec<String>, Option<f64>, bool) {
    let r = &data.request;
    let (mut flags, mut remaining, mut needs_hr) = (vec![], None, false);
    if policy.needs_balance {
        let used: f64 = mine.iter().filter(|row| cell(&row["type"]) == r.r#type && cell(&row["start"]).get(..4) == r.start.get(..4)).map(|row| number(&row["days"])).sum();
        let left = number(&employee[format!("{}Days", r.r#type).as_str()]) - used;
        remaining = Some(left);
        if days > left {
            flags.push(format!("needs {days} day(s) but {left} remain"));
            needs_hr = true;
        }
    }
    if !policy.needs_approval { return (flags, remaining, needs_hr); }
    let notice = match (parse(&r.start), parse(&data.today)) { (Some(s), Some(t)) => (s - t).num_days(), _ => 0 };
    if notice < policy.notice_days { flags.push(format!("{notice} day(s) of notice, the policy asks for {}", policy.notice_days)); }
    if days > policy.max_days as f64 { flags.push(format!("{days} working days in one block, above the usual {}", policy.max_days)); }
    let team: Vec<&Value> = data.employees.iter().filter(|e| e["team"] == employee["team"]).collect();
    let limit = data.settings.max_away_share;
    let short: Vec<&str> = working.iter().filter(|d| {
        let away = team.iter().filter(|e| cell(&e["employeeId"]) != r.employee_id && is_away(&data.log, &cell(&e["employeeId"]), d)).count();
        (away + 1) as f64 / team.len() as f64 > limit
    }).map(String::as_str).collect();
    let name = cell(&employee["team"]);
    if !short.is_empty() { flags.push(format!("more than {}% of {name} would be away on {}", adesk::round(limit * 100.0, 0), short.join(", "))); }
    if let Some(b) = data.blackouts.iter().find(|b| (b["team"] == employee["team"] || b["team"] == "*") && overlaps(b, &r.start, &r.end)) {
        flags.push(format!("falls in a blackout period: {}", cell(&b["reason"])));
        needs_hr = true;
    }
    (flags, remaining, needs_hr)
}

/// The manager decides. If the manager is away today, their own manager does; with nobody, HR.
fn find_approver<'a>(data: &'a Input, employee: &Value) -> Option<&'a Value> {
    let person = |id: &Value| data.employees.iter().find(|e| e["employeeId"] == *id && cell(id) != data.request.employee_id);
    let mut approver = person(&employee["managerId"]);
    if let Some(a) = approver.filter(|a| is_away(&data.log, &cell(&a["employeeId"]), &data.today)) {
        approver = person(&a["managerId"]).filter(|e| !is_away(&data.log, &cell(&e["employeeId"]), &data.today));
    }
    approver
}

fn run(input: Value) -> Result<Value> {
    let data: Input = adesk::Deserialize::deserialize(&input)?;
    let r = &data.request;
    let employee = data.employees.iter().find(|e| cell(&e["employeeId"]) == r.employee_id);
    let policy = data.policies.iter().find(|p| p.r#type == r.r#type);
    let range = match (parse(&r.start), parse(&r.end)) { (Some(s), Some(e)) if s <= e => Some((s, e)), _ => None };
    let one_year = range.is_some_and(|(s, e)| s.year() == e.year());
    let working = match range { Some((s, e)) if one_year => working_days(s, e, &data.holidays), _ => vec![] };
    let days = if r.half_day && !working.is_empty() { 0.5 } else { working.len() as f64 };
    let mine: Vec<&Value> = data.log.iter().filter(|row| cell(&row["employeeId"]) == r.employee_id && counted(row)).collect();
    let mut problems: Vec<String> = vec![];
    if employee.is_none() { problems.push(format!("no employee with id {}", r.employee_id)); }
    if policy.is_none() { problems.push(format!("there is no policy for leave type \"{}\"", r.r#type)); }
    if range.is_none() { problems.push("the dates are not valid or end before they start".into()); }
    else if !one_year { problems.push("the request spans two years, so send one request for each year".into()); }
    else if working.is_empty() { problems.push("there are no working days in that range".into()); }
    if r.half_day && r.start != r.end { problems.push("a half day must start and end on the same date".into()); }
    if let Some(c) = mine.iter().find(|row| range.is_some() && overlaps(row, &r.start, &r.end)) {
        problems.push(format!("it overlaps your request {} ({} to {})", cell(&c["requestId"]), cell(&c["start"]), cell(&c["end"])));
    }
    let duplicate = data.log.iter().any(|row| cell(&row["requestId"]) == r.request_id && row["status"] != "invalid");
    let (mut flags, mut remaining, mut needs_hr) = (vec![], None, false);
    if let (false, true, Some(e), Some(p)) = (duplicate, problems.is_empty(), employee, policy) {
        (flags, remaining, needs_hr) = policy_checks(&data, e, p, &working, days, &mine);
    }
    let approver = employee.and_then(|e| find_approver(&data, e));
    let status = if duplicate { "duplicate" } else if !problems.is_empty() { "invalid" } else if policy.is_some_and(|p| p.needs_approval) { "decide" } else { "record" };
    let name = employee.map_or_else(|| r.employee_id.clone(), |e| cell(&e["name"]));
    let span = if r.start == r.end { r.start.clone() } else { format!("{} to {}", r.start, r.end) };
    let mut message = vec![format!("{name}: {} leave, {span} ({days} working day(s))", r.r#type)];
    if let Some(left) = remaining { message.push(format!("Balance before this request: {left} day(s)")); }
    if flags.is_empty() { message.push("No policy checks were raised.".into()); }
    else { message.push("Check:".into()); message.extend(flags.iter().map(|f| format!("- {f}"))); }
    let slack = approver.map(|a| cell(&a["slack"])).filter(|s| !s.is_empty()).unwrap_or_else(|| data.settings.hr_channel.clone());
    let listed = problems.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n");
    Ok(json!({ "status": status, "requestId": r.request_id, "employeeId": r.employee_id, "type": r.r#type, "start": r.start, "end": r.end, "days": as_json(days),
        "remaining": remaining.map(as_json), "needsHr": needs_hr, "problems": problems, "flags": flags, "approver": approver.map_or_else(|| "HR".into(), |a| cell(&a["name"])),
        "approverSlack": slack, "email": employee.map(|e| e["email"].clone()), "name": name,
        "endExclusive": range.and_then(|(_, e)| e.checked_add_days(Days::new(1))).map(|d| d.to_string()), "message": message.join("\n"),
        "problemText": format!("Your leave request {} could not be processed:\n{listed}", r.request_id) }))
}

// Act

fn check_again(out: &Value, fresh: &Value, before: &Value) -> &'static str {
    let mine: Vec<&Value> = rows(fresh).iter().filter(|r| !cell(&r["requestId"]).is_empty() && r["requestId"] != out["requestId"] && r["employeeId"] == out["employeeId"] && counted(r)).collect();
    let (start, end) = (cell(&out["start"]), cell(&out["end"]));
    if mine.iter().any(|r| overlaps(r, &start, &end)) { return "another request now covers some of these dates"; }
    let new: f64 = mine.iter().filter(|r| r["type"] == out["type"] && cell(&r["start"]).get(..4) == start.get(..4) && !rows(before).iter().any(|b| b["requestId"] == r["requestId"]))
        .map(|r| number(&r["days"])).sum();
    if !out["remaining"].is_null() && new > 0.0 && number(&out["days"]) > number(&out["remaining"]) - new { return "the balance was used by another request"; }
    ""
}

struct Ctx { sheet: String, url: String, event: Value, entry: Value }

impl Ctx {
    fn log(&self, k: &mut Kit, step: &str, status: &str) -> Result<()> {
        let mut entry = self.entry.clone();
        entry["status"] = json!(status);
        k.sheet_append(step, &self.sheet, "Leave", &LOG, &[entry])?;
        Ok(())
    }
    fn book(&self, k: &mut Kit, step: &str) -> Result<()> {
        k.send(step, "POST", &self.url, Req { body: Some(self.event.clone()), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })?;
        Ok(())
    }
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let hr = cell(&data["settings"]["hrChannel"]);
    let calendar = k.setting("CALENDAR_ID", "team-leave@example.com");
    let id = cell(&out["requestId"]);
    let (name, start, end, message, email) = (cell(&out["name"]), cell(&out["start"]), cell(&out["end"]), cell(&out["message"]), cell(&out["email"]));
    let event = json!({ "id": format!("lv{}", id.chars().map(|c| format!("{:02x}", c as u32)).collect::<String>()), "summary": format!("{name} away"),
        "start": { "date": start }, "end": { "date": out["endExclusive"] }, "transparency": "transparent" });
    let mut entry = json!({});
    for column in LOG { entry[column] = out[column].clone(); }
    entry["loggedAt"] = data["now"].clone();
    let ctx = Ctx { sheet, url: format!("https://www.googleapis.com/calendar/v3/calendars/{}/events", encode(&calendar)), event, entry };

    if out["status"] == "invalid" {
        k.gmail("Explain the problem", if email.is_empty() { &hr } else { &email }, "Your leave request", &cell(&out["problemText"]))?;
        return ctx.log(k, "Log invalid", "invalid");
    }
    if out["status"] == "duplicate" {
        k.slack("Say it is a repeat", &hr, &format!("Leave request {id} was sent again. It was already handled, so nothing changed."))?;
        return Ok(());
    }
    let slack = cell(&out["approverSlack"]);
    if out["status"] == "record" {
        k.slack("Tell manager about absence", &slack, &format!("{name} is away {start} to {end}. Recorded, no approval needed."))?;
        ctx.book(k, "Mark absence on calendar")?;
        return ctx.log(k, "Log recorded", "recorded");
    }
    let mut approved = k.approval("Ask approver", &slack, &format!("{message}\n\nApprove? Anything else keeps the request open and passes it to HR."))?;
    if approved && out["needsHr"] == true { approved = k.approval("Ask HR", &hr, &format!("{message}\n\nThe manager approved. Approve the exception?"))?; }
    if !approved {
        k.slack("Pass to HR", &hr, &format!("Not approved yet, please take it from here:\n{message}"))?;
        ctx.log(k, "Log waiting", "waiting")?;
        k.gmail("Tell employee it waits", &email, "Your leave request is still open", &format!("Your request {id} is not approved yet. HR will follow up. Please do not book travel until you hear back."))?;
        return Ok(());
    }
    let fresh = k.sheet_rows("Read leave log again", &ctx.sheet, "Leave")?;
    let why = check_again(out, &fresh, &data["log"]);
    if !why.is_empty() {
        k.slack("Report conflict", &hr, &format!("Leave request {id} was approved but not booked: {why}."))?;
        return ctx.log(k, "Log held", "held");
    }
    ctx.book(k, "Add to team calendar")?;
    ctx.log(k, "Log approved", "approved")?;
    k.gmail("Confirm to employee", &email, "Your leave is approved", &format!("Your {} leave from {start} to {end} is approved.", cell(&out["type"])))?;
    let team = k.setting("TEAM_CHANNEL", "#team-availability");
    k.slack("Tell the team", &team, &format!("{name} is away {start} to {end}."))?;
    Ok(())
}

automation!(build_input, run, act);
