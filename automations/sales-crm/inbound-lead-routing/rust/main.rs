//! Give each inbound lead to the right rep and check that somebody calls. See ../README.md.
use adesk::chrono::{DateTime, SecondsFormat, Utc};
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, thread, time::Duration};

const HUBSPOT: &str = "https://api.hubapi.com/crm/v3";
const HUBSPOT_AUTH: Option<&str> = Some("bearer:HUBSPOT_ACCESS_TOKEN");
const COLUMNS: [&str; 7] = ["loggedAt", "outcome", "email", "contactId", "ownerId", "dueAt", "reason"];
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, lead: Lead, contact: Option<Contact>, company: Option<Company>, reps: Vec<Rep>, active_owner_ids: Vec<String>, assignments: Vec<Assignment>, settings: Settings }

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Lead { email: String, domain: String, free_mail: bool, first_name: String, last_name: String, company: String, country: String, employees: Option<u64>, interest: String, message: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contact { id: String, owner_id: Option<String>, stage: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Company { id: String, owner_id: Option<String>, employees: Option<u64>, stage: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rep { owner_id: String, name: String, slack_id: String, segment: String, countries: Vec<String>, weight: f64, max_leads: usize, active: bool, away: bool }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Assignment { email: String, contact_id: String, owner_id: String, assigned_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    hot_interests: Vec<String>, hot_minutes: i64, normal_minutes: i64, enterprise_employees: u64, window_days: i64, repeat_hours: i64, utc_offset_minutes: i64, open_hour: i64, close_hour: i64,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>> { v[key].as_array().ok_or_else(|| format!("{key} is not a list").into()) }
/// Sheets and forms deliver numbers as numbers or as text.
fn word(v: &Value) -> String { v.as_str().map(|s| s.trim().to_string()).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn whole(v: &Value) -> Option<u64> { Some(word(v)).filter(|s| s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse().ok()) }
fn filled(v: &Value) -> Option<&str> { v.as_str().filter(|s| !s.is_empty()) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn ms(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis()) }
fn iso(t: i64) -> Result<String> { Ok(DateTime::<Utc>::from_timestamp_millis(t).ok_or("bad time")?.to_rfc3339_opts(SecondsFormat::Millis, true)) }
fn link(kind: u32, to: &Value) -> Value { json!({ "to": { "id": to }, "types": [{ "associationCategory": "HUBSPOT_DEFINED", "associationTypeId": kind }] }) }
fn hubspot(k: &mut Kit, step: &str, method: &str, path: &str, body: Value) -> Result<Value> {
    k.send(step, method, &format!("{HUBSPOT}/objects/{path}"), Req { body: Some(body), auth: HUBSPOT_AUTH, ..Default::default() })
}

// Collect

fn valid_email(email: &str) -> bool {
    let parts: Vec<&str> = email.split('@').collect();
    let [user, domain] = parts[..] else { return false };
    !user.is_empty() && !email.contains(char::is_whitespace) && domain.char_indices().any(|(i, c)| c == '.' && i > 0 && i + 1 < domain.len())
}

fn find(k: &mut Kit, step: &str, kind: &str, prop: &str, value: &str, props: &[&str], limit: u32) -> Result<Vec<Value>> {
    let body = json!({ "filterGroups": [{ "filters": [{ "propertyName": prop, "operator": "EQ", "value": value }] }], "properties": props, "limit": limit });
    let found = k.fetch(step, "POST", &format!("{HUBSPOT}/objects/{kind}/search"), Req { body: Some(body), auth: HUBSPOT_AUTH, ..Default::default() })?;
    Ok(list(&found, "results")?.clone())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let form = k.event("Form submitted")?;
    let own = k.setting_json("OWN_DOMAINS", json!(["ourcompany.example"]))?;
    let free = k.setting_json("FREE_DOMAINS", json!(["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "icloud.com", "proton.me"]))?;
    let email = word(&form["email"]).to_lowercase();
    let domain = email.split('@').nth(1).unwrap_or_default().to_string();
    let has = |names: &Value| names.as_array().is_some_and(|n| n.iter().any(|d| *d == *domain));
    let reject = if !word(&form["fax"]).is_empty() { "hidden field filled in" } else if !valid_email(&email) { "invalid email" } else if has(&own) { "our own domain" } else { "" };
    let id = sheet(k);
    if !reject.is_empty() {
        k.sheet_append("Log rejected", &id, "Rejected", &["loggedAt", "email", "reason"], &[json!({ "loggedAt": now, "email": email, "reason": reject })])?;
        k.stop(&format!("Lead rejected: {reject}"));
    }
    let interest = Some(word(&form["interest"]).to_lowercase()).filter(|i| !i.is_empty()).unwrap_or("general".into());
    let lead = Lead { free_mail: has(&free), first_name: word(&form["firstname"]), last_name: word(&form["lastname"]), company: word(&form["company"]), country: word(&form["country"]).to_uppercase(),
        employees: whole(&form["employees"]), interest, message: word(&form["message"]), email, domain };

    let contacts = find(k, "Find contact", "contacts", "email", &lead.email, &["email", "hubspot_owner_id", "lifecyclestage"], 1)?;
    let companies = find(k, "Find company", "companies", "domain", &lead.domain, &["name", "hubspot_owner_id", "numberofemployees", "lifecyclestage"], 10)?;
    let owners = k.fetch("List owners", "GET", &format!("{HUBSPOT}/owners?limit=100"), Req { auth: HUBSPOT_AUTH, ..Default::default() })?;
    if !owners["paging"]["next"].is_null() { return Err("More than 100 HubSpot owners: add paging, or active owners look as if they had left".into()); }
    let reps = k.sheet_rows("Read reps", &id, "Reps")?;
    let log = k.sheet_rows("Read assignments", &id, "Assignments")?;
    let calendar = encode(&k.setting("AWAY_CALENDAR_ID", "sales-away@example.com"));
    let until = iso(ms(&now)? + 60000)?;
    let events = k.fetch("Read away calendar", "GET", &format!("https://www.googleapis.com/calendar/v3/calendars/{calendar}/events"),
        Req { query: &[("timeMin", &now), ("timeMax", &until), ("singleEvents", "true")], auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })?;

    let emails: Vec<(String, String)> = list(&owners, "results")?.iter().map(|o| (word(&o["id"]), text(o, "email").to_lowercase())).collect();
    let away: Vec<String> = list(&events, "items")?.iter().map(|e| text(&e["creator"], "email").to_lowercase()).collect();
    let company = companies.iter().find(|c| filled(&c["properties"]["hubspot_owner_id"]).is_some()).or(companies.first());
    let reps: Vec<Value> = reps.as_array().into_iter().flatten().map(|r| {
        let owner = word(&r["ownerId"]);
        let email = emails.iter().find(|(id, _)| *id == owner).map(|(_, e)| e);
        json!({ "ownerId": owner, "name": r["name"], "slackId": r["slackId"], "segment": r["segment"], "countries": text(r, "countries").split(',').map(|c| c.trim().to_uppercase()).collect::<Vec<_>>(),
            "weight": word(&r["weight"]).parse::<f64>().unwrap_or(0.0), "maxLeads": whole(&r["maxLeads"]).unwrap_or(0), "active": email.is_some(), "away": email.is_some_and(|e| away.contains(e)) })
    }).collect();
    let log: Vec<Value> = log.as_array().into_iter().flatten().filter(|a| a["outcome"] == "assigned" || a["outcome"] == "moved")
        .map(|a| json!({ "email": a["email"], "contactId": word(&a["contactId"]), "ownerId": word(&a["ownerId"]), "assignedAt": a["loggedAt"] })).collect();
    Ok(json!({
        "now": now, "lead": lead,
        "contact": contacts.first().map(|c| json!({ "id": c["id"], "ownerId": filled(&c["properties"]["hubspot_owner_id"]), "stage": filled(&c["properties"]["lifecyclestage"]) })),
        "company": company.map(|c| json!({ "id": c["id"], "ownerId": filled(&c["properties"]["hubspot_owner_id"]), "employees": whole(&c["properties"]["numberofemployees"]), "stage": filled(&c["properties"]["lifecyclestage"]) })),
        "reps": reps, "activeOwnerIds": emails.iter().map(|(id, _)| id).collect::<Vec<_>>(), "assignments": log,
        "settings": { "hotInterests": k.setting_json("HOT_INTERESTS", json!(["demo", "pricing"]))?, "hotMinutes": k.setting_json("HOT_MINUTES", json!(15))?, "normalMinutes": k.setting_json("NORMAL_MINUTES", json!(60))?,
            "enterpriseEmployees": k.setting_json("ENTERPRISE_EMPLOYEES", json!(200))?, "windowDays": k.setting_json("WINDOW_DAYS", json!(14))?, "repeatHours": k.setting_json("REPEAT_HOURS", json!(24))?,
            "utcOffsetMinutes": k.setting_json("UTC_OFFSET_MINUTES", json!(180))?, "openHour": k.setting_json("OPEN_HOUR", json!(8))?, "closeHour": k.setting_json("CLOSE_HOUR", json!(17))? } }))
}

// Decide

fn slack_safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

/// Counts response minutes only while the office is open, Monday to Friday, in a fixed offset from UTC.
fn due_at(now: i64, minutes: i64, cfg: &Settings) -> Result<String> {
    let opening = |mut t: i64| loop {
        let day = t.div_euclid(DAY);
        let weekday = (day + 4) % 7; // 1970-01-01 was a Thursday, and 0 is Sunday
        if weekday != 0 && weekday != 6 && t < day * DAY + cfg.close_hour * HOUR { return t.max(day * DAY + cfg.open_hour * HOUR); }
        t = (day + 1) * DAY;
    };
    let offset = cfg.utc_offset_minutes * 60000;
    let (mut t, mut left) = (opening(now + offset), minutes * 60000);
    loop {
        let close = t.div_euclid(DAY) * DAY + cfg.close_hour * HOUR;
        if t + left <= close { return iso(t + left - offset); }
        left -= close - t;
        t = opening(close);
    }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, lead, contact, company, reps, active_owner_ids, assignments, settings: cfg } = serde_json::from_value(data)?;
    let now = ms(&now)?;
    let company = company.filter(|_| !lead.free_mail); // gmail.com is not an employer
    let log = assignments.iter().map(|a| Ok((a, ms(&a.assigned_at)?))).collect::<Result<Vec<_>>>()?;
    let within = |t: i64, span: i64| (0..=span).contains(&(now - t));
    let by_id = |id: &str| reps.iter().find(|r| r.owner_id == id);
    let employees = lead.employees.or(company.as_ref().and_then(|c| c.employees));
    let segment = if employees.is_some_and(|e| e >= cfg.enterprise_employees) { "enterprise" } else { "smb" };

    // Least loaded first. Equal load goes to whoever has waited longest.
    let load = |r: &Rep| log.iter().filter(|(a, t)| a.owner_id == r.owner_id && within(*t, cfg.window_days * DAY)).count();
    let last = |r: &Rep| log.iter().filter(|(a, _)| a.owner_id == r.owner_id).map(|(_, t)| *t).max().unwrap_or(0).max(0);
    let suited: Vec<&Rep> = reps.iter().filter(|r| r.active && r.weight > 0.0 && (r.segment == "all" || r.segment == segment) && r.countries.iter().any(|c| c == "*" || *c == lead.country)).collect();
    let mut pool: Vec<&Rep> = suited.iter().copied().filter(|r| !r.away && load(r) < r.max_leads).collect();
    let score = |r: &Rep| (load(r) + 1) as f64 / r.weight;
    pool.sort_by(|a, b| score(a).total_cmp(&score(b)).then(last(a).cmp(&last(b))).then(a.owner_id.cmp(&b.owner_id)));

    // A moved lead has two rows with the same time, and the later row names who has it now.
    let mut repeats: Vec<_> = log.iter().rev().filter(|(a, t)| a.email == lead.email && within(*t, cfg.repeat_hours * HOUR) && by_id(&a.owner_id).is_some_and(|r| r.active && !r.away)).collect();
    repeats.sort_by_key(|(_, t)| Reverse(*t));
    let repeat = repeats.first().map(|(a, _)| *a);
    let contact_owner = contact.as_ref().and_then(|c| c.owner_id.as_deref());
    let owned = if contact_owner.is_some() { "contact" } else { "company" };
    let owner_id = contact_owner.or(company.as_ref().and_then(|c| c.owner_id.as_deref()));

    let place = |unknown: &str| if lead.country.is_empty() { unknown.to_string() } else { lead.country.clone() };
    let full = suited.iter().filter(|r| !r.away && load(r) >= r.max_leads).count();
    let nobody = format!("no free {segment} rep for {} ({} away, {full} at their limit)", place("an unknown country"), suited.iter().filter(|r| r.away).count());
    let (mut route, mut keep_owner, mut record_owner, mut worker) = ("assign", false, None, None);
    let reason;
    if let Some((a, r)) = repeat.and_then(|a| Some((a, by_id(&a.owner_id)?))) {
        (route, worker, record_owner) = ("repeat", Some(r), Some(a.owner_id.as_str()));
        reason = "the same person wrote again".to_string();
    } else if let Some(owner) = owner_id.and_then(by_id).filter(|o| o.active) {
        (keep_owner, record_owner) = (true, owner_id);
        let name = &owner.name;
        if !owner.away {
            worker = Some(owner);
            reason = format!("{name} already owns this {owned}");
        } else if let Some(cover) = pool.iter().copied().find(|r| r.owner_id != owner.owner_id) {
            worker = Some(cover);
            reason = format!("{name} owns this {owned} but is away, so {} covers and {name} stays the owner", cover.name);
        } else {
            route = "manager";
            reason = format!("{name} owns this {owned} but is away, and there is {nobody}");
        }
    } else if let Some(id) = owner_id.filter(|id| active_owner_ids.iter().any(|a| a == id)) {
        (route, keep_owner, record_owner) = ("manager", true, Some(id));
        reason = format!("HubSpot owner {id} has this {owned} but is not on the Reps tab");
    } else {
        let left = if owner_id.is_some() { "the previous owner has left, and " } else { "" };
        if let Some(first) = pool.first().copied() {
            (worker, record_owner) = (Some(first), Some(first.owner_id.as_str()));
            reason = format!("{left}{} is the least loaded {segment} rep for {} ({} of {} leads in {} days)", first.name, place("any country"), load(first), first.max_leads, cfg.window_days);
        } else {
            route = "manager";
            reason = format!("{left}there is {nobody}");
        }
    }

    let worker_id = worker.map(|w| w.owner_id.as_str());
    let backup = pool.iter().copied().find(|r| route == "assign" && Some(r.owner_id.as_str()) != worker_id && Some(r.owner_id.as_str()) != record_owner);
    let hot = cfg.hot_interests.contains(&lead.interest);
    let due = due_at(now, if hot { cfg.hot_minutes } else { cfg.normal_minutes }, &cfg)?;
    let mut name = [lead.first_name.as_str(), &lead.last_name].into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" ");
    if name.is_empty() { name = lead.email.clone(); }
    let mut facts = vec![lead.email.clone(), place("country unknown"), employees.map_or("size unknown".into(), |e| format!("{e} employees"))];
    let stages = [contact.as_ref().and_then(|c| c.stage.as_deref()), company.as_ref().and_then(|c| c.stage.as_deref())];
    if stages.contains(&Some("customer")) { facts.push("existing customer".into()); }
    let at_company = |c: String, open: &str, close: &str| if lead.company.is_empty() { String::new() } else { format!("{open}{c}{close}") };
    let mut about = format!("{}{} ({})", slack_safe(&name), at_company(slack_safe(&lead.company), " at ", ""), slack_safe(&facts.join(", ")));
    if !lead.message.is_empty() {
        let quote: String = lead.message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
        about += &format!("\n> {}", slack_safe(&quote));
    }
    let until = format!("{} UTC", due[..16].replace('T', " "));
    let (interest, why) = (&lead.interest, slack_safe(&reason));
    let message = match (route, worker) {
        ("repeat", Some(w)) => format!("<@{}> your lead wrote again: {about}", w.slack_id),
        (_, Some(w)) => format!("<@{}> new {interest} request: {about}\nWhy you: {why}\nPlease make contact before {until}", w.slack_id),
        _ => format!(":raising_hand: This {interest} request has no rep: {about}\nWhy: {why}"),
    };
    let late = worker.map(|w| format!("{} has not finished the first contact that was due {until}: {about}", slack_safe(&w.name)));
    let take_over = backup.zip(worker).map(|(b, w)| format!("<@{}> please take over this {interest} request from {}: {about}", b.slack_id, slack_safe(&w.name)));
    Ok(json!({
        "route": route, "segment": segment, "reason": reason, "ownerId": record_owner, "workerId": worker_id, "backupId": backup.map(|b| &b.owner_id), "keepOwner": keep_owner,
        "contactId": contact.as_ref().map(|c| &c.id).or(repeat.map(|a| &a.contact_id)), "companyId": company.as_ref().map(|c| &c.id), "dueAt": due, "priority": if hot { "HIGH" } else { "MEDIUM" },
        "taskSubject": format!("Contact {name}{} about {interest}", at_company(lead.company.clone(), " (", ")")), "message": message,
        "lateMessage": late, "backupMessage": take_over, "backupName": backup.map(|b| &b.name) }))
}

// Act

fn log(k: &mut Kit, step: &str, outcome: &str, contact: &Value, owner: &Value, reason: &str, due: &Value, input: &Value) -> Result<()> {
    let id = sheet(k);
    let row = json!({ "loggedAt": input["now"], "outcome": outcome, "email": input["lead"]["email"], "contactId": contact, "ownerId": owner, "reason": reason, "dueAt": due });
    k.sheet_append(step, &id, "Assignments", &COLUMNS, &[row])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (lead, live, none) = (&input["lead"], k.live, Value::Null);
    let (leads, managers) = (k.setting("LEADS_CHANNEL", "#inbound-leads"), k.setting("MANAGER_CHANNEL", "#sales-managers"));
    let (message, reason, late) = (text(out, "message"), text(out, "reason"), text(out, "lateMessage"));
    let (worker, backup) = (&out["workerId"], &out["backupId"]);
    let mut contact = out["contactId"].clone();

    if out["route"] == "repeat" {
        let said = filled(&lead["message"]).unwrap_or("no message");
        hubspot(k, "Add note to contact", "POST", "notes", json!({ "properties": { "hs_timestamp": input["now"], "hs_note_body": format!("Wrote again through the website form: {said}"), "hubspot_owner_id": worker }, "associations": [link(202, &contact)] }))?;
        k.slack("Tell the same rep", &leads, message)?;
        return log(k, "Log repeat", "repeat", &contact, worker, reason, &none, input);
    }

    if contact.is_null() {
        let mut props = json!({ "email": lead["email"], "firstname": lead["firstName"], "lastname": lead["lastName"], "company": lead["company"], "country": lead["country"], "message": lead["message"] });
        if !out["ownerId"].is_null() { props["hubspot_owner_id"] = out["ownerId"].clone(); }
        let links = if out["companyId"].is_null() { vec![] } else { vec![link(279, &out["companyId"])] };
        contact = hubspot(k, "Create contact", "POST", "contacts", json!({ "properties": props, "associations": links }))?["id"].clone();
    } else if !out["ownerId"].is_null() { // other fields are left as they are
        hubspot(k, "Update contact owner", "PATCH", &format!("contacts/{}", word(&contact)), json!({ "properties": { "hubspot_owner_id": out["ownerId"] } }))?;
    }
    if worker.is_null() {
        k.slack("Alert manager", &managers, message)?;
        return log(k, "Log without rep", "no rep", &contact, &none, reason, &none, input);
    }

    log(k, "Log assignment", "assigned", &contact, worker, reason, &out["dueAt"], input)?; // first, so the next lead sees it
    let props = json!({ "hs_timestamp": out["dueAt"], "hs_task_subject": out["taskSubject"], "hs_task_body": lead["message"], "hs_task_priority": out["priority"], "hs_task_status": "NOT_STARTED", "hubspot_owner_id": worker });
    let task = word(&hubspot(k, "Create task", "POST", "tasks", json!({ "properties": props, "associations": [link(204, &contact)] }))?["id"]);
    k.slack("Tell the rep", &leads, message)?;

    if live { thread::sleep(Duration::from_millis((ms(text(out, "dueAt"))? - ms(&k.now())?).max(0) as u64)); }
    let state = k.fetch("Read task", "GET", &format!("{HUBSPOT}/objects/tasks/{task}?properties=hs_task_status"), Req { auth: HUBSPOT_AUTH, ..Default::default() })?;
    if state["properties"]["hs_task_status"] == "COMPLETED" { return Ok(()); }
    if backup.is_null() {
        k.slack("Tell manager nobody is free", &managers, &format!("{late}\n\nNo other rep is free. Please decide."))?;
        return Ok(());
    }
    let name = text(out, "backupName");
    // shortcut: a live approval rerun would route again, so this version only tells the manager; use n8n for one-click moves.
    if live {
        k.slack("Ask manager to move it", &managers, &format!("{late}\n\nMove it to {name} in HubSpot if you agree."))?;
        return Ok(());
    }
    if !k.approval("Ask manager to move it", &managers, &format!("{late}\n\nMove it to {name}?"))? {
        return log(k, "Log left in place", "left", &contact, worker, "Overdue but the manager left it", &none, input);
    }
    hubspot(k, "Move task", "PATCH", &format!("tasks/{task}"), json!({ "properties": { "hubspot_owner_id": backup } }))?;
    k.slack("Tell the backup", &leads, text(out, "backupMessage"))?;
    log(k, "Log move", "moved", &contact, backup, "First contact was overdue", &none, input)?;
    if out["keepOwner"] == false {
        hubspot(k, "Move contact", "PATCH", &format!("contacts/{}", word(&contact)), json!({ "properties": { "hubspot_owner_id": backup } }))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
