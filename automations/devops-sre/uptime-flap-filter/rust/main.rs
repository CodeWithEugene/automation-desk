//! Hold back uptime alerts until they mean something. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::{thread::sleep, time::Duration};

const GLOBALPING: &str = "https://api.globalping.io/v1/measurements";
const SAVE_EVENT: &str = r#"INSERT INTO uptime_events (monitor_id, status, at, detail) VALUES ($1::int, $2, $3::timestamptz, $4) ON CONFLICT (monitor_id, at, status) DO NOTHING RETURNING id::int AS "eventId""#;
const CARD: &str = r#"SELECT m.id AS "monitorId", c.tier, c.team_channel AS "channel", c.depends_on AS "dependsOn", c.probe_host AS "probeHost", c.probe_path AS "probePath", s.status
FROM (SELECT $1::int AS id) m LEFT JOIN monitor_cards c ON c.monitor_id = m.id LEFT JOIN monitor_state s ON s.monitor_id = m.id"#;
const HISTORY: &str = r#"SELECT id::int AS id, status, to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS at
FROM uptime_events WHERE monitor_id = $1::int AND at > now() - interval '24 hours' ORDER BY uptime_events.at, uptime_events.id"#;
const STATES: &str = r#"SELECT monitor_id AS "monitorId", name, status, paged, to_char(since AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS since
FROM monitor_state WHERE status <> 'ok' ORDER BY monitor_id"#;
const SAVE_STATE: &str = r#"INSERT INTO monitor_state AS m (monitor_id, name, status, paged, since) VALUES ($1::int, $2, $3, $4::boolean, $5::timestamptz)
ON CONFLICT (monitor_id) DO UPDATE SET name = EXCLUDED.name, status = EXCLUDED.status, paged = EXCLUDED.paged, since = EXCLUDED.since
WHERE m.status <> EXCLUDED.status RETURNING monitor_id AS "monitorId""#;
const LATE_PAGE: &str = r#"UPDATE monitor_state SET paged = true WHERE monitor_id = $1::int AND status = 'down' AND since = $2::timestamptz AND NOT paged RETURNING monitor_id AS "monitorId""#;

#[derive(Deserialize)]
struct Input { now: String, event: Event, monitor: Monitor, state: State, history: Vec<Change>, neighbours: Vec<Neighbour>, outside: Option<Votes>, settings: Settings }

