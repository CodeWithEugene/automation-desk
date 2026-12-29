//! VIP ticket escalation with reply deadlines. See ../README.md.
use adesk::chrono::{DateTime, Datelike, Timelike, Utc};
use adesk::{json, Kit, Req, Result, Value};

const AUTH: Option<&str> = Some("basic:ZENDESK_USER:ZENDESK_API_TOKEN");
const COLUMNS: [&str; 5] = ["ticketId", "severity", "outcome", "detail", "at"];
const URGENT: [&str; 6] = ["outage", "down", "breach", "data loss", "cannot log in", "can't log in"];
const HIGH: [&str; 5] = ["error", "broken", "failing", "fails", "blocked"];

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn n(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }
fn arr(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn ms(t: &str) -> i64 { DateTime::parse_from_rfc3339(t).map(|d| d.timestamp_millis()).unwrap_or(0) }
fn utc(t: i64) -> DateTime<Utc> { DateTime::from_timestamp_millis(t).unwrap_or_default() }
fn iso(t: i64) -> String { utc(t).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string() }
fn zendesk(k: &Kit) -> String { k.setting("ZENDESK_URL", "https://example.zendesk.com") }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

fn agent_replied(talk: &Value) -> bool {
    arr(&talk["comments"]).iter().any(|c| c["public"] == true && arr(&talk["users"]).iter().any(|u| u["id"] == c["author_id"] && u["role"] != "end-user"))
}

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let event = k.event("Ticket changed")?;
    let number = event["ticket_id"].as_i64().or_else(|| s(&event["ticket_id"]).parse().ok()).ok_or("ticket_id is missing")?;
    let url = format!("{}/api/v2/tickets/{number}", zendesk(k));
    let found = k.fetch("Fetch ticket", "GET", &url, Req { auth: AUTH, ..Default::default() })?;
    let t = &found["ticket"];
    let url = format!("{}/api/v2/tickets/{}/comments?include=users", zendesk(k), t["id"]);
    let talk = k.fetch("Fetch replies", "GET", &url, Req { auth: AUTH, ..Default::default() })?;
    let org = t["organization_id"].as_i64();
    let url = format!("{}/api/v2/organizations/{}/tickets", zendesk(k), org.unwrap_or(0));
    let others = k.fetch("Fetch organisation tickets", "GET", &url, Req { auth: AUTH, soft: true, ..Default::default() })?;
    let accounts = k.sheet_rows("Read accounts", &sheet(k), "Accounts")?;
    let logged = k.sheet_rows("Read escalation log", &sheet(k), "Escalations")?;
    let account = arr(&accounts).iter().find(|a| org.is_some() && a["orgId"].as_i64() == org)
        .map(|a| json!({ "name": a["name"], "tier": a["tier"], "manager": if s(&a["manager"]).is_empty() { Value::Null } else { a["manager"].clone() } }));
    let comments: Vec<Value> = arr(&talk["comments"]).iter().map(|c| json!({ "public": c["public"],
        "fromAgent": arr(&talk["users"]).iter().any(|u| u["id"] == c["author_id"] && (u["role"] == "agent" || u["role"] == "admin")) })).collect();
    let open = arr(&others["tickets"]).iter().filter(|o| o["status"] != "solved" && o["status"] != "closed").count();
    let log: Vec<Value> = arr(&logged).iter().filter(|l| l["ticketId"] == t["id"] && l["outcome"] == "escalated").map(|l| json!({ "severity": l["severity"] })).collect();
    let description: String = s(&t["description"]).chars().take(2000).collect();
    Ok(json!({ "now": k.now(), "ticket": { "id": t["id"], "subject": s(&t["subject"]), "description": description, "priority": t["priority"], "status": t["status"], "tags": t["tags"] },
        "account": account, "comments": comments, "openCount": open, "log": log, "settings": { "pileUp": k.setting_json("PILE_UP", json!(3))?,
        "ackMinutes": k.setting_json("ACK_MINUTES", json!({ "platinum": [15, 60, 240], "gold": [30, 120, 480] }))?, "fallbackManager": k.setting("FALLBACK_MANAGER", "cs-team@example.com") } }))
}

