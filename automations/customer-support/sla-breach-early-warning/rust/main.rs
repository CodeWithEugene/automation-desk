//! Early warning for support deadlines that will be missed. See ../README.md.
use adesk::chrono::{DateTime, SecondsFormat};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeMap;

const MIN: i64 = 60_000;
const DAY: i64 = 1440 * MIN;
const AUTH: Option<&str> = Some("basic:ZENDESK_EMAIL_TOKEN:ZENDESK_API_TOKEN");
const QUERY: &str = "type:ticket status<pending";
const MISSED: [&str; 5] = ["loggedAt", "ticketId", "metric", "breachAt", "cause"];
const OPEN: &str = r#"SELECT ticket_id AS "ticketId", metric, level, to_char(breach_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS".000Z"') AS "breachAt", to_char(warned_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS".000Z"') AS "warnedAt"
FROM sla_warnings WHERE outcome IS NULL ORDER BY ticket_id, metric"#;
const SAVE: &str = r#"INSERT INTO sla_warnings (ticket_id, metric, breach_at, level, owner, warned_at)
SELECT "ticketId", metric, "breachAt", level, owner, now() FROM jsonb_to_recordset($1::jsonb) AS w("ticketId" bigint, metric text, "breachAt" timestamptz, level text, owner text)
ON CONFLICT (ticket_id, metric, breach_at) DO UPDATE SET level = EXCLUDED.level, owner = EXCLUDED.owner, warned_at = EXCLUDED.warned_at, outcome = NULL, ended_at = NULL
RETURNING ticket_id"#;
const CLOSE: &str = r#"UPDATE sla_warnings w SET outcome = e.outcome, ended_at = now()
FROM jsonb_to_recordset($1::jsonb) AS e("ticketId" bigint, metric text, "breachAt" timestamptz, outcome text)
WHERE w.ticket_id = e."ticketId" AND w.metric = e.metric AND w.breach_at = e."breachAt" RETURNING w.ticket_id"#;

#[derive(Deserialize)]
struct Input { now: String, complete: bool, tickets: Vec<Ticket>, roster: Vec<Agent>, open: Vec<Warned>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket { id: i64, subject: String, assignee_id: Option<i64>, group_id: Option<i64>, clocks: Vec<Clock>, stale: bool }

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Clock { metric: String, breach_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent { agent_id: i64, name: String, slack_id: String, group_id: i64, start_utc: String, end_utc: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Warned { ticket_id: i64, metric: String, breach_at: String, level: String, warned_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { zendesk_url: String, handle_minutes: BTreeMap<String, i64>, tight_minutes: i64, unowned_minutes: i64, escalate_minutes: i64, max_moves: usize }

#[derive(Clone, Copy)]
struct Shift { on: bool, start: i64, end: i64 }
#[derive(Clone, Copy)]
struct Job { id: i64, due: i64, minutes: i64 }
#[derive(Clone, Copy)]
struct Planned { id: i64, done: i64, late: bool, after_shift: bool }
struct Desk<'a> { agent: &'a Agent, shift: Shift, queue: Vec<Job>, plan: Vec<Planned> }
struct Work { ticket: Ticket, clock: Clock, job: Job }
struct Fresh<'a> { work: &'a Work, owner: Option<usize>, level: &'static str, line: String, moved: bool }

fn ms(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis()) }
fn date(t: i64) -> DateTime<adesk::chrono::Utc> { DateTime::from_timestamp_millis(t).unwrap_or_default() }
fn iso(t: i64) -> String { date(t).to_rfc3339_opts(SecondsFormat::Millis, true) }
fn clock_time(t: i64) -> String { date(t).format("%H:%M UTC").to_string() }
fn slack_safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn zendesk(k: &Kit) -> String { k.setting("ZENDESK_URL", "https://example.zendesk.com") }
fn number(k: &Kit, name: &str, default: i64) -> Result<i64> { k.setting_json(name, json!(default))?.as_i64().ok_or_else(|| format!("{name} is not a whole number").into()) }
fn get(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)], item: Option<usize>, soft: bool) -> Result<Value> {
    let url = format!("{}/api/v2/{path}", zendesk(k));
    k.fetch(step, "GET", &url, Req { query, item, soft, auth: AUTH, ..Default::default() })
}

// Collect