#[derive(Deserialize)]
struct Event { status: String, at: String, detail: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Monitor { id: i64, name: String, tier: i64, channel: String, depends_on: Option<i64> }

#[derive(Deserialize)]
struct State { status: String, paged: bool, since: Option<String> }

#[derive(Deserialize)]
struct Change { status: String, at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Neighbour { monitor_id: i64, name: String, status: String }

#[derive(Deserialize)]
struct Votes { ok: i64, failed: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { window_minutes: i64, flap_start: usize, flap_down_minutes: i64, flap_up_minutes: i64, blip_notice: usize, monitor_channel: String }

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }

// Collect

fn wait(k: &Kit, seconds: u64) { if k.live { sleep(Duration::from_secs(seconds)); } }
fn number(k: &Kit, name: &str, default: u64) -> Result<u64> { k.setting_json(name, json!(default))?.as_u64().ok_or_else(|| format!("{name} is not a whole number").into()) }

/// Does one outside probe reach the service? 401, 403 and 429 mean that the probe was blocked, which says nothing about the service.
fn vote(r: &Value) -> Option<bool> {
    match (text(r, "status"), r["statusCode"].as_i64()) {
        ("failed", _) => (r["failureSource"] == "target").then_some(false),
        ("finished", Some(401 | 403 | 429)) => None,
        ("finished", Some(code)) => Some(code < 400),
        _ => None,
    }
}

fn ask_outside(k: &mut Kit, card: &Value) -> Result<Value> {
    let path = Some(text(card, "probePath")).filter(|p| !p.is_empty()).unwrap_or("/");
    let body = json!({ "type": "http", "target": card["probeHost"], "locations": [{ "continent": "EU" }, { "continent": "NA" }, { "continent": "AS" }],
        "measurementOptions": { "protocol": "HTTPS", "request": { "method": "GET", "path": path } } });
    let started = k.fetch("Start outside check", "POST", GLOBALPING, Req { body: Some(body), soft: true, ..Default::default() })?;
    let id = text(&started, "id");
    if id.is_empty() { return Ok(Value::Null); }
    wait(k, 15);
    let reply = k.fetch("Read outside result", "GET", &format!("{GLOBALPING}/{}", encode(id)), Req { soft: true, ..Default::default() })?;
    let votes: Vec<bool> = list(&reply["results"]).iter().filter_map(|r| vote(&r["result"])).collect();
    let ok = votes.iter().filter(|v| **v).count();
    Ok(if votes.len() >= 2 { json!({ "ok": ok, "failed": votes.len() - ok }) } else { Value::Null })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Uptime Kuma webhook")?;
    let (beat, monitor) = (&body["heartbeat"], &body["monitor"]);
    // A test message has no heartbeat. Pending and maintenance are not outages.
    let status = match beat["status"].as_i64() { Some(1) => "up", Some(0) => "down", _ => "" };
    if status.is_empty() || monitor.is_null() || text(beat, "time").is_empty() { k.stop("Not an up or down message"); }
    let id = &beat["monitorID"];
    let at = format!("{}Z", text(beat, "time").chars().take(19).collect::<String>().replace(' ', "T"));
    let detail: String = text(beat, "msg").chars().take(300).collect();
    let saved = k.sql_write("Save event", SAVE_EVENT, &[id.clone(), json!(status), json!(at), json!(detail)])?;
    if list(&saved).is_empty() { k.stop("This event was delivered before"); }

    let (flap_down, flap_up) = (number(k, "FLAP_DOWN_MINUTES", 10)?, number(k, "FLAP_UP_MINUTES", 20)?);
    let card = k.sql_rows("Read monitor card", CARD, &[id.clone()])?[0].clone();
    let down = status == "down";
    // Most blips are over before this ends.
    let hold = if card["status"] == "flapping" { 60 * if down { flap_down } else { flap_up } } else if down { number(k, "DOWN_SECONDS", 90)? } else { number(k, "UP_SECONDS", 300)? };
    wait(k, hold);

    let history = k.sql_rows("Read last 24 hours", HISTORY, &[id.clone()])?;
    let states = list(&k.sql_rows("Read open states", STATES, &[])?);
    let own = states.iter().find(|s| s["monitorId"] == *id);
    let still_down = down && list(&history).last().is_some_and(|h| h["status"] == "down");
    let outside = if still_down && own.is_none_or(|s| s["status"] != "down") && !text(&card, "probeHost").is_empty() { ask_outside(k, &card)? } else { Value::Null };
    let neighbours: Vec<Value> = states.iter().filter(|s| s["monitorId"] != *id).map(|s| json!({ "monitorId": s["monitorId"], "name": s["name"], "status": s["status"] })).collect();
    let channel = card["channel"].as_str().map(String::from).unwrap_or_else(|| k.setting("DEFAULT_CHANNEL", "#uptime"));
    Ok(json!({
        "now": k.now(), "event": { "id": saved[0]["eventId"], "status": status, "at": at, "detail": detail },
        "monitor": { "id": id, "name": monitor["name"], "tier": card["tier"].as_i64().unwrap_or(3), "channel": channel, "dependsOn": card["dependsOn"] },
        "state": own.map_or(json!({ "status": "ok", "paged": false, "since": null }), |s| json!({ "status": s["status"], "paged": s["paged"], "since": s["since"] })),
        "history": history, "neighbours": neighbours, "outside": outside,
        "settings": { "windowMinutes": number(k, "WINDOW_MINUTES", 60)?, "flapStart": number(k, "FLAP_START", 6)?, "flapDownMinutes": flap_down, "flapUpMinutes": flap_up,
            "blipNotice": number(k, "BLIP_NOTICE", 4)?, "monitorChannel": k.setting("MONITOR_CHANNEL", "#monitoring-host") },
    }))
}

// Decide

fn minutes(from: &str, to: &str) -> Result<i64> { Ok((DateTime::parse_from_rfc3339(to)? - DateTime::parse_from_rfc3339(from)?).num_milliseconds().div_euclid(60000)) }
fn span(m: i64) -> String { if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) } }
fn quiet(reason: &str) -> Value { json!({ "route": "quiet", "reason": reason, "channel": "", "text": "", "next": null, "page": null, "ticket": null, "checkBack": false }) }
fn acting(reason: &str, channel: &str, said: String, status: &str, since: &str, paged: bool) -> Value {
    json!({ "route": "act", "reason": reason, "channel": channel, "text": said, "next": { "status": status, "since": since, "paged": paged }, "page": null, "ticket": null, "checkBack": false })
}

