//! Open one Slack channel for each serious PagerDuty incident. See ../README.md.
use adesk::chrono::{DateTime, SecondsFormat, Utc};
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeMap;

const EVENTS: [&str; 6] = ["incident.triggered", "incident.priority_updated", "incident.acknowledged", "incident.escalated", "incident.reopened", "incident.resolved"];
const PD_JSON: (&str, &str) = ("accept", "application/vnd.pagerduty+json;version=2");
const PD_AUTH: Option<&str> = Some("header:Authorization:PAGERDUTY_AUTH"); // the value is "Token token=..."
const SLACK_AUTH: Option<&str> = Some("bearer:SLACK_BOT_TOKEN");
/// An event that waits for an answer from triage may run again, because the live program stops while it waits.
const RECORD: &str = r#"INSERT INTO incident_events (event_id, incident_id, event_type) VALUES ($1, $2, $3) ON CONFLICT (event_id) DO UPDATE SET received_at = now() WHERE incident_events.action = 'ask' RETURNING event_id AS "eventId""#;
const CHANNELS: &str = r#"SELECT incident_id AS "incidentId", parent_id AS "parentId", service_id AS "serviceId", channel_id AS "channelId", channel_name AS "channelName", priority,
  to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "openedAt", to_char(closed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "closedAt"
FROM incident_channels WHERE channel_id IS NOT NULL AND (incident_id = $1 OR (service_id = $2 AND closed_at IS NULL)) ORDER BY incident_id"#;
const CARD: &str = r#"SELECT service_id AS "serviceId", tier, runbook_url AS "runbookUrl", dashboard_url AS "dashboardUrl" FROM service_cards WHERE service_id = $1"#;
const CLAIM: &str = r#"INSERT INTO incident_channels AS c (incident_id, service_id, priority, claimed_at) VALUES ($1, $2, nullif($3, 'null'), now())
ON CONFLICT (incident_id) DO UPDATE SET claimed_at = now(), priority = EXCLUDED.priority, parent_id = NULL, channel_id = NULL
WHERE c.parent_id IS NOT NULL OR (c.channel_id IS NULL AND c.claimed_at < now() - interval '2 minutes')
RETURNING incident_id AS "incidentId""#;
const LINK: &str = r#"INSERT INTO incident_channels (incident_id, parent_id, service_id, priority, channel_id, channel_name, claimed_at, opened_at)
SELECT $1, incident_id, service_id, nullif($2, 'null'), channel_id, channel_name, now(), now() FROM incident_channels WHERE channel_id = $3 AND parent_id IS NULL
ON CONFLICT (incident_id) DO NOTHING RETURNING incident_id"#;
const SAVE: &str = r#"UPDATE incident_channels SET channel_id = $2, channel_name = $3, opened_at = now(), closed_at = NULL WHERE incident_id = $1
RETURNING channel_id AS "channelId", channel_name AS "channelName""#;
const REPRIORITISE: &str = r#"UPDATE incident_channels SET priority = nullif($2, 'null'), closed_at = NULL WHERE incident_id = $1
RETURNING channel_id AS "channelId", channel_name AS "channelName""#;

#[derive(Deserialize)]
struct Input { now: String, event: Event, incident: Incident, service: Service, channels: Vec<Channel>, oncalls: Vec<OnCall>, alerts: Vec<String>, settings: Settings }

#[derive(Deserialize)]
struct Event { r#type: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Incident { id: String, number: i64, title: String, status: String, urgency: String, priority: Option<String>, created_at: String, url: String, bridge_url: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Service { id: String, name: String, tier: i64, runbook_url: Option<String>, dashboard_url: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Channel { incident_id: String, parent_id: Option<String>, service_id: String, channel_id: String, channel_name: String, priority: Option<String>, opened_at: String, closed_at: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnCall { user_id: String, name: String, email: Option<String>, level: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { priority_order: Vec<String>, open_at: String, ask_at: String, join_minutes: i64, review_minutes: i64 }

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("PagerDuty webhook")?;
    let (e, d) = (&body["event"], &body["event"]["data"]);
    let (service, policy) = (text(&d["service"], "id"), text(&d["escalation_policy"], "id"));
    if !EVENTS.contains(&text(e, "event_type")) || text(e, "id").is_empty() || text(d, "id").is_empty() || d["number"].as_i64().unwrap_or(0) == 0 || service.is_empty() || policy.is_empty() || text(d, "created_at").is_empty() {
        k.stop("Not an event this automation handles");
    }
    if list(&k.sql_write("Record event", RECORD, &[e["id"].clone(), d["id"].clone(), e["event_type"].clone()])?).is_empty() { k.stop("This event was already handled"); }
    let channels = k.sql_rows("Read incident channels", CHANNELS, &[d["id"].clone(), json!(service)])?;
    let card = k.sql_rows("Read service card", CARD, &[json!(service)])?[0].clone();
    let query = [("escalation_policy_ids[]", policy), ("include[]", "users"), ("limit", "100")];
    let oncalls = k.fetch("Fetch on-call people", "GET", "https://api.pagerduty.com/oncalls", Req { query: &query, headers: &[PD_JSON], auth: PD_AUTH, ..Default::default() })?;
    let url = format!("https://api.pagerduty.com/incidents/{}/alerts", encode(text(d, "id")));
    let alerts = k.fetch("Fetch alerts", "GET", &url, Req { query: &[("limit", "25")], headers: &[PD_JSON], auth: PD_AUTH, soft: true, ..Default::default() })?;
    let people: Vec<Value> = list(&oncalls["oncalls"]).iter().map(|o| {
        let u = &o["user"];
        json!({ "userId": u["id"], "name": u["name"].as_str().unwrap_or(text(u, "summary")), "email": u["email"], "level": o["escalation_level"] })
    }).collect();
    let summaries: Vec<Value> = list(&alerts["alerts"]).iter().filter(|a| !text(a, "summary").is_empty()).map(|a| a["summary"].clone()).collect();
    let or = |v: &str, other: &str| if v.is_empty() { other.to_string() } else { v.to_string() };
    let created = DateTime::parse_from_rfc3339(text(d, "created_at"))?.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Millis, true);
    Ok(json!({
        "now": k.now(), "event": { "id": e["id"], "type": e["event_type"] },
        "incident": { "id": d["id"], "number": d["number"], "title": or(text(d, "title"), "Untitled incident"), "status": d["status"], "urgency": or(text(d, "urgency"), "high"),
            "priority": d["priority"]["summary"], "createdAt": created, "url": d["html_url"], "bridgeUrl": d["conference_bridge"]["conference_url"] },
        "service": { "id": service, "name": d["service"]["summary"], "tier": card["tier"].as_i64().unwrap_or(3), "runbookUrl": card["runbookUrl"], "dashboardUrl": card["dashboardUrl"] },
        "channels": channels, "oncalls": people, "alerts": summaries,
        "settings": { "priorityOrder": k.setting_json("PRIORITY_ORDER", json!(["P1", "P2", "P3", "P4", "P5"]))?, "openAt": k.setting("OPEN_AT", "P2"), "askAt": k.setting("ASK_AT", "P3"),
            "joinMinutes": k.setting_json("JOIN_MINUTES", json!(60))?, "reviewMinutes": k.setting_json("REVIEW_MINUTES", json!(60))? },
    }))
}