fn tidy(t: &Value, first: i64, last: i64) -> Result<Value> {
    let mut clocks = vec![];
    for m in list(&t["slas"]["policy_metrics"]) {
        if m["stage"] != "active" || text(m, "breach_at").is_empty() { continue; }
        let due = ms(text(m, "breach_at"))?;
        if (first..=last).contains(&due) { clocks.push(json!({ "metric": m["metric"], "breachAt": iso(due) })); }
    }
    Ok(json!({ "id": t["id"], "subject": t["subject"], "status": t["status"], "assigneeId": t["assignee_id"], "groupId": t["group_id"], "clocks": clocks }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let (max_pages, max_tickets) = (number(k, "MAX_PAGES", 5)?, number(k, "MAX_TICKETS", 60)? as usize);
    let (first, last) = (ms(&now)? - number(k, "OVERDUE_HOURS", 24)? * 60 * MIN, ms(&now)? + number(k, "HORIZON_MINUTES", 240)? * MIN);
    let id = sheet(k);
    let roster = k.sheet_rows("Read shift roster", &id, "Roster")?;
    let warned = k.sql_rows("Read open warnings", OPEN, &[])?;
    let total = get(k, "Count open tickets", "search/count", &[("query", QUERY)], None, false)?["count"].as_i64().ok_or("no ticket count")?;
    let mut close: BTreeMap<(String, i64), Value> = BTreeMap::new();
    for page in 1..=((total + 99) / 100).clamp(1, max_pages) {
        let number = page.to_string();
        let query = [("query", QUERY), ("include", "tickets(slas)"), ("sort_by", "created_at"), ("sort_order", "asc"), ("per_page", "100"), ("page", &number)];
        for t in list(&get(k, "Fetch tickets with clocks", "search", &query, Some(page as usize - 1), false)?["results"]) {
            let t = tidy(t, first, last)?;
            if let Some(soonest) = list(&t["clocks"]).iter().map(|c| text(c, "breachAt")).min() {
                close.insert((soonest.into(), t["id"].as_i64().unwrap_or(0)), t);
            }
        }
    }
    let complete = total <= max_pages * 100 && close.len() <= max_tickets;

    let mut tickets = vec![];
    for (i, found) in close.into_values().take(max_tickets).enumerate() {
        let answer = get(k, "Read ticket now", &format!("tickets/{}", found["id"]), &[("include", "slas")], Some(i), true)?;
        // If the second look failed, keep what the search said and mark it.
        let stale = answer["ticket"].is_null();
        let mut t = if stale { found } else { tidy(&answer["ticket"], first, last)? };
        if !["new", "open"].contains(&text(&t, "status")) || list(&t["clocks"]).is_empty() { continue; }
        t["stale"] = json!(stale);
        t.as_object_mut().ok_or("no ticket")?.remove("status");
        tickets.push(t);
    }
    let roster: Vec<Value> = list(&roster).iter().filter(|a| a["agentId"].as_i64().is_some())
        .map(|a| json!({ "agentId": a["agentId"], "name": a["name"], "slackId": a["slackId"], "groupId": a["groupId"], "startUtc": a["startUtc"], "endUtc": a["endUtc"] })).collect();
    let open: Vec<Value> = list(&warned).iter().filter(|w| !w["ticketId"].is_null())
        .map(|w| json!({ "ticketId": w["ticketId"], "metric": w["metric"], "breachAt": w["breachAt"], "level": w["level"], "warnedAt": w["warnedAt"] })).collect();
    let handle = json!({ "first_reply_time": 15, "next_reply_time": 10, "periodic_update_time": 5, "pausable_update_time": 5, "total_resolution_time": 45, "other": 30 });
    Ok(json!({ "now": now, "complete": complete, "tickets": tickets, "roster": roster, "open": open, "settings": {
        "zendeskUrl": zendesk(k), "handleMinutes": k.setting_json("HANDLE_MINUTES", handle)?, "tightMinutes": number(k, "TIGHT_MINUTES", 15)?,
        "unownedMinutes": number(k, "UNOWNED_MINUTES", 60)?, "escalateMinutes": number(k, "ESCALATE_MINUTES", 20)?, "maxMoves": number(k, "MAX_MOVES", 5)? } }))
}

// Decide

fn rank(level: &str) -> usize { ["tight", "late", "escalated", "breached"].iter().position(|l| *l == level).map_or(0, |i| i + 1) }
fn metric_name(metric: &str) -> &str {
    match metric {
        "first_reply_time" => "first reply",
        "next_reply_time" => "next reply",
        "periodic_update_time" | "pausable_update_time" => "update",
        "requester_wait_time" | "agent_work_time" | "total_resolution_time" => "resolution",
        other => other,
    }
}

/// The shift that is running now, or the next one. Shifts may cross midnight.
fn shift_of(agent: &Agent, now: i64) -> Result<Shift> {
    let at = |s: &str| -> Result<i64> { Ok((s.get(..2).ok_or("bad shift time")?.parse::<i64>()? * 60 + s.get(3..5).ok_or("bad shift time")?.parse::<i64>()?) * MIN) };
    let length = (at(&agent.end_utc)? - at(&agent.start_utc)? - 1).rem_euclid(DAY) + 1;
    let first = now.div_euclid(DAY) * DAY + at(&agent.start_utc)?;
    let start = [first - DAY, first, first + DAY].into_iter().find(|s| s + length > now).ok_or("no shift")?;
    Ok(Shift { on: start <= now, start: start.max(now), end: start + length })
}

/// Work through a queue in order of deadline and see when each ticket would be done.
fn forecast(queue: &[Job], shift: Shift) -> Vec<Planned> {
    let mut queue = queue.to_vec();
    queue.sort_by_key(|j| (j.due, j.id));
    let mut clock = shift.start;
    queue.iter().map(|j| {
        clock += j.minutes * MIN;
        Planned { id: j.id, done: clock, late: clock > j.due || clock > shift.end, after_shift: clock > shift.end }
    }).collect()
}
fn late_count(plan: &[Planned]) -> usize { plan.iter().filter(|p| p.late).count() }

fn judge(w: &Work, desk: Option<&Desk>, now: i64, s: &Settings) -> (Option<&'static str>, String) {
    if w.job.due <= now { return (Some("breached"), desk.map_or("nobody on the roster owns it".into(), |d| format!("{} owns it", d.agent.name))); }
    let Some((desk, p)) = desk.and_then(|d| Some((d, d.plan.iter().find(|p| p.id == w.job.id)?))) else {
        let level = ((w.job.due - now).div_euclid(MIN) < s.unowned_minutes).then_some("late");
        return (level, if w.ticket.assignee_id.is_none() { "nobody owns it" } else { "its owner is not on the roster" }.into());
    };
    let (name, shift) = (&desk.agent.name, desk.shift);
    if p.late {
        return (Some("late"), if !shift.on { format!("{name} is off shift until {}", clock_time(shift.start)) }
            else if p.after_shift { format!("{name}'s shift ends at {}", clock_time(shift.end)) }
            else { format!("{name}'s queue reaches it too late, done about {}", clock_time(p.done)) });
    }
    let spare = (w.job.due - p.done).div_euclid(MIN);
    ((spare < s.tight_minutes).then_some("tight"), format!("{name} has {spare} min to spare"))
}

/// A colleague in the same group who can take a late ticket without missing anything of their own.
fn find_taker(w: &Work, desks: &[Desk]) -> Option<usize> {
    let mut free: Vec<(i64, i64, usize)> = desks.iter().enumerate()
        .filter(|(_, d)| Some(d.agent.agent_id) != w.ticket.assignee_id && Some(d.agent.group_id) == w.ticket.group_id && d.shift.on)
        .map(|(i, d)| (d.queue.iter().map(|j| j.minutes).sum(), d.agent.agent_id, i)).collect();
    free.sort();
    free.into_iter().map(|(_, _, i)| i).find(|i| {
        let d = &desks[*i];
        let plan = forecast(&[&d.queue[..], &[w.job]].concat(), d.shift);
        plan.iter().any(|p| p.id == w.job.id && !p.late) && late_count(&plan) <= late_count(&forecast(&d.queue, d.shift))
    })
}

fn run(data: Value) -> Result<Value> {
    let Input { now, complete, tickets, roster, open, settings: s } = serde_json::from_value(data)?;
    let now = ms(&now)?;
    let mut desks = roster.iter().map(|agent| Ok(Desk { agent, shift: shift_of(agent, now)?, queue: vec![], plan: vec![] })).collect::<Result<Vec<_>>>()?;
    let mut work = vec![];
    for ticket in tickets {
        let clock = ticket.clocks.iter().min_by_key(|c| (&c.breach_at, &c.metric)).cloned().ok_or("a ticket has no clock")?;
        let minutes = *s.handle_minutes.get(&clock.metric).or(s.handle_minutes.get("other")).ok_or("handleMinutes needs other")?;
        work.push(Work { job: Job { id: ticket.id, due: ms(&clock.breach_at)?, minutes }, ticket, clock });
    }
    work.sort_by_key(|w| (w.job.due, w.job.id));
    let owner_of = |w: &Work| roster.iter().position(|a| Some(a.agent_id) == w.ticket.assignee_id);
    for w in &work { if let Some(i) = owner_of(w) { desks[i].queue.push(w.job); } }
    for d in &mut desks { d.plan = forecast(&d.queue, d.shift); }

    let same = |o: &Warned, w: &Work| o.ticket_id == w.ticket.id && o.metric == w.clock.metric && o.breach_at == w.clock.breach_at;
    let mut fresh = vec![];
    for w in &work {
        let owner = owner_of(w);
        let (Some(mut level), reason) = judge(w, owner.map(|i| &desks[i]), now, &s) else { continue };
        let before = open.iter().find(|o| same(o, w));
        if let Some(b) = before {
            // A warning that changed nothing goes up one step.
            if level == "late" && now - ms(&b.warned_at)? >= s.escalate_minutes * MIN { level = "escalated"; }
            if rank(level) <= rank(&b.level) { continue; }
        }
        let left = (w.job.due - now).div_euclid(MIN);
        let left = if left > 0 { format!("{left} min left") } else { format!("{} min ago", -left) };
        let line = format!("<{}/agent/tickets/{id}|#{id}> {}: {} due {} ({left}). {}{}.{}", s.zendesk_url, slack_safe(&w.ticket.subject), metric_name(&w.clock.metric), clock_time(w.job.due),
            reason.chars().take(1).flat_map(char::to_uppercase).collect::<String>(), reason.chars().skip(1).collect::<String>(),
            if w.ticket.stale { " Zendesk could not confirm this just now." } else { "" }, id = w.ticket.id);
        fresh.push(Fresh { work: w, owner, level, line, moved: false });
    }

    let mut moves = vec![];
    for f in &mut fresh {
        if !["late", "escalated"].contains(&f.level) || f.work.ticket.stale || moves.len() >= s.max_moves { continue; }
        let Some(i) = find_taker(f.work, &desks) else { continue };
        if let Some(o) = f.owner { desks[o].queue.retain(|j| j.id != f.work.job.id); }
        desks[i].queue.push(f.work.job);
        f.moved = true;
        let taker = desks[i].agent;
        moves.push(json!({ "ticketId": f.work.ticket.id, "fromId": f.work.ticket.assignee_id, "toId": taker.agent_id, "toName": taker.name, "toSlackId": taker.slack_id, "line": f.line }));
    }

    let lines = |pick: &dyn Fn(&Fresh) -> bool| fresh.iter().filter(|f| pick(f)).map(|f| format!("- {}", f.line)).collect::<Vec<_>>();
    let mut nudges = vec![];
    for (i, d) in desks.iter().enumerate().filter(|(_, d)| d.shift.on) {
        let mine = lines(&|f| f.owner == Some(i) && ["tight", "late"].contains(&f.level));
        if !mine.is_empty() { nudges.push(json!({ "slackId": d.agent.slack_id, "text": format!("{}, these deadlines are close. Take them in this order:\n{}", d.agent.name, mine.join("\n")) })); }
    }
    let breached = lines(&|f| f.level == "breached");
    let stuck = lines(&|f| ["late", "escalated"].contains(&f.level) && !f.moved);
    let mut lead = vec![];
    if !breached.is_empty() { lead.push(":red_circle: Already breached:".to_string()); lead.extend(breached); }
    if !stuck.is_empty() { lead.push(":warning: Will breach, and nobody in the group has room:".into()); lead.extend(stuck); }
    if !lead.is_empty() && !complete { lead.push("Not every open ticket was checked. See maxPages and maxTickets.".into()); }

    // A clock that stopped or moved ends its warning. With a partial list nothing can be concluded.
    let mut ended = vec![];
    for o in open.iter().filter(|o| complete && !work.iter().any(|w| same(o, w))) {
        let outcome = if o.level == "breached" { "missed" } else if now < ms(&o.breach_at)? { "met" } else { "unclear" };
        ended.push(json!({ "ticketId": o.ticket_id, "metric": o.metric, "breachAt": o.breach_at, "outcome": outcome }));
    }
    let suggested: Vec<String> = moves.iter().map(|m| format!("- {} Move to {}.", text(m, "line"), text(m, "toName"))).collect();
    let warnings: Vec<Value> = fresh.iter().map(|f| json!({ "ticketId": f.work.ticket.id, "metric": f.work.clock.metric, "breachAt": f.work.clock.breach_at, "level": f.level,
        "owner": f.owner.map(|i| &roster[i].name) })).collect();
    Ok(json!({ "warnings": warnings, "nudges": nudges, "leadMessage": (!lead.is_empty()).then(|| lead.join("\n")), "ended": ended,
        "moveMessage": (!moves.is_empty()).then(|| format!("These tickets will breach where they are. Move them?\n{}", suggested.join("\n"))), "moves": moves }))
}

// Act

fn move_tickets(k: &mut Kit, moves: &[Value], lead_channel: &str) -> Result<()> {
    // Read every ticket again first: somebody may have acted during the wait.
    let mut current = vec![];
    for (i, m) in moves.iter().enumerate() { current.push(get(k, "Recheck owner", &format!("tickets/{}", m["ticketId"]), &[], Some(i), false)?["ticket"].clone()); }
    for (m, t) in moves.iter().zip(&current) {
        if !["new", "open"].contains(&text(t, "status")) || t["assignee_id"] != m["fromId"] {
            k.slack("Report skipped move", lead_channel, &format!("Ticket #{} was not moved. Its owner or status changed while you decided.", m["ticketId"]))?;
            continue;
        }
        let url = format!("{}/api/v2/tickets/{}", zendesk(k), m["ticketId"]);
        let note = format!("Moved to {} because the deadline would be missed. Approved by a support lead.", text(m, "toName"));
        let body = json!({ "ticket": { "assignee_id": m["toId"], "comment": { "body": note, "public": false }, "safe_update": true, "updated_stamp": t["updated_at"] } });
        k.send("Reassign ticket", "PUT", &url, Req { body: Some(body), auth: AUTH, ..Default::default() })?;
        k.slack("Tell new owner", text(m, "toSlackId"), &format!("This ticket is yours now, because it would be late where it was:\n- {}", text(m, "line")))?;
    }
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let lead_channel = k.setting("LEAD_CHANNEL", "#support-leads");
    if !list(&out["ended"]).is_empty() {
        k.sql_write("Save outcomes", CLOSE, &[out["ended"].clone()])?;
        let id = sheet(k);
        let missed: Vec<Value> = list(&out["ended"]).iter().filter(|e| e["outcome"] == "missed")
            .map(|e| json!({ "loggedAt": input["now"], "ticketId": e["ticketId"], "metric": e["metric"], "breachAt": e["breachAt"], "cause": "to be filled in" })).collect();
        k.sheet_append("Add to review list", &id, "Missed", &MISSED, &missed)?;
    }
    if list(&out["warnings"]).is_empty() { return Ok(()); }
    k.sql_write("Save warnings", SAVE, &[out["warnings"].clone()])?; // first, so a slow approval cannot cause repeats
    for n in list(&out["nudges"]) { k.slack("Message agent", text(n, "slackId"), text(n, "text"))?; }
    if let Some(message) = out["leadMessage"].as_str() { k.slack("Tell leads", &lead_channel, message)?; }
    let moves = list(&out["moves"]);
    if moves.is_empty() { return Ok(()); }
    if k.approval("Ask lead to move", &lead_channel, text(out, "moveMessage"))? { return move_tickets(k, moves, &lead_channel); }
    let lines: Vec<String> = moves.iter().map(|m| format!("- {}", text(m, "line"))).collect();
    let team = k.setting("TEAM_CHANNEL", "#support");
    k.slack("Ask for volunteers", &team, &format!("Can somebody help with these before they breach?\n{}", lines.join("\n")))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