// Decide

/// Adds working minutes, Monday to Friday 09:00 to 17:00 UTC.
fn add_working_minutes(mut t: i64, minutes: i64) -> i64 {
    let mut left = minutes * 60_000;
    loop {
        let midnight = t.div_euclid(86_400_000) * 86_400_000;
        let (opening, closing) = (midnight + 9 * 3_600_000, midnight + 17 * 3_600_000);
        if utc(t).weekday().num_days_from_monday() < 5 && t < closing {
            let start = t.max(opening);
            if left <= closing - start { return start + left; }
            left -= closing - start;
        }
        t = opening + 86_400_000;
    }
}

fn skip(reason: &str) -> Value {
    json!({ "action": "skip", "reason": reason, "tier": null, "severity": null, "ackBy": null, "finalBy": null, "page": false, "priority": null, "summary": "", "accountManager": null })
}

fn run(data: Value) -> Result<Value> {
    let (ticket, account, cfg) = (&data["ticket"], &data["account"], &data["settings"]);
    let tier = if !account.is_null() { s(&account["tier"]) } else if arr(&ticket["tags"]).iter().any(|t| t == "vip") { "gold" } else { "" };
    if tier != "platinum" && tier != "gold" { return Ok(skip("not a VIP account")); }
    if ticket["status"] == "solved" || ticket["status"] == "closed" { return Ok(skip(&format!("ticket is {}", s(&ticket["status"])))); }
    if arr(&data["comments"]).iter().any(|c| c["public"] == true && c["fromAgent"] == true) { return Ok(skip("an agent already replied")); }

    let text = format!("{} {}", s(&ticket["subject"]), s(&ticket["description"])).to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !(c.is_ascii_lowercase() || c == '\'')).collect();
    let has = |terms: &[&'static str]| terms.iter().copied().find(|w| if w.contains(' ') { text.contains(w) } else { words.contains(w) });
    let (urgent, high) = (has(&URGENT), has(&HIGH));
    let (mut severity, mut why) = (3, "no urgent words".to_string());
    if ticket["priority"] == "urgent" || urgent.is_some() {
        (severity, why) = (1, urgent.map_or("marked urgent".into(), |w| format!("says \"{w}\"")));
    } else if ticket["priority"] == "high" || high.is_some() {
        (severity, why) = (2, high.map_or("marked high".into(), |w| format!("says \"{w}\"")));
    }
    if severity > 1 && n(&data["openCount"]) >= n(&cfg["pileUp"]) { (severity, why) = (severity - 1, format!("{why}, {} open tickets", data["openCount"])); }

    if arr(&data["log"]).iter().any(|l| n(&l["severity"]) <= severity as f64) { return Ok(skip("already escalated at this severity")); }

    let minutes = cfg["ackMinutes"][tier][severity - 1].as_i64().ok_or("no reply target for this tier")?;
    let now = ms(s(&data["now"]));
    // Severity 1 and 2 run around the clock. Severity 3 counts working hours only.
    let due = |start: i64| if severity < 3 { start + minutes * 60_000 } else { add_working_minutes(start, minutes) };
    let ack = due(now);
    let moment = utc(now);
    let off_hours = moment.weekday().num_days_from_monday() >= 5 || moment.hour() < 9 || moment.hour() >= 17;
    let who = if account.is_null() { "a tagged VIP" } else { s(&account["name"]) };
    let manager = if s(&account["manager"]).is_empty() { &cfg["fallbackManager"] } else { &account["manager"] };
    Ok(json!({ "action": "escalate", "reason": why, "tier": tier, "severity": severity, "ackBy": iso(ack), "finalBy": iso(due(ack)),
        "page": severity == 1 || (severity == 2 && tier == "platinum" && off_hours), "priority": (["urgent", "high", "normal"][severity - 1]),
        "summary": format!("Severity {severity} {tier} ticket {} from {who}: {} ({why}). Reply due {}Z.", ticket["id"], s(&ticket["subject"]), &iso(ack)[..16]),
        "accountManager": manager }))
}