// Decide

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn minutes(from: &str, to: &str) -> Result<i64> { Ok((DateTime::parse_from_rfc3339(to)? - DateTime::parse_from_rfc3339(from)?).num_milliseconds().div_euclid(60000)) }
fn span(m: i64) -> String { if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) } }

/// Slack allows lowercase letters, digits, hyphens and underscores, 80 characters at most.
fn channel_name(number: i64, title: &str) -> String {
    let mut slug = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() { slug.push(c); } else if !slug.ends_with('-') { slug.push('-'); }
    }
    slug.truncate(50);
    let slug = slug.trim_matches('-');
    if slug.is_empty() { format!("inc-{number}") } else { format!("inc-{number}-{slug}") }
}

/// The same person can be on call through several schedules. Keep the lowest level.
fn responders(oncalls: &[OnCall], max_level: i64) -> Vec<&OnCall> {
    let mut best: BTreeMap<&str, &OnCall> = BTreeMap::new();
    for o in oncalls.iter().filter(|o| o.level <= max_level) {
        let kept = best.entry(&o.user_id).or_insert(o);
        if o.level < kept.level { *kept = o; }
    }
    let mut out: Vec<&OnCall> = best.into_values().collect();
    out.sort_by_key(|o| o.level);
    out
}

fn choose(data: &Input) -> Result<(&'static str, String, Option<&Channel>)> {
    let Input { now, event, incident, service, channels, settings: cfg, .. } = data;
    // An unknown or missing priority ranks below every known one.
    let order = &cfg.priority_order;
    let rank_of = |p: Option<&str>| order.iter().position(|o| Some(o.as_str()) == p).unwrap_or(order.len());
    let rank = rank_of(incident.priority.as_deref());
    let label = incident.priority.as_deref().unwrap_or("no priority");
    let ignore = |why: &str| Ok(("ignore", why.to_string(), None));
    let own = channels.iter().find(|c| c.incident_id == incident.id);
    let mine = own.filter(|c| c.parent_id.is_none());

    if event.r#type == "incident.resolved" {
        return match mine {
            Some(c) if c.closed_at.is_none() => Ok(("close", "resolved".into(), mine)),
            Some(_) => ignore("the channel is already closed"),
            None => ignore("no channel of its own"),
        };
    }
    if incident.status == "resolved" { return ignore("the incident is already resolved"); }
    if let Some(c) = mine {
        if c.closed_at.is_some() { return if event.r#type == "incident.reopened" { Ok(("update", "reopened".into(), mine)) } else { ignore("the channel is already closed") }; }
        if c.priority != incident.priority { return Ok(("update", format!("priority changed from {} to {label}", c.priority.as_deref().unwrap_or("none")), mine)); }
        return ignore("the channel is already open");
    }

    let open = rank <= rank_of(Some(&cfg.open_at));
    let doubtful = (rank < order.len() && rank <= rank_of(Some(&cfg.ask_at))) || (rank == order.len() && incident.urgency == "high");
    if !open && !(service.tier == 1 && doubtful) { return ignore(&format!("{label} on a tier {} service does not need a channel", service.tier)); }

    if let Some(own) = own {
        let above = channels.iter().find(|c| Some(&c.incident_id) == own.parent_id.as_ref()).is_some_and(|p| rank < rank_of(p.priority.as_deref()));
        if !open || !above { return ignore("already linked to another incident channel"); }
        return Ok(("open", format!("now {label}, above the incident it was linked to"), None));
    }
    // Several incidents on one service within a short time are usually one problem.
    let mut sibling: Option<&Channel> = None;
    for c in channels.iter().filter(|c| c.parent_id.is_none() && c.closed_at.is_none() && c.service_id == service.id && rank_of(c.priority.as_deref()) <= rank) {
        if minutes(&c.opened_at, now)? <= cfg.join_minutes && sibling.is_none_or(|s| c.opened_at > s.opened_at) { sibling = Some(c); }
    }
    if let Some(s) = sibling { return Ok(("join", format!("#{} is open for the same service", s.channel_name), sibling)); }
    Ok(if open { ("open", format!("{label} is at or above {}", cfg.open_at), None) } else { ("ask", format!("{label} on a tier 1 service"), None) })
}

