//! Shift swap matching. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Result, Value};
use serde::Deserialize;
use std::collections::HashSet;

const ISO: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'";
const STAFF_SQL: &str = "SELECT id, name, email, slack_id AS \"slackId\", qualifications, max_weekly_hours::float AS \"maxWeeklyHours\" FROM staff WHERE active ORDER BY id";
const OWNER_SQL: &str = "SELECT employee_id AS \"employeeId\" FROM shifts WHERE id = $1";
const MOVE_SQL: &str = "UPDATE shifts SET employee_id = $3 WHERE id = $1 AND employee_id = $2 AND NOT EXISTS (SELECT 1 FROM shifts o WHERE o.employee_id = $3 AND o.starts_at < shifts.ends_at AND o.ends_at > shifts.starts_at) RETURNING id";
const LOG_SQL: &str = "INSERT INTO swap_log (request_id, shift_id, status, cover_id, at) VALUES ($1, $2, $3, NULLIF($4, ''), $5::timestamptz) ON CONFLICT (request_id) DO UPDATE SET status = EXCLUDED.status, cover_id = EXCLUDED.cover_id, at = EXCLUDED.at RETURNING request_id";
const HOUR: i64 = 3600;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, request: Request, shifts: Vec<Shift>, staff: Vec<Person>, unavailable: Vec<Away>, past_swaps: Vec<Swap>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request { request_id: String, employee_id: String, shift_id: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shift { id: String, employee_id: String, start: String, end: String, role: String, requires: Vec<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person { id: String, name: String, email: String, slack_id: String, qualifications: Vec<Qualification>, max_weekly_hours: f64 }

#[derive(Deserialize)]
struct Qualification { code: String, expires: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Away { employee_id: String, start: String, end: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Swap { request_id: String, cover_id: Option<String>, status: String, at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_rest_hours: i64, overtime_hours: f64, max_consecutive_days: i64, min_notice_hours: i64, fairness_days: i64 }

struct Candidate<'a> { person: &'a Person, week: f64, overtime: bool, covers: usize }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let body = k.event("Swap request")?;
    let mut request = json!({});
    for key in ["requestId", "employeeId", "shiftId"] {
        let value = body[key].as_str().map(String::from).unwrap_or_else(|| if body[key].is_null() { String::new() } else { body[key].to_string() });
        if value.is_empty() { return Err("The request needs requestId, employeeId and shiftId".into()); }
        request[key] = json!(value);
    }
    let mut settings = json!({});
    for (key, env, default) in [("minRestHours", "MIN_REST_HOURS", 11), ("overtimeHours", "OVERTIME_HOURS", 40), ("maxConsecutiveDays", "MAX_CONSECUTIVE_DAYS", 6), ("minNoticeHours", "MIN_NOTICE_HOURS", 24), ("fairnessDays", "FAIRNESS_DAYS", 30)] {
        settings[key] = k.setting_json(env, json!(default))?;
    }
    let shifts_sql = format!("SELECT id, employee_id AS \"employeeId\", to_char(starts_at AT TIME ZONE 'UTC', {ISO}) AS start, to_char(ends_at AT TIME ZONE 'UTC', {ISO}) AS \"end\", role, requires FROM shifts WHERE starts_at BETWEEN $1::timestamptz - interval '8 days' AND $1::timestamptz + interval '45 days' ORDER BY starts_at, id");
    let away_sql = format!("SELECT employee_id AS \"employeeId\", to_char(starts_at AT TIME ZONE 'UTC', {ISO}) AS start, to_char(ends_at AT TIME ZONE 'UTC', {ISO}) AS \"end\" FROM unavailability WHERE ends_at >= $1::timestamptz ORDER BY employee_id, starts_at");
    let swaps_sql = format!("SELECT request_id AS \"requestId\", cover_id AS \"coverId\", status, to_char(at AT TIME ZONE 'UTC', {ISO}) AS at FROM swap_log WHERE at >= $1::timestamptz - interval '90 days' OR request_id = $2 ORDER BY at, request_id");
    Ok(json!({ "now": now, "request": request,
        "shifts": k.sql_rows("Read roster", &shifts_sql, &[json!(now)])?,
        "staff": k.sql_rows("Read staff", STAFF_SQL, &[])?,
        "unavailable": k.sql_rows("Read unavailability", &away_sql, &[json!(now)])?,
        "pastSwaps": k.sql_rows("Read swap log", &swaps_sql, &[json!(now), request["requestId"].clone()])?,
        "settings": settings }))
}

// Decide

fn seconds(t: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(t)?.timestamp()) }

fn day_number(t: &str) -> Result<i64> { Ok(seconds(t)?.div_euclid(86400)) }

fn week_of(t: &str) -> Result<i64> { Ok((day_number(t)? + 3).div_euclid(7)) } // weeks start on Monday; day 0 was a Thursday

fn when(s: &Shift) -> String { format!("{} from {} to {} UTC", &s.start[..10], &s.start[11..16], &s.end[11..16]) }

/// Length of the run of worked days that would include the new shift.
fn run_length(days: &HashSet<i64>, day: i64) -> i64 {
    let mut n = 1;
    for step in [-1, 1] {
        let mut d = day + step;
        while days.contains(&d) { n += 1; d += step; }
    }
    n
}

fn ruled_out(person: &Person, shift: &Shift, own: &[&Shift], unavailable: &[Away], cfg: &Settings) -> Result<Option<String>> {
    let date = shift.start.get(..10).ok_or("short date")?;
    for code in &shift.requires {
        if !person.qualifications.iter().any(|q| q.code == *code && q.expires.as_deref().is_none_or(|e| e.is_empty() || e >= date)) { return Ok(Some(format!("no valid {code}"))); }
    }
    let (begin, finish) = (seconds(&shift.start)?, seconds(&shift.end)?);
    let spans = own.iter().map(|s| Ok((seconds(&s.start)?, seconds(&s.end)?))).collect::<Result<Vec<_>>>()?;
    if spans.iter().any(|(a, b)| *a < finish && *b > begin) { return Ok(Some("already working then".into())); }
    for u in unavailable.iter().filter(|u| u.employee_id == person.id) {
        if seconds(&u.start)? < finish && seconds(&u.end)? > begin { return Ok(Some("marked unavailable".into())); }
    }
    let rest = cfg.min_rest_hours * HOUR;
    if spans.iter().any(|(a, b)| (*b <= begin && begin - b < rest) || (*a >= finish && a - finish < rest)) { return Ok(Some(format!("less than {} hours rest", cfg.min_rest_hours))); }
    let days = own.iter().map(|s| day_number(&s.start)).collect::<Result<HashSet<_>>>()?;
    Ok((run_length(&days, day_number(&shift.start)?) > cfg.max_consecutive_days).then(|| format!("more than {} days in a row", cfg.max_consecutive_days)))
}

fn hours(s: &Shift) -> Result<f64> { Ok((seconds(&s.end)? - seconds(&s.start)?) as f64 / HOUR as f64) }

fn run(data: Value) -> Result<Value> {
    let Input { now, request, shifts, staff, unavailable, past_swaps, settings: cfg } = serde_json::from_value(data)?;
    let now = seconds(&now)?;
    let mut out = json!({ "status": "offer", "reason": null, "requestId": request.request_id, "shiftId": request.shift_id, "requester": null, "candidates": [], "excluded": [], "managerText": null, "declinedText": null, "rejectText": null });
    let me = staff.iter().find(|p| p.id == request.employee_id);
    if let Some(me) = me { out["requester"] = json!({ "id": me.id, "name": me.name, "email": me.email }); }
    if past_swaps.iter().any(|p| p.request_id == request.request_id && ["approved", "declined", "escalated", "rejected"].contains(&p.status.as_str())) {
        out["status"] = json!("duplicate");
        return Ok(out);
    }

    let shift = shifts.iter().find(|s| s.id == request.shift_id);
    let checked = match (me, shift) {
        (None, _) => Err("we do not know that employee number"),
        (_, None) => Err("that shift is not on the roster"),
        (Some(me), Some(s)) if s.employee_id != me.id => Err("that shift is not yours"),
        (Some(_), Some(s)) if seconds(&s.start)? <= now => Err("that shift has already started"),
        (Some(me), Some(s)) => Ok((me, s)),
    };
    let (me, shift) = match checked {
        Ok(found) => found,
        Err(problem) => {
            out["status"] = json!("reject");
            out["reason"] = json!(problem);
            out["rejectText"] = json!(format!("Your swap request {} for shift {} could not be taken: {problem}.", request.request_id, request.shift_id));
            return Ok(out);
        }
    };

    let head = format!("Shift swap {}: {} asked to give up the {} shift on {}.", request.request_id, me.name, shift.role, when(shift));
    let to_manager = |mut out: Value, excluded: &[(&Person, String)], reason: String| {
        let ruled = excluded.iter().map(|(p, why)| format!("{}: {why}", p.name)).collect::<Vec<_>>().join("; ");
        out["status"] = json!("manager");
        out["managerText"] = json!(format!("{head} {reason}. {ruled}").trim());
        out["reason"] = json!(reason);
        out
    };
    if seconds(&shift.start)? - now < cfg.min_notice_hours * HOUR {
        return Ok(to_manager(out, &[], format!("It starts in under {} hours, so it is not offered automatically", cfg.min_notice_hours)));
    }

    let (mut eligible, mut excluded) = (Vec::<Candidate>::new(), Vec::<(&Person, String)>::new());
    for p in staff.iter().filter(|p| p.id != me.id) {
        let own: Vec<&Shift> = shifts.iter().filter(|s| s.employee_id == p.id).collect();
        let mut week = hours(shift)?;
        for s in &own {
            if week_of(&s.start)? == week_of(&shift.start)? { week += hours(s)?; }
        }
        let why = ruled_out(p, shift, &own, &unavailable, &cfg)?.or_else(|| (week > p.max_weekly_hours).then(|| format!("would pass {} hours in the week", p.max_weekly_hours)));
        if let Some(why) = why { excluded.push((p, why)); continue; }
        let mut covers = 0;
        for s in past_swaps.iter().filter(|s| s.status == "approved" && s.cover_id.as_deref() == Some(&p.id)) {
            if now - seconds(&s.at)? <= cfg.fairness_days * 86400 { covers += 1; }
        }
        eligible.push(Candidate { person: p, week: round(week, 1), overtime: week > cfg.overtime_hours, covers });
    }
    out["excluded"] = excluded.iter().map(|(p, why)| json!({ "id": p.id, "name": p.name, "why": why })).collect();
    // Nobody on overtime first, then whoever covered least lately, then whoever has the fewest hours.
    eligible.sort_by(|a, b| a.overtime.cmp(&b.overtime).then(a.covers.cmp(&b.covers)).then(a.week.total_cmp(&b.week)).then(a.person.id.cmp(&b.person.id)));
    if eligible.is_empty() { return Ok(to_manager(out, &excluded, "Nobody can cover it within the rules".into())); }

    eligible.truncate(2);
    out["candidates"] = eligible.iter().map(|c| {
        let (p, total) = (c.person, c.week);
        json!({ "id": p.id, "name": p.name, "email": p.email, "slackId": p.slack_id, "weekHours": total, "overtime": c.overtime, "recentCovers": c.covers,
            "ask": format!("Can you take {}'s {} shift on {}? It would bring your week to {total} hours{}.", me.name, shift.role, when(shift), if c.overtime { ", which is overtime" } else { "" }),
            "approve": format!("{head} {} has agreed to cover. Their week becomes {total} hours{}. Move the shift?", p.name, if c.overtime { " (overtime)" } else { "" }) })
    }).collect();
    out["declinedText"] = json!(format!("{head} {} did not accept. Please arrange cover.", eligible.iter().map(|c| c.person.name.as_str()).collect::<Vec<_>>().join(" and ")));
    Ok(out)
}

// Act

fn log(k: &mut Kit, step: &str, status: &str, cover: &str, data: &Value) -> Result<()> {
    let request = &data["request"];
    k.sql_write(step, LOG_SQL, &[request["requestId"].clone(), request["shiftId"].clone(), json!(status), json!(cover), data["now"].clone()])?;
    Ok(())
}

fn escalate(k: &mut Kit, channel: &str, text: &str, data: &Value) -> Result<()> {
    k.slack("Escalate to manager", channel, text)?;
    log(k, "Log escalation", "escalated", "", data)
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("MANAGER_CHANNEL", "#shift-managers");
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let (me, request_id, shift_id) = (&out["requester"], s(&out["requestId"]), s(&out["shiftId"]));
    let subject = format!("Swap request {request_id}");
    if out["status"] == "duplicate" { return Ok(()); }
    if out["status"] == "reject" {
        if me.is_null() { k.slack("Unknown requester", &channel, &s(&out["rejectText"]))?; }
        else { k.gmail("Explain rejection", &s(&me["email"]), &subject, &s(&out["rejectText"]))?; }
        return log(k, "Log rejection", "rejected", "", data);
    }
    if out["status"] == "manager" { return escalate(k, &channel, &s(&out["managerText"]), data); }
    let candidates = list(&out["candidates"], "candidates")?;
    let mut cover = None;
    for (step, c) in ["Ask first colleague", "Ask second colleague"].iter().zip(candidates) {
        if k.approval(step, &s(&c["slackId"]), &s(&c["ask"]))? { cover = Some(c); break; }
    }
    let Some(cover) = cover else { return escalate(k, &channel, &s(&out["declinedText"]), data) };
    let moved_text = format!("Shift swap {request_id}: the roster changed while we were asking. Nothing was moved.");
    let owner = k.sql_rows("Check shift again", OWNER_SQL, &[json!(shift_id)])?;
    if owner[0]["employeeId"] != me["id"] { return escalate(k, &channel, &moved_text, data); }
    if !k.approval("Manager approves", &channel, &s(&cover["approve"]))? {
        k.gmail("Tell requester no", &s(&me["email"]), &subject, &format!("Your manager did not approve the swap. You are still rostered for shift {shift_id}."))?;
        return log(k, "Log refusal", "declined", &s(&cover["id"]), data);
    }
    let moved = k.sql_write("Move shift", MOVE_SQL, &[json!(shift_id), me["id"].clone(), cover["id"].clone()])?;
    if moved.as_array().is_none_or(Vec::is_empty) { return escalate(k, &channel, &moved_text, data); }
    k.gmail("Confirm to requester", &s(&me["email"]), &subject, &format!("{} now has shift {shift_id}. You are no longer rostered for it.", s(&cover["name"])))?;
    k.gmail("Confirm to cover", &s(&cover["email"]), &format!("Shift added: {shift_id}"), &format!("Shift {shift_id} is now yours, in place of {}.", s(&me["name"])))?;
    log(k, "Log swap", "approved", &s(&cover["id"]), data)
}

adesk::automation!(build_input, run, act);
