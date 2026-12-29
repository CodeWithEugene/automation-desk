//! Probation review reminders. See ../README.md.
use adesk::chrono::{Days, Months, NaiveDate};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const LOG_COLUMNS: [&str; 5] = ["key", "employeeId", "stage", "level", "sentOn"];

#[derive(Deserialize)]
struct Input { now: String, employees: Vec<Employee>, leave: Vec<Leave>, reviews: Vec<Review>, reminders: Vec<Reminder>, partners: Vec<Partner>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Employee { id: String, name: String, department: String, hire_date: Option<String>, manager_email: Option<String>, status: String, end_date_override: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Leave { employee_id: String, start: String, end: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Review { employee_id: String, stage: String, outcome: String, submitted_at: String, extended_to: Option<String>, confirmed_in_writing_on: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reminder { key: String, sent_on: String }

#[derive(Deserialize)]
struct Partner { department: String, email: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { track_hires_from: String, probation_months: u32, notice_days: i64, remind_days: i64, urgent_days: i64, midpoint_lead_days: i64, absence_flag_days: i64, repeat_days: i64, hr_lead: String, review_form_url: String }

fn epoch() -> NaiveDate { NaiveDate::default() } // 1970-01-01

fn date(text: &str) -> Result<NaiveDate> { Ok(NaiveDate::parse_from_str(text.get(..10).ok_or("short date")?, "%Y-%m-%d")?) }

fn day(text: &str) -> Result<i64> { Ok((date(text)? - epoch()).num_days()) }

fn iso(n: i64) -> String { (epoch() + Days::new(n.max(0) as u64)).to_string() }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }

/// A missing or empty cell becomes null.
fn text(v: &Value) -> Value { if v.is_null() || v == "" { Value::Null } else { v.clone() } }

fn id_of(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| v.to_string()) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let mut settings = json!({ "trackHiresFrom": k.setting("TRACK_HIRES_FROM", "2026-06-01"), "hrLead": k.setting("HR_LEAD", "hr-lead@example.com"), "reviewFormUrl": k.setting("REVIEW_FORM_URL", "https://forms.example.com/probation") });
    for (key, env, default) in [("probationMonths", "PROBATION_MONTHS", 6), ("noticeDays", "NOTICE_DAYS", 14), ("remindDays", "REMIND_DAYS", 21), ("urgentDays", "URGENT_DAYS", 7),
        ("midpointLeadDays", "MIDPOINT_LEAD_DAYS", 7), ("absenceFlagDays", "ABSENCE_FLAG_DAYS", 20), ("repeatDays", "REPEAT_DAYS", 7)] {
        settings[key] = k.setting_json(env, json!(default))?;
    }
    let base = format!("https://{}.bamboohr.com/api/v1", k.setting("BAMBOO_DOMAIN", "example"));
    let auth = Some("basic:BAMBOOHR_API_KEY:BAMBOOHR_PASSWORD");
    let body = json!({ "title": "Probation", "fields": ["displayName", "department", "hireDate", "supervisorEmail", "status", "customProbationEndDate"] });
    let report = k.fetch("Read employees", "POST", &format!("{base}/reports/custom"), Req { query: &[("format", "json")], body: Some(body), auth, ..Default::default() })?;
    let from = settings["trackHiresFrom"].as_str().unwrap_or_default().to_string();
    let query = [("start", &*from), ("end", now.get(..10).ok_or("no date")?), ("status", "approved")];
    let leave = k.fetch("Read approved leave", "GET", &format!("{base}/time_off/requests"), Req { query: &query, auth, ..Default::default() })?;
    let id = sheet(k);
    let reviews = k.sheet_rows("Read review forms", &id, "Reviews")?;
    let reminders = k.sheet_rows("Read reminder log", &id, "Reminders")?;
    let partners = k.sheet_rows("Read HR partners", &id, "Partners")?;
    let employees: Vec<Value> = list(&report["employees"], "employees")?.iter().map(|e| {
        let hire = if e["hireDate"] == "0000-00-00" { Value::Null } else { text(&e["hireDate"]) };
        json!({ "id": id_of(&e["id"]), "name": e["displayName"], "department": e["department"].as_str().unwrap_or(""), "hireDate": hire,
            "managerEmail": text(&e["supervisorEmail"]), "status": e["status"], "endDateOverride": text(&e["customProbationEndDate"]) })
    }).collect();
    let present = |v: &Value| !v.is_null() && v != "";
    Ok(json!({ "now": now, "employees": employees,
        "leave": list(&leave, "leave")?.iter().filter(|x| present(&x["employeeId"])).map(|x| json!({ "employeeId": id_of(&x["employeeId"]), "start": x["start"], "end": x["end"] })).collect::<Vec<_>>(),
        "reviews": list(&reviews, "reviews")?.iter().filter(|r| present(&r["employeeId"])).map(|r| json!({ "employeeId": id_of(&r["employeeId"]), "stage": r["stage"], "outcome": r["outcome"],
            "submittedAt": r["submittedAt"], "extendedTo": text(&r["extendedTo"]), "confirmedInWritingOn": text(&r["confirmedInWritingOn"]) })).collect::<Vec<_>>(),
        "reminders": list(&reminders, "reminders")?.iter().filter(|r| present(&r["key"])).map(|r| json!({ "key": r["key"], "sentOn": r["sentOn"] })).collect::<Vec<_>>(),
        "partners": list(&partners, "partners")?.iter().filter(|p| present(&p["department"])).map(|p| json!({ "department": p["department"], "email": p["email"] })).collect::<Vec<_>>(),
        "settings": settings }))
}

// Decide

fn run(data: Value) -> Result<Value> {
    let Input { now, employees, leave, reviews, reminders, partners, settings: cfg } = serde_json::from_value(data)?;
    let today = day(&now)?;
    let last_sent = |key: &str| reminders.iter().filter(|r| r.key == key).map(|r| r.sent_on.as_str()).max();
    let [mut mails, mut bookings, mut escalations, mut tickets, mut rows]: [Vec<Value>; 5] = Default::default();
    let (mut flags, mut issues, mut hr_lines) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new());
    let log = |key: &str, id: &str, stage: &str, level: &str| json!({ "key": key, "employeeId": id, "stage": stage, "level": level, "sentOn": iso(today) });