// Act

fn log_row(k: &mut Kit, step: &str, mut row: Value, ticket: &Value) -> Result<()> {
    row["ticketId"] = ticket.clone();
    let id = sheet(k);
    k.sheet_append(step, &id, "Escalations", &COLUMNS, &[row])?;
    Ok(())
}

fn replied(k: &mut Kit, step: &str, ticket: &Value, deadline: &str) -> Result<bool> {
    // shortcut: sleeps until the deadline; a restart loses the wait, so use n8n where the process is not kept running.
    if k.live { std::thread::sleep(std::time::Duration::from_millis((ms(deadline) - ms(&k.now())).max(0) as u64)); }
    let url = format!("{}/api/v2/tickets/{ticket}/comments?include=users", zendesk(k));
    Ok(agent_replied(&k.fetch(step, "GET", &url, Req { auth: AUTH, ..Default::default() })?))
}

const FAILED: &str = " PagerDuty did not open a new incident; one may already be open. Check PagerDuty.";

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let ticket = &data["ticket"]["id"];
    if out["action"] != "escalate" { return log_row(k, "Record why not", json!({ "outcome": "skipped", "detail": out["reason"], "at": data["now"] }), ticket); }
    let url = format!("{}/api/v2/tickets/{ticket}", zendesk(k));
    k.send("Raise priority", "PUT", &url, Req { body: Some(json!({ "ticket": { "priority": out["priority"] } })), auth: AUTH, ..Default::default() })?;
    let summary = s(&out["summary"]);
    let mut failed = false;
    if out["page"] == true {
        let from = k.setting("PAGERDUTY_FROM", "oncall@example.com");
        let body = json!({ "incident": { "type": "incident", "title": summary, "service": { "id": k.setting("PAGERDUTY_SERVICE", "PSERVICE1"), "type": "service_reference" }, "incident_key": format!("zendesk-{ticket}") } });
        failed = k.send("Page on-call", "POST", "https://api.pagerduty.com/incidents", Req { headers: &[("from", &from)], body: Some(body), auth: Some("header:Authorization:PAGERDUTY_AUTHORIZATION"), ..Default::default() }).map_or(true, |r| !r["error"].is_null());
    }
    let channel = k.setting("VIP_CHANNEL", "#vip");
    k.slack("Tell the VIP channel", &channel, &format!("{summary}{}", if failed { FAILED } else { "" }))?;
    k.gmail("Email account manager", s(&out["accountManager"]), &format!("VIP ticket {ticket}"), summary)?;
    log_row(k, "Log escalation", json!({ "severity": out["severity"], "outcome": "escalated", "detail": out["reason"], "at": data["now"] }), ticket)?;

    if replied(k, "Read replies again", ticket, s(&out["ackBy"]))? { return log_row(k, "Log answered in time", json!({ "outcome": "answered", "at": out["ackBy"] }), ticket); }
    let leads = k.setting("LEAD_CHANNEL", "#support-leads");
    k.slack("Escalate to the lead", &leads, &format!(":warning: No reply yet. {summary} Take it over now."))?;
    if replied(k, "Read replies once more", ticket, s(&out["finalBy"]))? { return log_row(k, "Log late answer", json!({ "outcome": "answered late", "at": out["finalBy"] }), ticket); }
    let director = k.setting("DIRECTOR_EMAIL", "director@example.com");
    k.gmail("Email the director", &director, &format!("Unanswered VIP ticket {ticket}"), &format!("{summary}\n\nNobody has replied, including after the support lead was told."))?;
    log_row(k, "Log missed target", json!({ "outcome": "missed", "at": out["finalBy"] }), ticket)
}

adesk::automation!(build_input, run, act);