fn brief(data: &Input, title: &str, link: &str, people: &[&OnCall]) -> String {
    let Input { incident, service, alerts, .. } = data;
    let listed = people.iter().map(|p| format!("{} (level {})", esc(&p.name), p.level)).collect::<Vec<_>>().join(", ");
    let mut lines = vec![format!("*{title}*"), format!("{} (tier {}), {} since {} UTC. {link}", esc(&service.name), service.tier, incident.status, &incident.created_at[11..16]),
        format!("On call: {}", if listed.is_empty() { "nobody found, page the duty manager" } else { &listed })];
    lines.push(if alerts.is_empty() { "No alert details were available." } else { "Alerts:" }.into());
    lines.extend(alerts.iter().take(3).map(|a| format!("- {}", esc(a))));
    if alerts.len() > 3 { lines.push(format!("- and {} more", alerts.len() - 3)); }
    lines.push(service.runbook_url.as_ref().map_or("No runbook is registered for this service.".into(), |u| format!("Runbook: {u}")));
    lines.extend(service.dashboard_url.iter().map(|u| format!("Dashboard: {u}")));
    lines.extend(incident.bridge_url.iter().map(|u| format!("Call: {u}")));
    lines.join("\n")
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let Input { now, incident, service, settings: cfg, .. } = &data;
    let (action, reason, target) = choose(&data)?;
    let top = cfg.priority_order.first();
    let label = incident.priority.as_deref().unwrap_or("No priority");
    let (title, link) = (format!("{label}: {}", esc(&incident.title)), format!("<{}|PagerDuty #{}>", incident.url, incident.number));
    let opens = ["open", "ask"].contains(&action);
    let people = if opens || action == "update" { responders(&data.oncalls, if incident.priority.as_ref() == top { 2 } else { 1 }) } else { vec![] };
    let age = minutes(target.map_or(&incident.created_at, |t| &t.opened_at), now)?;
    let text = match action {
        "open" | "ask" => brief(&data, &title, &link, &people),
        "join" => format!("Another incident on {}: *{title}*. {link}\nIt is tracked here because this channel opened {} ago. If it is a separate problem, raise its priority in PagerDuty and it gets its own channel.", esc(&service.name), span(age)),
        "update" => format!("*{title}*\nThis incident was updated: {reason}. {link}"),
        "close" => format!("Resolved after {}: *{title}*. {link}\nWrite down what is still unclear while it is fresh.", span(age)),
        _ => String::new(),
    };
    // A review is due after every top incident, and after any other that ran long.
    let review = action == "close" && (target.and_then(|t| t.priority.as_ref()) == top || age >= cfg.review_minutes);
    let name = if opens { Some(channel_name(incident.number, &incident.title)) } else { target.map(|t| t.channel_name.clone()) };
    let topic: String = format!("{} | {} | {}", if action == "close" { "RESOLVED" } else { label }, service.name, incident.url).chars().take(250).collect();
    Ok(json!({ "action": action, "reason": reason, "channelName": name, "channelId": target.map(|t| &t.channel_id),
        "people": people.iter().map(|p| json!({ "name": p.name, "email": p.email, "level": p.level })).collect::<Vec<_>>(), "text": text, "topic": topic, "review": review, "minutes": age }))
}

