//! Alert deduplication and routing for Alertmanager. See ../README.md.
use adesk::chrono::{DateTime, Utc};
use adesk::{json, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const PAGERDUTY: &str = "https://events.pagerduty.com/v2/enqueue";
const REJECT: &str = "INSERT INTO alert_rejects (problem, payload) VALUES ($1, $2::jsonb) RETURNING id";
const CLAIM: &str = r#"INSERT INTO alert_deliveries AS d (delivery_id, claimed_at, finished)
VALUES (encode(sha256(convert_to($1, 'UTF8')), 'hex'), now(), false)
ON CONFLICT (delivery_id) DO UPDATE SET claimed_at = now(), finished = false
WHERE (d.finished AND d.claimed_at < now() - interval '4 minutes') OR (NOT d.finished AND d.claimed_at < now() - interval '2 minutes')
RETURNING delivery_id AS "deliveryId""#;
const COPY: &str = "SELECT finished FROM alert_deliveries WHERE delivery_id = encode(sha256(convert_to($1, 'UTF8')), 'hex')";
const STATE: &str = r#"WITH mine AS (SELECT * FROM alert_state WHERE alert_key IN (SELECT jsonb_array_elements_text($1::jsonb)))
SELECT alert_key AS "alertKey", severity, notified_severity AS "notifiedSeverity", notified_open AS "notifiedOpen", open, changes, flapping, occurrences, page_key AS "pageKey",
  to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "openedAt",
  to_char(last_seen_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "lastSeenAt",
  to_char(last_notified_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "lastNotifiedAt"
FROM alert_state
WHERE alert_key IN (SELECT alert_key FROM mine) OR page_key = $2 OR page_key IN (SELECT page_key FROM mine)
ORDER BY alert_key"#;
const ROUTES: &str = "SELECT service, team, channel, tier FROM service_routes WHERE service IN (SELECT jsonb_array_elements_text($1::jsonb)) ORDER BY service";
const WINDOWS: &str = r#"SELECT service, environment, alertname, reason,
  to_char(starts_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "startsAt",
  to_char(ends_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "endsAt"
FROM maintenance_windows WHERE ends_at > now() ORDER BY starts_at, id"#;
const SAVE: &str = r#"INSERT INTO alert_state (alert_key, severity, notified_severity, notified_open, open, opened_at, last_seen_at, last_notified_at, page_key, changes, flapping, occurrences)
SELECT "alertKey", severity, "notifiedSeverity", "notifiedOpen", open, "openedAt", "lastSeenAt", "lastNotifiedAt", "pageKey", changes, flapping, occurrences
FROM jsonb_to_recordset($1::jsonb) AS r("alertKey" text, severity text, "notifiedSeverity" text, "notifiedOpen" int, open jsonb, "openedAt" timestamptz, "lastSeenAt" timestamptz, "lastNotifiedAt" timestamptz, "pageKey" text, changes jsonb, flapping boolean, occurrences int)
ON CONFLICT (alert_key) DO UPDATE SET severity = EXCLUDED.severity, notified_severity = EXCLUDED.notified_severity, notified_open = EXCLUDED.notified_open, open = EXCLUDED.open, opened_at = EXCLUDED.opened_at,
  last_seen_at = EXCLUDED.last_seen_at, last_notified_at = EXCLUDED.last_notified_at, page_key = EXCLUDED.page_key, changes = EXCLUDED.changes, flapping = EXCLUDED.flapping, occurrences = EXCLUDED.occurrences
WHERE alert_state.last_seen_at <= EXCLUDED.last_seen_at
RETURNING alert_key"#;
const LOG: &str = r#"INSERT INTO alert_decisions (alert_key, action, reason, service, team, decided_at)
SELECT "alertKey", action, reason, service, team, $2::timestamptz FROM jsonb_to_recordset($1::jsonb) AS r("alertKey" text, action text, reason text, service text, team text)
RETURNING id"#;
const FINISH: &str = "UPDATE alert_deliveries SET finished = true WHERE delivery_id = encode(sha256(convert_to($1, 'UTF8')), 'hex') RETURNING delivery_id";

#[derive(Deserialize)]
struct Input { now: String, delivery: Delivery, alerts: Vec<Alert>, states: Vec<State>, services: Vec<Service>, windows: Vec<Window>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delivery { storm_key: String, truncated: i64 }

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Alert { key: String, fingerprint: String, status: String, name: String, service: String, environment: String, severity: String, summary: String, runbook_url: String, source_url: String, starts_at: String }

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct State {
    alert_key: String, severity: String, notified_severity: Option<String>, notified_open: usize, open: Vec<String>, changes: Vec<String>, flapping: bool,
    opened_at: String, last_seen_at: String, last_notified_at: Option<String>, page_key: Option<String>, occurrences: i64,
}

#[derive(Deserialize, Clone)]
struct Service { service: String, team: String, channel: String, tier: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window { service: Option<String>, environment: Option<String>, alertname: Option<String>, reason: String, starts_at: String, ends_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    default_channel: String, page_max_tier: i64, reminder_minutes: BTreeMap<String, f64>, flap_window_minutes: f64, flap_start: usize, flap_stop: usize, storm_size: usize, stale_hours: f64,
}

struct Judged { key: String, lead: Alert, prior: Option<State>, state: State, action: &'static str, reason: String, owned: bool, route: Service }

// Collect

fn text(options: &[&Value]) -> String { options.iter().filter_map(|v| v.as_str()).find(|s| !s.is_empty()).unwrap_or_default().into() }

/// FNV-1a keeps a shortened or cleaned key distinct from its neighbours.
fn fnv(s: &str) -> String { format!("{:08x}", s.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193))) }

/// PagerDuty allows 255 characters in a dedup key.
fn safe_key(raw: &str) -> String {
    let s: String = raw.chars().map(|c| if c.is_ascii_graphic() { c } else { '_' }).collect();
    if s == raw && s.len() <= 255 { s } else { format!("{}#{}", &s[..s.len().min(240)], fnv(raw)) }
}

fn find_problem(alerts: &[Value]) -> Option<String> {
    if alerts.is_empty() { return Some("the payload has no alerts".into()); }
    let ok = |a: &Value| (a["status"] == "firing" || a["status"] == "resolved") && !text(&[&a["fingerprint"]]).is_empty() && !text(&[&a["labels"]["alertname"]]).is_empty()
        && a["startsAt"].as_str().is_some_and(|s| DateTime::parse_from_rfc3339(s).is_ok());
    alerts.iter().position(|a| !ok(a)).map(|i| format!("alert {} lacks a valid status, fingerprint, startsAt or alertname", i + 1))
}

fn normalise(a: &Value, key_labels: &Value) -> Result<Value> {
    let (labels, notes) = (&a["labels"], &a["annotations"]);
    let environment = text(&[&labels["environment"], &labels["env"], &json!("unknown")]).to_lowercase();
    let parts: Vec<String> = key_labels.as_array().into_iter().flatten().filter_map(|l| {
        let (name, value) = (l.as_str()?, text(&[&labels[l.as_str()?]]));
        (!value.is_empty()).then(|| format!("{name}={value}"))
    }).collect();
    let severity = match text(&[&labels["severity"]]).to_lowercase().as_str() { "page" | "critical" | "crit" => "critical", "warning" | "warn" => "warning", "info" | "none" => "info", _ => "error" };
    let starts = DateTime::parse_from_rfc3339(a["startsAt"].as_str().unwrap_or_default())?.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    Ok(json!({
        "key": safe_key(&parts.join("|")), "fingerprint": a["fingerprint"], "status": a["status"], "name": labels["alertname"], "service": text(&[&labels["service"], &labels["job"], &json!("unknown")]),
        "environment": match environment.as_str() { "prod" | "live" => "production", e => e }, "severity": severity, "summary": text(&[&notes["summary"], &notes["description"], &notes["message"]]),
        "runbookUrl": text(&[&notes["runbook_url"]]), "sourceUrl": text(&[&a["generatorURL"]]), "startsAt": starts }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (body, now) = (k.event("Alertmanager webhook")?, k.now());
    let raw = body["alerts"].as_array().cloned().unwrap_or_default();
    if let Some(problem) = find_problem(&raw) {
        k.sql_write("Keep rejected payload", REJECT, &[json!(problem), body])?;
        let channel = k.setting("PLATFORM_CHANNEL", "#platform");
        k.slack("Warn platform team", &channel, &format!(":warning: An alert delivery could not be read: {problem}. It is saved in alert_rejects. Check Alertmanager directly."))?;
        k.stop(&format!("Rejected: {problem}"));
    }

    let group = text(&[&body["groupKey"]]);
    let mut parts: Vec<String> = raw.iter().map(|a| format!("{} {} {}", text(&[&a["fingerprint"]]), text(&[&a["status"]]), text(&[&a["startsAt"]]))).collect();
    parts.sort();
    let id = json!(format!("{}\n{group}\n{}", text(&[&body["receiver"]]), parts.join("\n")));
    if k.sql_write("Claim delivery", CLAIM, std::slice::from_ref(&id))?.as_array().is_none_or(|r| r.is_empty()) {
        if k.sql_rows("Look up other copy", COPY, &[id])?[0]["finished"] == true { k.stop("Duplicate delivery"); }
        if !k.live { k.stop("Another run is handling this delivery"); }
        return Err("Another run is handling this delivery. Retry in 2 minutes".into());
    }

    let key_labels = k.setting_json("KEY_LABELS", json!(["alertname", "cluster", "namespace", "service", "environment"]))?;
    let alerts = raw.iter().map(|a| normalise(a, &key_labels)).collect::<Result<Vec<_>>>()?;
    let storm_key = format!("storm|{}", fnv(&group));
    let unique = |field: &str| {
        let mut seen: Vec<&Value> = vec![];
        for a in &alerts { if !seen.contains(&&a[field]) { seen.push(&a[field]); } }
        json!(seen)
    };
    let states = k.sql_rows("Read alert state", STATE, &[unique("key"), json!(storm_key)])?;
    let services = k.sql_rows("Read service routes", ROUTES, &[unique("service")])?;
    let windows = k.sql_rows("Read maintenance windows", WINDOWS, &[])?;
    Ok(json!({ "now": now, "delivery": { "text": id, "stormKey": storm_key, "truncated": body["truncatedAlerts"].as_i64().unwrap_or(0) }, "alerts": alerts, "states": states, "services": services, "windows": windows, "settings": {
        "defaultChannel": k.setting("DEFAULT_CHANNEL", "#alerts-triage"), "pageMaxTier": k.setting_json("PAGE_MAX_TIER", json!(2))?,
        "reminderMinutes": k.setting_json("REMINDER_MINUTES", json!({ "critical": 60, "error": 240, "warning": 1440 }))?, "flapWindowMinutes": k.setting_json("FLAP_WINDOW_MINUTES", json!(60))?,
        "flapStart": k.setting_json("FLAP_START", json!(6))?, "flapStop": k.setting_json("FLAP_STOP", json!(3))?, "stormSize": k.setting_json("STORM_SIZE", json!(4))?, "staleHours": k.setting_json("STALE_HOURS", json!(24))? } }))
}

// Decide

fn rank(severity: &str) -> usize { ["info", "warning", "error", "critical"].iter().position(|s| *s == severity).unwrap_or(0) }
fn escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } // Slack's three control characters
fn icon(action: &str) -> Option<&'static str> {
    match action { "page" => Some(":rotating_light:"), "notify" => Some(":warning:"), "unstable" => Some(":wavy_dash:"), "resolve" => Some(":white_check_mark:"), _ => None }
}
fn minutes(from: &str, to: &str) -> Result<f64> { Ok((DateTime::parse_from_rfc3339(to)? - DateTime::parse_from_rfc3339(from)?).num_milliseconds() as f64 / 60000.0) }
fn unique(items: impl Iterator<Item = String>) -> String {
    let mut seen: Vec<String> = vec![];
    for i in items { if !seen.contains(&i) { seen.push(i); } }
    seen.join(", ")
}

fn in_window(w: &Window, lead: &Alert, now: &str) -> Result<bool> {
    let fits = |want: &Option<String>, got: &str| want.as_deref().is_none_or(|v| v == got);
    Ok(fits(&w.service, &lead.service) && fits(&w.environment, &lead.environment) && fits(&w.alertname, &lead.name) && minutes(&w.starts_at, now)? >= 0.0 && minutes(now, &w.ends_at)? > 0.0)
}

/// What to do about one alert key, given what is open now and what people were already told.
fn choose(lead: &Alert, prior: Option<&State>, next: &State, may_page: bool, window: Option<&Window>, now: &str, cfg: &Settings) -> Result<(&'static str, String)> {
    let (open, severity) = (next.open.len(), next.severity.as_str());
    let was_open = prior.is_some_and(|p| !p.open.is_empty());
    let tell = if may_page { "page" } else { "notify" };
    let churn = format!("{} changes in {} min", next.changes.len(), cfg.flap_window_minutes);
    if !was_open && open == 0 { return Ok(("ignore", "Resolved, but never opened here".into())); }
    if let (true, Some(w)) = (open > 0, window) { return Ok(("hold", format!("Maintenance: {}", w.reason))); }
    if next.flapping {
        if open > 0 && may_page && prior.is_none_or(|p| p.page_key.is_none()) { return Ok(("page", format!("Unstable: {churn}"))); }
        if !prior.is_some_and(|p| p.flapping) && severity != "info" { return Ok(("unstable", format!("Unstable: {churn}. Muted until it settles"))); }
        return Ok(("hold", format!("Still unstable: {churn}")));
    }
    let Some(p) = prior.filter(|_| was_open) else {
        return Ok(if severity == "info" { ("hold", "Info level is only recorded".into()) } else { (tell, "New".into()) });
    };
    let age = minutes(&p.opened_at, now)?.floor();
    if open == 0 { return Ok(if p.last_notified_at.is_some() { ("resolve", format!("Resolved after {age} min")) } else { ("hold", "Closed before anyone was told".into()) }); }
    if severity == "info" { return Ok(("hold", "Info level is only recorded".into())); }
    let Some(told) = &p.last_notified_at else { return Ok((tell, "Still firing, and nobody was told yet".into())); };
    let before = p.notified_severity.as_deref().unwrap_or("info");
    if rank(severity) > rank(before) { return Ok((tell, format!("Raised from {before} to {severity}"))); }
    if open >= 2 * p.notified_open.max(1) { return Ok(("notify", format!("Spread from {} to {open} instances", p.notified_open))); }
    if minutes(told, now)? >= *cfg.reminder_minutes.get(severity).ok_or("reminderMinutes lacks a severity")? { return Ok(("notify", format!("Still firing after {age} min"))); }
    Ok(("hold", format!("Repeat for {}", lead.name)))
}

fn judge(key: &str, prior: Option<&State>, data: &Input) -> Result<Judged> {
    let (now, cfg) = (data.now.as_str(), &data.settings);
    let alerts: Vec<&Alert> = data.alerts.iter().filter(|a| a.key == key).collect();
    let firing: Vec<&Alert> = alerts.iter().copied().filter(|a| a.status == "firing").collect();
    let pool = if firing.is_empty() { &alerts } else { &firing };
    let lead = *pool.iter().min_by_key(|a| (3 - rank(&a.severity), &a.fingerprint)).ok_or("no alerts for this key")?;
    let live: BTreeSet<&String> = firing.iter().map(|a| &a.fingerprint).collect();
    let mut open: BTreeSet<&String> = prior.map(|p| p.open.iter().collect()).unwrap_or_default();
    let was_open = !open.is_empty();
    open.extend(&live);
    for a in &alerts { if !live.contains(&a.fingerprint) { open.remove(&a.fingerprint); } }
    let stamp = format!("{}Z", &now[..19]);
    let mut changes = vec![];
    for c in prior.map(|p| p.changes.as_slice()).unwrap_or_default() { if minutes(c, now)? < cfg.flap_window_minutes { changes.push(c.clone()); } }
    if was_open == open.is_empty() { changes.push(stamp.clone()); }
    let was_flapping = prior.is_some_and(|p| p.flapping);
    let flapping = changes.len() >= if was_flapping { cfg.flap_stop } else { cfg.flap_start };
    let mut state = State {
        alert_key: key.into(), severity: prior.filter(|_| firing.is_empty()).map_or(&lead.severity, |p| &p.severity).clone(), open: open.into_iter().cloned().collect(), changes, flapping,
        notified_severity: None, notified_open: 0, last_notified_at: None, page_key: None,
        opened_at: prior.filter(|_| was_open).map_or(&lead.starts_at, |p| &p.opened_at).clone(), last_seen_at: stamp.clone(), occurrences: prior.map_or(0, |p| p.occurrences) + 1,
    };
    let owner = data.services.iter().find(|s| s.service == lead.service);
    let route = owner.cloned().unwrap_or_else(|| Service { service: lead.service.clone(), team: "unowned".into(), channel: cfg.default_channel.clone(), tier: 1 });
    let may_page = state.severity == "critical" && lead.environment == "production" && route.tier <= cfg.page_max_tier;
    let mut window = None;
    for w in &data.windows { if window.is_none() && in_window(w, lead, now)? { window = Some(w); } }
    let (action, reason) = choose(lead, prior, &state, may_page, window, now, cfg)?;

    // What people know carries over until the alert closes.
    if let Some(p) = prior.filter(|_| (was_open || was_flapping) && (!state.open.is_empty() || flapping)) {
        (state.notified_severity, state.notified_open, state.last_notified_at, state.page_key) = (p.notified_severity.clone(), p.notified_open, p.last_notified_at.clone(), p.page_key.clone());
    }
    if ["page", "notify", "unstable"].contains(&action) {
        (state.notified_severity, state.notified_open, state.last_notified_at) = (Some(state.severity.clone()), state.open.len(), Some(stamp));
    }
    if action == "page" { state.page_key = Some(key.into()); }
    Ok(Judged { key: key.into(), lead: lead.clone(), prior: prior.cloned(), state, action, reason, owned: owner.is_some(), route })
}

fn line(j: &Judged, grouped: bool) -> String {
    let (lead, mark) = (&j.lead, icon(j.action).unwrap_or_default());
    let mut rows = vec![format!("{mark} *{}* on {} ({}, {}, {} open). {}.{}", escape(&lead.name), escape(&lead.service), escape(&lead.environment), j.state.severity, j.state.open.len(), escape(&j.reason),
        if j.action == "page" && grouped { " Grouped into one page." } else { "" })];
    if j.action != "resolve" {
        if !lead.summary.is_empty() { rows.push(format!("> {}", escape(&lead.summary))); }
        if !lead.runbook_url.is_empty() { rows.push(format!("> Runbook: {}", escape(&lead.runbook_url))); }
        if !j.owned { rows.push(format!("> No owner on record. Add {} to service_routes.", escape(&lead.service))); }
        if j.action == "unstable" && j.state.page_key.is_some() { rows.push("> The page stays open. Close it by hand once this is fixed.".into()); }
    }
    rows.join("\n")
}

fn cut(s: String) -> String { s.chars().take(1000).collect() } // PagerDuty allows 1024

fn describe(j: &Judged) -> Value {
    let lead = &j.lead;
    let links: Vec<Value> = [("Runbook", &lead.runbook_url), ("Alert source", &lead.source_url)].iter().filter(|(_, h)| !h.is_empty()).map(|(t, h)| json!({ "href": h, "text": t })).collect();
    let what = if lead.summary.is_empty() { &j.reason } else { &lead.summary };
    json!({ "dedupKey": j.state.page_key, "summary": cut(format!("{} on {}: {what}", lead.name, lead.service)), "source": lead.service, "component": lead.service,
        "group": lead.environment, "class": lead.name, "timestamp": lead.starts_at, "links": links, "details": { "team": j.route.team, "reason": j.reason, "alerts": [j.key] } })
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let mut recent: BTreeMap<&str, &State> = BTreeMap::new();
    for s in &data.states { if minutes(&s.last_seen_at, &data.now)? <= data.settings.stale_hours * 60.0 { recent.insert(&s.alert_key, s); } }
    let keys: BTreeSet<&str> = data.alerts.iter().map(|a| a.key.as_str()).collect();
    let mut judged = keys.iter().map(|key| judge(key, recent.get(key).copied(), &data)).collect::<Result<Vec<_>>>()?;

    // Many new pages at once are one problem, so they share one incident. Later arrivals join it while it is open.
    let storm = Some(data.delivery.storm_key.clone());
    let count = judged.iter().filter(|j| j.action == "page").count();
    let grouped = count > 0 && (count >= data.settings.storm_size || recent.values().any(|s| s.page_key == storm && !s.open.is_empty()));
    if grouped { for j in judged.iter_mut().filter(|j| j.action == "page") { j.state.page_key = storm.clone(); } }
    let paging: Vec<&Judged> = judged.iter().filter(|j| j.action == "page").collect();
    let mut pages: Vec<Value> = paging.iter().map(|j| describe(j)).collect();
    if grouped {
        let names = unique(paging.iter().map(|j| format!("{} on {}", j.lead.name, j.lead.service)));
        let mut page = pages.swap_remove(0);
        page["summary"] = json!(cut(format!("{count} critical alert(s) in one storm: {names}")));
        page["class"] = json!("alert storm");
        page["details"] = json!({ "team": unique(paging.iter().map(|j| j.route.team.clone())), "reason": "Grouped storm", "alerts": paging.iter().map(|j| &j.key).collect::<Vec<_>>() });
        pages = vec![page];
    }

    // A shared incident closes only when nothing in it is open any more.
    let mut after = recent.clone();
    for j in &judged { after.insert(&j.key, &j.state); }
    let mut closing: Vec<&String> = vec![];
    for key in judged.iter().filter(|j| j.action == "resolve").filter_map(|j| j.prior.as_ref()?.page_key.as_ref()) { if !closing.contains(&key) { closing.push(key); } }
    closing.retain(|key| !after.values().any(|s| s.page_key.as_ref() == Some(*key) && !s.open.is_empty()));
    let resolves: Vec<Value> = closing.iter().map(|key| json!({ "dedupKey": key })).collect();

    let told: Vec<&Judged> = judged.iter().filter(|j| icon(j.action).is_some()).collect();
    let mut lines: Vec<(&str, String)> = told.iter().map(|j| (j.route.channel.as_str(), line(j, grouped))).collect();
    if data.delivery.truncated > 0 {
        lines.push((&data.settings.default_channel, format!(":scissors: Alertmanager cut {} alert(s) from this delivery. Raise max_alerts or split the group.", data.delivery.truncated)));
    }
    let mut channels: Vec<(&str, Vec<String>)> = vec![];
    for (channel, text) in lines {
        match channels.iter_mut().find(|(c, _)| *c == channel) { Some((_, l)) => l.push(text), None => channels.push((channel, vec![text])) }
    }
    let posts: Vec<Value> = channels.iter().map(|(c, l)| json!({ "channel": c, "text": l.join("\n") })).collect();
    Ok(json!({
        "status": if pages.is_empty() && resolves.is_empty() && posts.is_empty() { "quiet" } else { "send" },
        "counts": { "alerts": data.alerts.len(), "keys": keys.len(), "told": told.len(), "held": keys.len() - told.len() },
        "decisions": judged.iter().map(|j| json!({ "alertKey": j.key, "action": j.action, "reason": j.reason, "service": j.lead.service, "team": j.route.team })).collect::<Vec<_>>(),
        "pages": pages, "resolves": resolves, "posts": posts, "states": judged.iter().filter(|j| j.action != "ignore").map(|j| &j.state).collect::<Vec<_>>(),
    }))
}

// Act

fn pagerduty(k: &mut Kit, step: &str, mut body: Value) -> Result<()> {
    // As in n8n, the credential adds the key last. The recorded request leaves it out.
    if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
    k.send(step, "POST", PAGERDUTY, Req { body: Some(body), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let items = |name: &str| out[name].as_array().cloned().unwrap_or_default();
    for p in items("pages") {
        pagerduty(k, "Page on-call", json!({ "event_action": "trigger", "dedup_key": p["dedupKey"], "links": p["links"], "payload": {
            "summary": p["summary"], "source": p["source"], "severity": "critical", "timestamp": p["timestamp"], "component": p["component"], "group": p["group"], "class": p["class"], "custom_details": p["details"] } }))?;
    }
    for r in items("resolves") {
        pagerduty(k, "Close incident", json!({ "event_action": "resolve", "dedup_key": r["dedupKey"] }))?;
    }
    for p in items("posts") { k.slack("Post to team", p["channel"].as_str().unwrap_or_default(), p["text"].as_str().unwrap_or_default())?; }
    // State is saved only after people were told, so a crash repeats rather than loses.
    k.sql_write("Save alert state", SAVE, &[out["states"].clone()])?;
    k.sql_write("Log every decision", LOG, &[out["decisions"].clone(), data["now"].clone()])?;
    k.sql_write("Finish delivery", FINISH, &[data["delivery"]["text"].clone()])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