    for e in employees.iter().filter(|e| e.status == "Active") {
        let name = &e.name;
        let Some(hired) = &e.hire_date else { issues.push(format!("{name}: no hire date, so probation cannot be tracked")); continue };
        if *hired < cfg.track_hires_from { continue; }
        let hire = day(hired)?;
        let first = match &e.end_date_override {
            Some(d) => day(d)?,
            None => (date(hired)?.checked_add_months(Months::new(cfg.probation_months)).ok_or("date out of range")? - epoch()).num_days(),
        };
        let mut mine: Vec<&Review> = reviews.iter().filter(|r| r.employee_id == e.id).collect();
        mine.sort_by(|a, b| a.submitted_at.cmp(&b.submitted_at));
        let finals: Vec<&&Review> = mine.iter().filter(|r| r.stage == "final").collect();
        if finals.iter().any(|r| r.outcome == "pass") { continue; }

        // An extension counts only with a later date that was confirmed in writing before the old end date.
        let (mut end, mut notes) = (first, String::new());
        for r in finals.iter().filter(|r| r.outcome == "extend") {
            let new_end = r.extended_to.as_deref().map(day).transpose()?;
            let confirmed = r.confirmed_in_writing_on.as_deref().map(day).transpose()?;
            match (new_end, confirmed) {
                (Some(n), Some(c)) if n > end && c <= end => end = n,
                _ => notes += &format!(" The extension recorded on {} is not valid: it needs a later date, confirmed in writing by {}.", r.submitted_at.get(..10).unwrap_or(""), iso(end)),
            }
        }

        if finals.iter().any(|r| r.outcome == "fail") {
            let key = format!("{}|fail", e.id);
            if last_sent(&key).is_none() {
                tickets.push(json!({ "employeeId": e.id, "summary": format!("Probation not passed: {name}"), "description": format!("The manager recorded that {name} has not passed probation (ends {}). HR runs the meeting, the notice and the letter. Nothing was sent to the employee.", iso(end)) }));
                rows.push(log(&key, &e.id, "final", "fail"));
            }
            continue;
        }

        let mut absent = 0;
        for x in leave.iter().filter(|x| x.employee_id == e.id) { absent += (day(&x.end)?.min(end) - day(&x.start)?.max(hire) + 1).max(0); }
        if absent > cfg.absence_flag_days { flags.push(e.id.clone()); }

        let deadline = end - cfg.notice_days;
        let (left, middle, mut stage) = (deadline - today, hire + (first - hire).div_euclid(2), "final");
        let level = if today > end { "lapsed" }
            else if left < 0 { "critical" }
            else if left <= cfg.urgent_days { "urgent" }
            else if left <= cfg.remind_days { "remind" }
            else {
                if mine.iter().any(|r| r.stage == "midpoint") || today < middle - cfg.midpoint_lead_days || today > middle + 14 { continue; }
                stage = "midpoint";
                "checkin"
            };

        let key = format!("{}|{stage}|{}|{level}", e.id, iso(end));
        let repeats = level == "critical" || level == "lapsed";
        if let Some(before) = last_sent(&key) {
            if !(repeats && today - day(before)? >= cfg.repeat_days) { continue; }
        }

        let leave_note = if absent > cfg.absence_flag_days { format!(" {absent} days of approved leave fall inside the probation period; consider whether an extension is fair.") } else { String::new() };
        let extra = leave_note + &notes;
        let mut sent = false;
        if level != "lapsed" {
            match &e.manager_email {
                None => issues.push(format!("{name}: no manager email, so the {stage} reminder reached nobody")),
                Some(manager) => {
                    let ask = if stage == "midpoint" {
                        format!("Please hold a mid-probation check-in with {name} around {} and record it in the review form.", iso(middle))
                    } else {
                        format!("{name}'s probation ends on {0}. Record your decision (pass, extend or end) by {1}; later than that leaves less than {2} days' notice. An extension must be confirmed to {name} in writing before {0}.", iso(end), iso(deadline), cfg.notice_days)
                    };
                    let late = if level == "critical" { " The decision date has passed and HR has been told." } else { "" };
                    mails.push(json!({ "employeeId": e.id, "to": manager, "subject": format!("Probation {}: {name} ({level})", if stage == "midpoint" { "check-in" } else { "decision" }),
                        "text": format!("{ask}{late}{extra}\n\nReview form: {}", cfg.review_form_url) }));
                    sent = true;
                }
            }
        }
        if let (true, Some(manager)) = (level == "remind", &e.manager_email) {
            bookings.push(json!({ "employeeId": e.id, "date": iso((today + 1).max(deadline - 7)), "attendee": manager, "summary": format!("Probation review: {name}"),
                "description": format!("Decision due {}. Probation ends {}.", iso(deadline), iso(end)) }));
        }
        if level == "urgent" || repeats {
            let line = format!("{}: {name} ({}), probation ends {}, decision due {}.{extra}", level.to_uppercase(), e.department, iso(end), iso(deadline));
            hr_lines.push(line.clone());
            sent = true;
            if repeats {
                let partner = partners.iter().find(|p| p.department == e.department).map_or(&cfg.hr_lead, |p| &p.email);
                let advice = if level == "lapsed" { "The end date has passed with no recorded outcome. Do not assume either a pass or a fail: check the contract and take advice." } else { "Please reach the manager today." };
                escalations.push(json!({ "employeeId": e.id, "to": partner, "subject": format!("Probation {level}: {name}"), "text": format!("{line}\n\n{advice}") }));
            }
        }
        let ticket_key = format!("{}|ticket|{}", e.id, iso(end));
        if level == "lapsed" && last_sent(&ticket_key).is_none() {
            tickets.push(json!({ "employeeId": e.id, "summary": format!("Probation end date passed with no outcome: {name}"),
                "description": format!("Probation ended {}. No pass, fail or valid extension is on record.{notes}", iso(end)) }));
            rows.push(log(&ticket_key, &e.id, "final", "ticket"));
        }
        if sent { rows.push(log(&key, &e.id, stage, level)); }
    }
    hr_lines.extend(issues.iter().cloned());
    let hr_text = (!hr_lines.is_empty()).then(|| std::iter::once(format!("Probation reviews, {}", iso(today))).chain(hr_lines.iter().map(|l| format!("- {l}"))).collect::<Vec<_>>().join("\n"));
    Ok(json!({ "today": iso(today), "managerMails": mails, "bookings": bookings, "escalations": escalations, "tickets": tickets, "hrText": hr_text, "absenceFlags": flags, "issues": issues, "logRows": rows }))
}

// Act

fn act(k: &mut Kit, _data: &Value, out: &Value) -> Result<()> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    for m in list(&out["managerMails"], "managerMails")? { k.gmail("Email manager", &s(&m["to"]), &s(&m["subject"]), &s(&m["text"]))?; }
    let calendar = k.setting("CALENDAR_ID", "hr-reviews@example.com");
    for b in list(&out["bookings"], "bookings")? {
        let body = json!({ "summary": b["summary"], "description": b["description"], "start": { "dateTime": format!("{}T09:00:00Z", s(&b["date"])) },
            "end": { "dateTime": format!("{}T09:30:00Z", s(&b["date"])) }, "attendees": [{ "email": b["attendee"] }] });
        k.send("Book review slot", "POST", &format!("https://www.googleapis.com/calendar/v3/calendars/{calendar}/events?sendUpdates=all"), Req { body: Some(body), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })?;
    }
    for m in list(&out["escalations"], "escalations")? { k.gmail("Email HR partner", &s(&m["to"]), &s(&m["subject"]), &s(&m["text"]))?; }
    for t in list(&out["tickets"], "tickets")? {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": t["summary"], "description": t["description"] } });
        k.send("Open HR ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    if let Some(text) = out["hrText"].as_str() {
        let channel = k.setting("HR_CHANNEL", "#people-ops");
        k.slack("Post HR digest", &channel, text)?;
    }
    let id = sheet(k);
    k.sheet_append("Log reminders", &id, "Reminders", &LOG_COLUMNS, list(&out["logRows"], "logRows")?)?; // last, so a failed run is repeated
    Ok(())
}

adesk::automation!(build_input, run, act);