// Act

fn slack_api(k: &mut Kit, step: &str, method: &str, body: Value) -> Result<Value> {
    k.send(step, "POST", &format!("https://slack.com/api/{method}"), Req { body: Some(body), auth: SLACK_AUTH, ..Default::default() })
}

/// Returns the saved channel, or None when another run opens it or Slack refuses.
fn create_channel(k: &mut Kit, input: &Value, out: &Value) -> Result<Option<Value>> {
    let incident = &input["incident"];
    if list(&k.sql_write("Claim incident", CLAIM, &[incident["id"].clone(), input["service"]["id"].clone(), incident["priority"].clone()])?).is_empty() { return Ok(None); }
    let name = text(out, "channelName");
    let mut made = slack_api(k, "Create channel", "conversations.create", json!({ "name": name, "is_private": false }))?;
    if made["ok"] != true { made = slack_api(k, "Create under second name", "conversations.create", json!({ "name": format!("{name}-b"), "is_private": false }))?; }
    if made["ok"] != true {
        let feed = k.setting("FEED_CHANNEL", "#incidents");
        k.slack("Report failure", &feed, &format!(":warning: No channel could be created for this incident (Slack said {}). Use this channel.\n{}", text(&made, "error"), text(out, "text")))?;
        return Ok(None);
    }
    Ok(Some(k.sql_write("Save channel", SAVE, &[incident["id"].clone(), made["channel"]["id"].clone(), made["channel"]["name"].clone()])?[0].clone()))
}