fn run(data: Value) -> Result<Value> {
    let Input { now, event, monitor, state, history, neighbours, outside, settings: cfg } = serde_json::from_value(data)?;
    // Uptime Kuma can repeat a "down" message. Only a change of state counts.
    let changes: Vec<&Change> = history.iter().enumerate().filter(|(i, h)| *i == 0 || h.status != history[i - 1].status).map(|(_, h)| h).collect();
    let current = changes.last().ok_or("no history")?;
    let mut recent = vec![];
    for c in &changes { if minutes(&c.at, &now)? < cfg.window_minutes { recent.push(c); } }
    let (name, key, team) = (format!("*{}*", monitor.name), format!("uptime-{}", monitor.id), monitor.channel.as_str());
    let others = neighbours.iter().any(|n| n.status == "local"); // one report is enough when the monitoring host loses its own network

    // Checked first: during fast flapping every event is overtaken by the next one, and no run would ever speak.
    if state.status != "flapping" && recent.len() >= cfg.flap_start {
        let reason = format!("{} changes in {} minutes", recent.len(), cfg.window_minutes);
        let said = format!(":wavy_dash: {name} is flapping: {reason}. Further up and down messages are held back until it is stable. You will hear about it again if it stays down for {} minutes or up for {} minutes.", cfg.flap_down_minutes, cfg.flap_up_minutes);
        let mut out = acting(&reason, team, said, "flapping", &recent[0].at, state.paged);
        let listed = recent.iter().map(|c| format!("{} UTC {}", &c.at[11..19], c.status)).collect::<Vec<_>>().join("\n");
        out["ticket"] = json!({ "summary": format!("{} is flapping", monitor.name), "description": format!("{listed}\n\nLook for a restart loop, a health check with a short timeout, or one bad server behind a load balancer.") });
        return Ok(out);
    }
    if current.status != event.status || changes.iter().any(|c| c.at > event.at) { return Ok(quiet("a newer change overtook this event")); }

    if event.status == "up" {
        if state.status == "ok" {
            let outages = changes.iter().filter(|c| c.status == "down").count();
            let mut out = quiet(&format!("short outage number {outages} in 24 hours"));
            if outages == cfg.blip_notice {
                out["route"] = json!("notice");
                out["channel"] = json!(team);
                out["text"] = json!(format!(":mag: {name} had {outages} short outages in 24 hours. None lasted long enough for an alert, but together they deserve a look."));
            }
            return Ok(out);
        }
        let lasted = span(minutes(state.since.as_deref().ok_or("an open state needs a start")?, &current.at)?);
        let said = match state.status.as_str() {
            "down" => format!(":white_check_mark: {name} is up again after {lasted}."),
            "flapping" => format!(":white_check_mark: {name} is stable again. It was flapping for {lasted}."),
            "local" if !others => format!(":white_check_mark: The monitoring host can reach {name} again after {lasted}. No other monitor is affected now."),
            _ => String::new(),
        };
        let mut out = acting(&format!("stable after {}", state.status), if state.status == "local" { &cfg.monitor_channel } else { team }, said, "ok", &current.at, false);
        if state.paged { out["page"] = json!({ "event_action": "resolve", "dedup_key": key }); }
        return Ok(out);
    }

    if state.status == "down" { return Ok(quiet("this outage is already reported")); }
    if let Some(p) = neighbours.iter().find(|n| Some(n.monitor_id) == monitor.depends_on && n.status == "down") {
        let said = format!(":link: {name} is down together with {0}, which it depends on. Only {0} is alerted.", p.name);
        return Ok(acting(&format!("{} is down", p.name), team, said, "dependent", &current.at, false));
    }
    let proof = match &outside {
        Some(v) if v.ok > v.failed => {
            let said = if others { String::new() } else { format!(":satellite: The monitoring host cannot reach {name}, but {} of {} probes elsewhere can. Check the network of the monitoring host. Nobody was alerted.", v.ok, v.ok + v.failed) };
            return Ok(acting("reachable from outside", &cfg.monitor_channel, said, "local", &current.at, false));
        }
        Some(v) => format!("{} of {} probes in other places fail too", v.failed, v.ok + v.failed),
        None => "not confirmed from outside".into(),
    };
    let page_now = monitor.tier == 1;
    let detail = if event.detail.is_empty() { "No error text." } else { &event.detail };
    let said = format!(":red_circle: {name} has been down for {} ({proof}). {detail}", span(minutes(&current.at, &now)?));
    let mut out = acting(&proof, team, said, "down", &current.at, page_now || state.paged);
    out["checkBack"] = json!(!page_now && !state.paged);
    if page_now {
        out["page"] = json!({ "event_action": "trigger", "dedup_key": key, "payload": { "summary": format!("{} is down", monitor.name), "source": monitor.name, "severity": "critical", "timestamp": current.at,
            "custom_details": { "error": event.detail, "proof": proof } } });
    }
    Ok(out)
}

