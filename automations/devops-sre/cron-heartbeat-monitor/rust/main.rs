//! Catch cron jobs that are late, stuck, failing or finishing suspiciously fast. See ../README.md.
use adesk::chrono::{DateTime, Datelike, Timelike};
use adesk::{json, Kit, Req, Result, Value};
use std::collections::{BTreeMap, BTreeSet};

const BAD: [&str; 5] = ["missed", "overrun", "failed", "suspicious", "invalid"];
const PINGS: &str = "SELECT job, event, run_id AS \"runId\", to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS at FROM pings WHERE at > $1::timestamptz - interval '35 days' ORDER BY pings.at";
const STATES: &str = "SELECT job, status, coalesce(to_char(bad_since AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), '') AS \"badSince\", coalesce(to_char(alerted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), '') AS \"alertedAt\", coalesce(to_char(escalated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), '') AS \"escalatedAt\" FROM monitor_state";
const STORE: &str = "INSERT INTO pings (job, event, run_id, at) VALUES ($1, $2, $3, $4::timestamptz) ON CONFLICT (job, run_id, event) DO NOTHING RETURNING job";
const SAVE: &str = "INSERT INTO monitor_state (job, status, bad_since, alerted_at, escalated_at) VALUES ($1, $2, NULLIF($3, '')::timestamptz, NULLIF($4, '')::timestamptz, NULLIF($5, '')::timestamptz) ON CONFLICT (job) DO UPDATE SET status = excluded.status, bad_since = excluded.bad_since, alerted_at = excluded.alerted_at, escalated_at = excluded.escalated_at RETURNING job";
const PAGERDUTY: &str = "https://events.pagerduty.com/v2/enqueue";

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn i(v: &Value) -> i64 { v.as_i64().or_else(|| v.as_str().and_then(|t| t.parse().ok())).unwrap_or(0) }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
/// A sheet cell may hold text or a number.
fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn minute(text: &str) -> i64 { DateTime::parse_from_rfc3339(text).map_or(0, |d| d.timestamp().div_euclid(60)) }
fn stamp(m: i64) -> String { DateTime::from_timestamp(m * 60, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%S.000Z").to_string()).unwrap_or_default() }
fn short(text: &str) -> String { text.get(..16).unwrap_or(text).replace('T', " ") }
fn plain(v: &Value) -> bool { v.as_str().is_some_and(|t| (1..=80).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Heartbeat received")?;
    let event = s(&body["event"]).to_string();
    let sweep = event == "sweep";
    let ping = ["start", "success", "fail"].contains(&event.as_str()) && plain(&body["job"]) && plain(&body["runId"]);
    if !(sweep || ping) { k.stop("Rejected: send event start, success, fail or sweep, with job and runId for a run"); }
    let now = k.now();
    if !sweep { k.sql_write("Store ping", STORE, &[body["job"].clone(), json!(event), body["runId"].clone(), json!(now)])?; }
    let id = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let register = list(&k.sheet_rows("Read job register", &id, "Jobs")?);
    let pings = list(&k.sql_rows("Read recent pings", PINGS, &[json!(now)])?);
    let states = list(&k.sql_rows("Read job states", STATES, &[])?);
    let jobs: Vec<Value> = register.iter().filter(|r| !s(&r["job"]).is_empty()).map(|r| {
        let or = |v: i64, d: i64| if v == 0 { d } else { v };
        let since = Some(cell(&r["since"])).filter(|t| !t.is_empty()).unwrap_or_else(|| "2026-01-01".into());
        json!({ "job": cell(&r["job"]), "schedule": cell(&r["schedule"]), "graceMin": or(i(&r["graceMin"]), 10), "maxRunMin": or(i(&r["maxRunMin"]), 60), "since": since,
            "pausedUntil": cell(&r["pausedUntil"]), "dependsOn": cell(&r["dependsOn"]), "owner": cell(&r["owner"]), "channel": cell(&r["channel"]), "critical": cell(&r["critical"]).to_lowercase() == "yes" })
    }).collect();
    let settings = json!({ "opsChannel": k.setting("OPS_CHANNEL", "#ops"), "escalateTo": k.setting("ESCALATE_TO", "ops-lead@example.com"),
        "remindMin": k.setting_json("REMIND_MIN", json!(240))?, "escalateMin": k.setting_json("ESCALATE_MIN", json!(60))?, "shortRatio": k.setting_json("SHORT_RATIO", json!(0.2))?,
        "minHistory": k.setting_json("MIN_HISTORY", json!(5))?, "minMedianMin": k.setting_json("MIN_MEDIAN_MIN", json!(5))? });
    let rows = |v: &[Value]| v.iter().filter(|r| !s(&r["job"]).is_empty()).cloned().collect::<Vec<_>>();
    Ok(json!({ "now": now, "scope": if sweep { Value::Null } else { body["job"].clone() }, "jobs": jobs, "pings": rows(&pings), "states": rows(&states), "settings": settings }))
}

// Decide

/// One cron field: *, a, a-b, */n, a-b/n and comma lists.
fn field(text: &str, low: u32, high: u32) -> Option<BTreeSet<u32>> {
    let number = |t: &str| (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<u32>().ok()).flatten();
    let mut allowed = BTreeSet::new();
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') { Some((r, n)) => (r, Some(number(n)?)), None => (part, None) };
        let (first, last) = if range == "*" { (low, high) } else if let Some((a, b)) = range.split_once('-') { (number(a)?, number(b)?) } else { let a = number(range)?; (a, if step.is_some() { high } else { a }) };
        let step = step.unwrap_or(1);
        if first < low || last > high || first > last || step < 1 { return None; }
        allowed.extend((first..=last).step_by(step as usize));
    }
    Some(allowed)
}

struct Cron { f: Vec<BTreeSet<u32>>, any_dom: bool, any_dow: bool }

fn parse_cron(text: &str) -> Option<Cron> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() != 5 { return None; }
    let mut f = parts.iter().zip([(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)]).map(|(p, (a, b))| field(p, a, b)).collect::<Option<Vec<_>>>()?;
    if f[4].contains(&7) { f[4].insert(0); }
    Some(Cron { f, any_dom: parts[2] == "*", any_dow: parts[4] == "*" })
}

fn fires(c: &Cron, m: i64) -> bool {
    let Some(d) = DateTime::from_timestamp(m * 60, 0) else { return false };
    if !c.f[0].contains(&d.minute()) || !c.f[1].contains(&d.hour()) || !c.f[3].contains(&d.month()) { return false; }
    let (dom, dow) = (c.f[2].contains(&d.day()), c.f[4].contains(&d.weekday().num_days_from_sunday()));
    // Cron runs on either day field when both are restricted.
    if !c.any_dom && !c.any_dow { dom || dow } else { dom && dow }
}

/// Scheduled minutes in (after, up_to], newest first. Looks back 35 days.
fn slots(c: &Cron, up_to: i64, after: i64, limit: usize) -> Vec<i64> {
    (after.max(up_to - 35 * 1440) + 1..=up_to).rev().filter(|m| fires(c, *m)).take(limit).collect()
}

#[derive(Default)]
struct Run { start: Option<i64>, end: Option<(i64, bool)> }

fn judge(job: &Value, pings: &[&Value], now: i64, cfg: &Value) -> (&'static str, String) {
    let paused = s(&job["pausedUntil"]);
    if !paused.is_empty() && paused >= &stamp(now)[..10] { return ("paused", format!("paused until {paused}")); }
    let Some(cron) = parse_cron(s(&job["schedule"])) else { return ("invalid", format!("the schedule \"{}\" cannot be read", s(&job["schedule"]))) };

    let mut runs: BTreeMap<&str, Run> = BTreeMap::new();
    for p in pings {
        let run = runs.entry(s(&p["runId"])).or_default();
        if p["event"] == "start" { run.start = Some(minute(s(&p["at"]))); } else { run.end = Some((minute(s(&p["at"])), p["event"] == "fail")); }
    }
    let mut ended: Vec<(&Run, i64, bool)> = runs.values().filter_map(|r| r.end.map(|(e, failed)| (r, e, failed))).collect();
    ended.sort_by_key(|x| x.1);
    let last = ended.last().copied();
    let current = runs.values().filter(|r| r.end.is_none()).filter_map(|r| r.start).filter(|st| *st >= last.map_or(0, |l| l.1)).max();

    let max_run = i(&job["maxRunMin"]);
    if let Some(start) = current.filter(|st| now - st > max_run) {
        return ("overrun", format!("started {} UTC and still not finished after {} min (limit {max_run})", &stamp(start)[11..16], now - start));
    }
    // The newest slot whose grace time has passed. A ping up to one minute early counts for it.
    let due = slots(&cron, now - i(&job["graceMin"]), 0, 1).first().copied();
    let seen: Vec<i64> = pings.iter().map(|p| minute(s(&p["at"]))).collect();
    let since = minute(&format!("{}T00:00:00.000Z", s(&job["since"])));
    if let Some(due) = due.filter(|d| *d >= since && !seen.iter().any(|m| *m >= d - 1)) {
        let count = slots(&cron, due, seen.iter().copied().max().unwrap_or(since - 1), 100).len();
        return ("missed", format!("no ping for the {} UTC run ({count} run(s) missed)", short(&stamp(due))));
    }
    if let Some((_, end, true)) = last { return ("failed", format!("the last run reported failure at {} UTC", &stamp(end)[11..16])); }

    // A job that "succeeds" far faster than usual often did nothing.
    if let Some((Run { start: Some(start), .. }, end, _)) = last {
        let mut earlier: Vec<i64> = ended[..ended.len() - 1].iter().filter(|x| !x.2).filter_map(|x| x.0.start.map(|st| x.1 - st)).collect();
        earlier.sort_unstable();
        let mid = earlier.len() / 2;
        if !earlier.is_empty() && earlier.len() as i64 >= i(&cfg["minHistory"]) {
            let median = if earlier.len() % 2 == 1 { earlier[mid] as f64 } else { (earlier[mid - 1] + earlier[mid]) as f64 / 2.0 };
            let took = end - start;
            if median >= cfg["minMedianMin"].as_f64().unwrap_or(0.0) && (took as f64) < median * cfg["shortRatio"].as_f64().unwrap_or(0.0) {
                return ("suspicious", format!("finished in {took} min, the usual time is {median} min"));
            }
        }
    }
    if current.is_some() { return ("running", "a run is in progress".into()); }
    ("ok", "on schedule".into())
}

fn run(data: Value) -> Result<Value> {
    let (now, cfg) = (s(&data["now"]), &data["settings"]);
    let at = minute(now);
    let (jobs, pings, states) = (list(&data["jobs"]), list(&data["pings"]), list(&data["states"]));
    let judged: BTreeMap<&str, (&str, String)> = jobs.iter().map(|j| {
        let own: Vec<&Value> = pings.iter().filter(|p| p["job"] == j["job"]).collect();
        (s(&j["job"]), judge(j, &own, at, cfg))
    }).collect();
    let (mut seen, mut messages, mut pages, mut resolves, mut escalations, mut saved) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    let scope = data["scope"].as_str();
    if let Some(name) = scope.filter(|n| !judged.contains_key(n)) {
        let text = format!(":grey_question: A ping arrived for \"{name}\", which is not in the job register.");
        return Ok(json!({ "status": "attention", "jobs": [], "messages": [{ "channel": cfg["opsChannel"], "text": text }], "pages": [], "resolves": [], "escalations": [], "states": [] }));
    }
    let mut attention = false;
    for job in &jobs {
        let name = s(&job["job"]);
        if scope.is_some_and(|x| x != name) { continue; }
        let (mut status, mut detail) = judged[name].clone();
        // A job that waits for a broken upstream job is not a second problem.
        let upstream = s(&job["dependsOn"]);
        if status == "missed" && judged.get(upstream).is_some_and(|u| BAD.contains(&u.0)) { (status, detail) = ("blocked", format!("waiting for {upstream}")); }
        seen.push(json!({ "job": name, "status": status }));
        attention |= BAD.contains(&status);

        let prev = states.iter().find(|x| x["job"] == name);
        let bad_before = prev.filter(|p| BAD.contains(&s(&p["status"])));
        let channel = Some(s(&job["channel"])).filter(|c| !c.is_empty()).unwrap_or(s(&cfg["opsChannel"]));
        let owner = Some(s(&job["owner"])).filter(|o| !o.is_empty()).unwrap_or("no owner");
        let (key, critical) = (format!("cron:{name}"), job["critical"] == true);
        if BAD.contains(&status) {
            let keep = |field: &str, fallback: &str| bad_before.map_or(fallback.to_string(), |p| s(&p[field]).to_string());
            let (bad_since, mut alerted, mut escalated) = (keep("badSince", now), keep("alertedAt", now), keep("escalatedAt", ""));
            let mut changed = bad_before.is_none_or(|p| p["status"] != status);
            if changed {
                alerted = now.to_string();
                messages.push(json!({ "channel": channel, "text": format!(":red_circle: {name} is {status}: {detail}. Owner: {owner}.") }));
                if critical && status != "suspicious" { pages.push(json!({ "dedupKey": key, "summary": format!("{name} {status}: {detail}"), "source": name })); }
            } else if at - minute(&alerted) >= i(&cfg["remindMin"]) {
                changed = true;
                alerted = now.to_string();
                messages.push(json!({ "channel": channel, "text": format!(":repeat: {name} is still {status} since {} UTC: {detail}.", short(&bad_since)) }));
            }
            if critical && escalated.is_empty() && at - minute(&bad_since) >= i(&cfg["escalateMin"]) {
                changed = true;
                escalated = now.to_string();
                escalations.push(json!({ "to": cfg["escalateTo"], "subject": format!("Critical job {name} still {status}"),
                    "text": format!("{name} has been failing since {} UTC.\n{detail}.\nOwner: {owner}.", short(&bad_since)) }));
            }
            if changed { saved.push(json!({ "job": name, "status": status, "badSince": bad_since, "alertedAt": alerted, "escalatedAt": escalated })); }
        } else if let Some(p) = bad_before.filter(|_| status == "ok") {
            // Only a finished, successful run recovers a job. A run in progress does not.
            messages.push(json!({ "channel": channel, "text": format!(":white_check_mark: {name} recovered after {} min.", at - minute(s(&p["badSince"]))) }));
            if critical { resolves.push(json!({ "dedupKey": key })); }
            saved.push(json!({ "job": name, "status": status, "badSince": "", "alertedAt": "", "escalatedAt": "" }));
        }
    }
    Ok(json!({ "status": if attention { "attention" } else { "ok" }, "jobs": seen, "messages": messages, "pages": pages, "resolves": resolves, "escalations": escalations, "states": saved }))
}

// Act

fn pagerduty(k: &mut Kit, step: &str, mut body: Value) -> Result<()> {
    if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
    k.send(step, "POST", PAGERDUTY, Req { body: Some(body), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    for x in list(&out["states"]) {
        k.sql_write("Save job state", SAVE, &[x["job"].clone(), x["status"].clone(), x["badSince"].clone(), x["alertedAt"].clone(), x["escalatedAt"].clone()])?;
    }
    for m in list(&out["messages"]) { k.slack("Tell the job owner", s(&m["channel"]), s(&m["text"]))?; }
    for p in list(&out["pages"]) {
        pagerduty(k, "Page on-call", json!({ "event_action": "trigger", "dedup_key": p["dedupKey"], "payload": { "summary": p["summary"], "source": p["source"], "severity": "critical" } }))?;
    }
    for r in list(&out["resolves"]) { pagerduty(k, "Resolve page", json!({ "event_action": "resolve", "dedup_key": r["dedupKey"] }))?; }
    for e in list(&out["escalations"]) { k.gmail("Email the ops lead", s(&e["to"]), s(&e["subject"]), s(&e["text"]))?; }
    if input["scope"].is_null() {
        let url = k.setting("WATCHER_URL", "https://watcher.example.com/ping/monitor");
        k.fetch("Ping the outside watcher", "GET", &url, Req { soft: true, ..Default::default() })?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