fn bring_in(k: &mut Kit, input: &Value, out: &Value, saved: &Value) -> Result<()> {
    let channel = text(saved, "channelId");
    let manager = k.setting("DUTY_MANAGER_EMAIL", "duty-manager@example.com");
    let everyone = list(&out["people"]);
    let mut people: Vec<(&str, &str)> = everyone.iter().filter(|p| !text(p, "email").is_empty()).map(|p| (text(p, "name"), text(p, "email"))).collect();
    if people.iter().all(|p| p.1 != manager) { people.push(("Duty manager", &manager)); }
    let mut missing: Vec<&str> = everyone.iter().filter(|p| text(p, "email").is_empty()).map(|p| text(p, "name")).collect();
    let mut users = vec![];
    for (i, (name, email)) in people.iter().enumerate() {
        let r = k.fetch("Find in Slack", "GET", "https://slack.com/api/users.lookupByEmail", Req { query: &[("email", email)], auth: SLACK_AUTH, item: Some(i), ..Default::default() })?;
        if r["ok"] == true && r["user"]["deleted"] != true { users.push(text(&r["user"], "id").to_string()); } else { missing.push(name); }
    }
    if !users.is_empty() { slack_api(k, "Invite people", "conversations.invite", json!({ "channel": channel, "users": users.join(","), "force": true }))?; }
    let note = if missing.is_empty() { String::new() } else { format!("\n:warning: Not reachable in Slack: {}. Phone them.", missing.join(", ")) };
    let posted = k.slack("Post brief", channel, &format!("{}{note}", text(out, "text")))?;
    slack_api(k, "Set topic", "conversations.setTopic", json!({ "channel": channel, "topic": out["topic"] }))?;
    if out["action"] == "update" { return Ok(()); }
    slack_api(k, "Pin brief", "pins.add", json!({ "channel": channel, "timestamp": posted["message"]["ts"] }))?;
    let (feed, from) = (k.setting("FEED_CHANNEL", "#incidents"), k.setting("PAGERDUTY_FROM", "incident-bot@example.com"));
    k.slack("Announce in feed", &feed, &format!("Incident channel <#{channel}> is open. {}", text(out, "topic")))?;
    let url = format!("https://api.pagerduty.com/incidents/{}/notes", encode(text(&input["incident"], "id")));
    let body = json!({ "note": { "content": format!("Slack channel: #{}", text(saved, "channelName")) } });
    k.send("Note in PagerDuty", "POST", &url, Req { body: Some(body), headers: &[PD_JSON, ("From", &from)], auth: PD_AUTH, ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (incident, event, channel, message) = (&input["incident"], &input["event"]["id"], text(out, "channelId"), text(out, "text"));
    k.sql_write("Log decision", "UPDATE incident_events SET action = $2, reason = $3 WHERE event_id = $1 RETURNING event_id", &[event.clone(), out["action"].clone(), out["reason"].clone()])?;
    match text(out, "action") {
        action @ ("open" | "ask") => {
            let triage = k.setting("TRIAGE_CHANNEL", "#incident-triage");
            if action == "ask" && !k.approval("Ask triage", &triage, &format!("{message}\n\nOpen an incident channel? Reason for asking: {}.", text(out, "reason")))? {
                k.sql_write("Log declined", "UPDATE incident_events SET action = 'declined' WHERE event_id = $1 RETURNING event_id", &[event.clone()])?;
            } else if let Some(saved) = create_channel(k, input, out)? { bring_in(k, input, out, &saved)?; }
        }
        "update" => {
            let saved = k.sql_write("Save new priority", REPRIORITISE, &[incident["id"].clone(), incident["priority"].clone()])?[0].clone();
            bring_in(k, input, out, &saved)?;
        }
        "join" => {
            k.slack("Post in open channel", channel, message)?;
            k.sql_write("Link to that channel", LINK, &[incident["id"].clone(), incident["priority"].clone(), out["channelId"].clone()])?;
        }
        "close" => {
            k.slack("Post resolution", channel, message)?;
            slack_api(k, "Mark topic resolved", "conversations.setTopic", json!({ "channel": channel, "topic": out["topic"] }))?;
            k.sql_write("Close record", "UPDATE incident_channels SET closed_at = now() WHERE incident_id = $1 RETURNING incident_id", &[incident["id"].clone()])?;
            if out["review"] == true {
                let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
                let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
                    "summary": format!("Incident review: #{} {}", incident["number"], text(incident, "title")),
                    "description": format!("Lasted {} minutes. Slack channel: #{}. {}", out["minutes"], text(out, "channelName"), text(incident, "url")) } });
                k.send("Open review task", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
            }
        }
        _ => {}
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