// Act

fn pager(k: &mut Kit, step: &str, mut body: Value) -> Result<()> {
    if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
    k.send(step, "POST", "https://events.pagerduty.com/v2/enqueue", Req { body: Some(body), ..Default::default() })?;
    Ok(())
}

fn act_on(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (monitor, next, channel) = (&input["monitor"], &out["next"], text(out, "channel"));
    // Before the state is saved, because PagerDuty joins repeats and a lost page is worse.
    if !out["page"].is_null() { pager(k, "Open or close page", out["page"].clone())?; }
    let row = [&monitor["id"], &monitor["name"], &next["status"], &next["paged"], &next["since"]].map(Value::clone);
    let changed = k.sql_write("Save new state", SAVE_STATE, &row)?;
    if list(&changed).is_empty() || text(out, "text").is_empty() { return Ok(()); }
    k.slack("Post to team", channel, text(out, "text"))?;
    if !out["ticket"].is_null() {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let fields = json!({ "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": out["ticket"]["summary"], "description": out["ticket"]["description"] });
        k.send("Open flapping ticket", "POST", &url, Req { body: Some(json!({ "fields": fields })), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    if out["checkBack"] != true { return Ok(()); }
    let late = number(k, "PAGE_AFTER_MINUTES", 30)?;
    wait(k, late * 60);
    if list(&k.sql_write("Claim late page", LATE_PAGE, &[monitor["id"].clone(), next["since"].clone()])?).is_empty() { return Ok(()); }
    let name = text(monitor, "name");
    pager(k, "Page after all", json!({ "event_action": "trigger", "dedup_key": format!("uptime-{}", monitor["id"]), "payload": {
        "summary": format!("{name} is still down after {late} minutes"), "source": name, "severity": "error", "timestamp": next["since"] } }))?;
    k.slack("Say that it was paged", channel, &format!(":rotating_light: *{name}* is still down. The person on call was paged."))?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let action = if out["next"].is_null() { &out["route"] } else { &out["next"]["status"] };
    k.sql_write("Log decision", "UPDATE uptime_events SET action = $2, reason = $3 WHERE id = $1::int RETURNING id", &[input["event"]["id"].clone(), action.clone(), out["reason"].clone()])?;
    match text(out, "route") {
        "notice" => { k.slack("Mention repeated blips", text(out, "channel"), text(out, "text"))?; }
        "act" => act_on(k, input, out)?,
        _ => {}
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
