//! Find a panel and a time for one interview, ask the recruiter, re-check the calendars, then book.
use adesk::chrono::DateTime;
use adesk::{automation, encode, json, Deserialize, Kit, Req, Result, Serialize, Value};

const CALENDAR: &str = "https://www.googleapis.com/calendar/v3";
const LOG: [&str; 7] = ["loggedAt", "applicationId", "stage", "status", "start", "interviewers", "eventId"];
const SETTINGS: [(&str, i64); 7] = [("noticeHours", 24), ("horizonDays", 10), ("bufferMinutes", 15), ("stepMinutes", 30), ("candidateStartHour", 9), ("candidateEndHour", 18), ("maxOptions", 3)];

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Person { email: String, name: String, skills: Vec<String>, utc_offset_minutes: i64, start_hour: i64, end_hour: i64, daily_cap: usize, weekly_cap: usize, #[serde(skip)] week: usize }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stage { duration_minutes: i64, skills: Vec<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate { email_ok: bool, utc_offset_minutes: i64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request { application_id: String, job_id: String, stage: String, candidate: Candidate }
#[derive(Deserialize)]
struct Span { start: String, end: String }
#[derive(Deserialize)]
struct Booked { start: String, interviewers: Vec<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { notice_hours: i64, horizon_days: i64, buffer_minutes: i64, step_minutes: i64, candidate_start_hour: i64, candidate_end_hour: i64, max_options: usize }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, request: Request, stage: Option<Stage>, interviewers: Vec<Person>, busy: std::collections::HashMap<String, Vec<Span>>, calendar_errors: Vec<String>, booked: Vec<Booked>, settings: Settings }
#[derive(Serialize)]
struct Seat { skill: String, email: String, name: String }

fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn int(v: &Value) -> i64 { v.as_i64().or_else(|| cell(v).trim().parse().ok()).unwrap_or(0) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn seconds(iso: &str) -> i64 { DateTime::parse_from_rfc3339(iso).map(|d| d.timestamp()).unwrap_or(0) }
fn minutes(iso: &str) -> i64 { seconds(iso).div_euclid(60) }
fn stamp(m: i64, pattern: &str) -> String { DateTime::from_timestamp(m * 60, 0).map(|d| d.format(pattern).to_string()).unwrap_or_default() }
fn iso(m: i64) -> String { stamp(m, "%Y-%m-%dT%H:%M:00Z") }

// Collect

fn split(v: &Value) -> Vec<String> { cell(v).split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect() }

fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    !local.is_empty() && domain.len() > 2 && domain[1..domain.len() - 1].contains('.') && !domain.contains('@') && !email.chars().any(|c| c.is_whitespace() || ",;<>\"".contains(c))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Schedule request")?;
    let mut settings = adesk::Map::new();
    for (name, default) in SETTINGS { settings.insert(name.into(), k.setting_json(name, json!(default))?); }
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let stages = k.sheet_rows("Read stage plan", &sheet, "Stages")?;
    let people = k.sheet_rows("Read interviewers", &sheet, "Interviewers")?;
    let all = k.sheet_rows("Read booking log", &sheet, "Bookings")?;
    let now = k.now();

    let (app, job, stage_name) = (cell(&body["applicationId"]), cell(&body["jobId"]), cell(&body["stage"]));
    let stage = rows(&stages).iter().find(|s| cell(&s["jobId"]) == job && cell(&s["stage"]) == stage_name)
        .map(|s| (int(&s["durationMinutes"]), split(&s["skills"])));
    let interviewers: Vec<Value> = rows(&people).iter().filter(|p| !cell(&p["email"]).is_empty() && stage.as_ref().is_some_and(|(_, need)| split(&p["skills"]).iter().any(|s| need.contains(s))))
        .map(|p| json!({ "email": p["email"], "name": p["name"], "skills": split(&p["skills"]), "utcOffsetMinutes": int(&p["utcOffsetMinutes"]), "startHour": int(&p["startHour"]),
            "endHour": int(&p["endHour"]), "dailyCap": int(&p["dailyCap"]), "weeklyCap": int(&p["weeklyCap"]) })).collect();
    let log: Vec<&Value> = rows(&all).iter().filter(|r| !cell(&r["applicationId"]).is_empty()).collect();
    let mine: Vec<&&Value> = log.iter().filter(|r| cell(&r["applicationId"]) == app && cell(&r["stage"]) == stage_name).collect();
    let existing = mine.iter().rev().find(|r| r["status"] == "booked" || r["status"] == "cancelled");
    let attempt = mine.iter().filter(|r| r["status"] == "cancelled").count();
    let event_id = format!("iv{}", format!("{app}|{stage_name}|{attempt}").chars().map(|c| format!("{:02x}", c as u32)).collect::<String>());
    let email = cell(&body["candidate"]["email"]).trim().to_string();
    let name = cell(&body["candidate"]["name"]);
    let request = json!({ "applicationId": body["applicationId"], "jobId": body["jobId"], "stage": body["stage"],
        "candidate": { "name": name, "email": email, "emailOk": valid_email(&email), "utcOffsetMinutes": int(&body["candidate"]["utcOffsetMinutes"]) } });
    let booked: Vec<Value> = log.iter().filter(|r| r["status"] == "booked" && !log.iter().any(|c| c["status"] == "cancelled" && c["eventId"] == r["eventId"]))
        .map(|r| json!({ "start": r["start"], "interviewers": split(&r["interviewers"]) })).collect();
    let first = minutes(&now);
    let items: Vec<Value> = interviewers.iter().map(|p| json!({ "id": p["email"] })).collect();
    let query = json!({ "timeMin": iso(first), "timeMax": iso(first + int(&settings["horizonDays"]) * 1440), "items": items });

    if let Some(r) = existing.filter(|r| r["status"] == "booked") {
        let channel = k.setting("RECRUITING_CHANNEL", "#recruiting");
        k.slack("Say it is booked", &channel, &format!("Application {app} already has a {stage_name} interview at {}. Cancel it in the Bookings tab before booking again.", cell(&r["start"])))?;
        k.stop("Already booked");
    }
    let calendars = k.fetch("Fetch free busy", "POST", &format!("{CALENDAR}/freeBusy"), Req { body: Some(query.clone()), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })?;
    let (mut errors, mut busy) = (vec![], adesk::Map::new());
    for p in &interviewers {
        let email = cell(&p["email"]);
        let entry = &calendars["calendars"][email.as_str()];
        if entry.is_null() || !rows(&entry["errors"]).is_empty() { errors.push(p["email"].clone()); }
        busy.insert(email, if entry["busy"].is_array() { entry["busy"].clone() } else { json!([]) });
    }
    Ok(json!({ "now": now, "request": request, "stage": stage.map(|(d, s)| json!({ "durationMinutes": d, "skills": s })), "interviewers": interviewers, "busy": busy,
        "calendarErrors": errors, "booked": booked, "settings": settings, "eventId": event_id, "query": query }))
}

// Decide

fn local_text(m: i64, offset: i64) -> String {
    let a = offset.abs();
    format!("{} (UTC{}{:02}:{:02})", stamp(m + offset, "%Y-%m-%d %H:%M"), if offset < 0 { '-' } else { '+' }, a / 60, a % 60)
}

fn day_of(m: i64, offset: i64) -> i64 { (m + offset).div_euclid(1440) }
fn week_of(day: i64) -> i64 { (day + 3).div_euclid(7) }

fn in_hours(t: i64, length: i64, offset: i64, from: i64, to: i64) -> bool {
    let day = day_of(t, offset);
    let start = t + offset - day * 1440;
    (1..=5).contains(&(day + 4).rem_euclid(7)) && start >= from * 60 && start + length <= to * 60
}

/// One different person per skill, least loaded first.
fn fill_seats(seats: &[(usize, &str, Vec<&Person>)], taken: &mut Vec<String>) -> Option<Vec<(usize, String, Person)>> {
    let Some(((order, skill, people), rest)) = seats.split_first() else { return Some(vec![]) };
    for &person in people {
        if taken.contains(&person.email) { continue; }
        taken.push(person.email.clone());
        let others = fill_seats(rest, taken);
        taken.pop();
        if let Some(mut panel) = others {
            panel.push((*order, skill.to_string(), person.clone()));
            return Some(panel);
        }
    }
    None
}

fn find_options(data: &Input, stage: &Stage, usable: &[&Person]) -> Vec<Value> {
    let (s, offset, length) = (&data.settings, data.request.candidate.utc_offset_minutes, stage.duration_minutes);
    let step = s.step_minutes.max(1);
    let mut t = (minutes(&data.now) + s.notice_hours * 60 + step - 1).div_euclid(step) * step;
    let last = minutes(&data.now) + s.horizon_days * 1440;
    let mut best: Vec<(i64, i64, usize, Vec<(usize, String, Person)>)> = vec![];
    while t + length <= last {
        if in_hours(t, length, offset, s.candidate_start_hour, s.candidate_end_hour) {
            let mut free: Vec<Person> = usable.iter().filter(|p| in_hours(t, length, p.utc_offset_minutes, p.start_hour, p.end_hour)
                && !data.busy.get(&p.email).into_iter().flatten().any(|b| minutes(&b.start) < t + length + s.buffer_minutes && minutes(&b.end) > t - s.buffer_minutes))
                .filter_map(|p| {
                    let day = day_of(t, p.utc_offset_minutes);
                    let days: Vec<i64> = data.booked.iter().filter(|b| b.interviewers.contains(&p.email)).map(|b| day_of(minutes(&b.start), p.utc_offset_minutes)).collect();
                    let week = days.iter().filter(|d| week_of(**d) == week_of(day)).count();
                    (week < p.weekly_cap && days.iter().filter(|d| **d == day).count() < p.daily_cap).then(|| Person { week, ..(*p).clone() })
                }).collect();
            free.sort_by(|a, b| (a.week, &a.email).cmp(&(b.week, &b.email)));
            let mut seats: Vec<(usize, &str, Vec<&Person>)> = stage.skills.iter().enumerate().map(|(i, k)| (i, k.as_str(), free.iter().filter(|p| p.skills.contains(k)).collect())).collect();
            seats.sort_by_key(|x| (x.2.len(), x.0));
            if let Some(panel) = fill_seats(&seats, &mut vec![]) {
                let (load, day) = (panel.iter().map(|p| p.2.week).sum::<usize>(), day_of(t, offset));
                match best.iter_mut().find(|b| b.0 == day) {
                    None => best.push((day, t, load, panel)),
                    Some(b) if load < b.2 => *b = (day, t, load, panel),
                    _ => {}
                }
            }
        }
        t += step;
    }
    best.into_iter().take(s.max_options).map(|(_, t, load, mut panel)| {
        panel.sort_by_key(|p| p.0);
        let seats: Vec<Seat> = panel.into_iter().map(|(_, skill, p)| Seat { skill, email: p.email, name: p.name }).collect();
        json!({ "startUtc": iso(t), "endUtc": iso(t + length), "candidateTime": local_text(t, offset), "load": load, "panel": seats })
    }).collect()
}

fn run(input: Value) -> Result<Value> {
    let data: Input = adesk::Deserialize::deserialize(&input)?;
    let r = &data.request;
    let warnings: Vec<String> = data.calendar_errors.iter().map(|e| format!("The calendar of {e} cannot be read, so they are left out")).collect();
    let usable: Vec<&Person> = data.interviewers.iter().filter(|p| !data.calendar_errors.contains(&p.email)).collect();
    let missing: Vec<&str> = data.stage.iter().flat_map(|s| &s.skills).filter(|k| !usable.iter().any(|p| p.skills.contains(k))).map(String::as_str).collect();
    let mut reasons: Vec<String> = vec![];
    match &data.stage {
        None => reasons.push(format!("there is no stage plan for {} {}", r.job_id, r.stage)),
        Some(s) if s.skills.is_empty() => reasons.push("the stage plan lists no skills".into()),
        _ => {}
    }
    if !missing.is_empty() { reasons.push(format!("no interviewer with a readable calendar covers: {}", missing.join(", "))); }
    if !r.candidate.email_ok { reasons.push("the candidate has no valid email address".into()); }
    let options = match &data.stage { Some(s) if reasons.is_empty() => find_options(&data, s, &usable), _ => vec![] };
    let status = if !reasons.is_empty() { "blocked" } else if options.is_empty() { "no_slot" } else { "proposed" };
    let head = format!("{} interview for application {}", r.stage, r.application_id);
    let mut lines = vec![match status {
        "proposed" => format!("{head}. Book the first option that is still free?"),
        "no_slot" => format!("No common time for the {head} in {} days.", data.settings.horizon_days),
        _ => format!("Cannot schedule the {head}: {}.", reasons.join("; ")),
    }];
    for (i, o) in options.iter().enumerate() {
        let who = rows(&o["panel"]).iter().map(|p| format!("{} ({})", cell(&p["name"]), cell(&p["skill"]))).collect::<Vec<_>>().join(", ");
        lines.push(format!("{}. {} for the candidate, with {who}", i + 1, cell(&o["candidateTime"])));
    }
    lines.extend(warnings.iter().map(|w| format!("Note: {w}.")));
    Ok(json!({ "status": status, "applicationId": r.application_id, "stage": r.stage, "options": options, "reasons": reasons, "warnings": warnings, "message": lines.join("\n") }))
}

// Act

struct Ctx { sheet: String, channel: String, now: String, app: String, stage: String, event_id: String }

impl Ctx {
    fn log(&self, k: &mut Kit, step: &str, status: &str, start: Option<&str>, who: Option<&str>) -> Result<()> {
        k.sheet_append(step, &self.sheet, "Bookings", &LOG, &[json!({ "loggedAt": self.now, "applicationId": self.app, "stage": self.stage, "status": status, "start": start, "interviewers": who, "eventId": self.event_id })])?;
        Ok(())
    }
    fn not_booked(&self, k: &mut Kit, step: &str, text: &str) -> Result<()> {
        k.slack(step, &self.channel, text)?;
        self.log(k, "Log not booked", "not_booked", None, None)
    }
}

fn pick<'a>(options: &'a [Value], calendars: &Value, now: &str, data: &Value) -> Option<&'a Value> {
    let pad = int(&data["settings"]["bufferMinutes"]) * 60;
    let earliest = seconds(now) + int(&data["settings"]["noticeHours"]) * 3600;
    options.iter().find(|o| {
        let (start, end) = (seconds(&cell(&o["startUtc"])), seconds(&cell(&o["endUtc"])));
        start >= earliest && rows(&o["panel"]).iter().all(|p| {
            let entry = &calendars[cell(&p["email"]).as_str()];
            !entry.is_null() && rows(&entry["errors"]).is_empty() && !rows(&entry["busy"]).iter().any(|b| seconds(&cell(&b["start"])) < end + pad && seconds(&cell(&b["end"])) > start - pad)
        })
    })
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let ctx = Ctx { sheet: k.setting("SHEET_ID", "YOUR_SHEET_ID"), channel: k.setting("RECRUITING_CHANNEL", "#recruiting"), now: cell(&data["now"]),
        app: cell(&out["applicationId"]), stage: cell(&out["stage"]), event_id: cell(&data["eventId"]) };
    let (app, stage, message) = (ctx.app.clone(), ctx.stage.clone(), cell(&out["message"]));
    let (name, email) = (cell(&data["request"]["candidate"]["name"]), cell(&data["request"]["candidate"]["email"]));

    if out["status"] == "blocked" {
        k.slack("Report blocked request", &ctx.channel, &format!(":warning: {message}"))?;
        return Ok(());
    }
    if out["status"] == "no_slot" {
        k.gmail("Ask candidate for times", &email, &format!("Finding a time for your {stage} interview"),
            &format!("Hello {name},\n\nWe could not find a shared time yet. Please reply with a few times that suit you over the next two weeks, with your time zone."))?;
        let fields = json!({ "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
            "summary": format!("Find a time by hand: {stage} for {app}"),
            "description": { "type": "doc", "version": 1, "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": message }] }] } });
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/3/issue";
        k.send("Open scheduling task", "POST", &url, Req { body: Some(json!({ "fields": fields })), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
        return Ok(());
    }
    if !k.approval("Ask recruiter", &ctx.channel, &message)? {
        return ctx.not_booked(k, "Report no approval", &format!("Nothing was booked for {app}: no approval. Schedule it by hand or send the request again."));
    }
    let fresh = k.fetch("Recheck free busy", "POST", &format!("{CALENDAR}/freeBusy"), Req { body: Some(data["query"].clone()), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })?;
    let now = k.now();
    let Some(slot) = pick(rows(&out["options"]), &fresh["calendars"], &now, data) else {
        return ctx.not_booked(k, "Report slot taken", &format!("All proposed times for {app} were taken or too close by the time of approval. Send the request again."));
    };
    let mut attendees: Vec<Value> = rows(&slot["panel"]).iter().map(|p| json!({ "email": p["email"] })).collect();
    attendees.push(json!({ "email": email }));
    let event = json!({ "id": ctx.event_id, "summary": format!("{stage} interview ({app})"), "start": { "dateTime": slot["startUtc"] }, "end": { "dateTime": slot["endUtc"] },
        "guestsCanSeeOtherGuests": false, "attendees": attendees,
        "conferenceData": { "createRequest": { "requestId": ctx.event_id, "conferenceSolutionKey": { "type": "hangoutsMeet" } } } });
    let url = format!("{CALENDAR}/calendars/{}/events?conferenceDataVersion=1&sendUpdates=all", encode(&k.setting("CALENDAR_ID", "primary")));
    let created = k.send("Create calendar event", "POST", &url, Req { body: Some(event), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })
        .unwrap_or_else(|e| json!({ "error": e.to_string() }));
    if cell(&created["id"]).is_empty() {
        return ctx.not_booked(k, "Report booking failure", &format!(":warning: Google Calendar did not create the {stage} event for {app}. Check the calendar before retrying."));
    }
    k.gmail("Email candidate", &email, &format!("Your {stage} interview"),
        &format!("Hello {name},\n\nYour interview is set for {}. You will also get a calendar invitation with the video link. If the time does not work, reply to this email.", cell(&slot["candidateTime"])))?;
    let panel = rows(&slot["panel"]);
    let names = panel.iter().map(|p| cell(&p["name"])).collect::<Vec<_>>().join(", ");
    let emails = panel.iter().map(|p| cell(&p["email"])).collect::<Vec<_>>().join(", ");
    let start = cell(&slot["startUtc"]);
    k.slack("Tell the panel", &ctx.channel, &format!("Booked {stage} for {app} at {start}: {names}."))?;
    ctx.log(k, "Log booking", "booked", Some(&start), Some(&emails))
}

automation!(build_input, run, act);
