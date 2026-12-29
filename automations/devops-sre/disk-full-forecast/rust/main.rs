//! Forecast which disks will fill, page only the urgent ones and keep one ticket per volume. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Req, Result, Value};
use std::collections::HashSet;

const FILTER: &str = "{fstype!~\"tmpfs|overlay|squashfs|ramfs\"}";
const PAGERDUTY: &str = "https://events.pagerduty.com/v2/enqueue";
const COLUMNS: [&str; 5] = ["key", "level", "issueKey", "hoursLeft", "loggedAt"];

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
fn float(v: &Value) -> f64 { v.as_f64().or_else(|| v.as_str().and_then(|t| t.parse().ok())).unwrap_or(0.0) }
/// A sheet cell may hold text or a number.
fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn seconds(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp()) }
fn series_key(v: &Value) -> String { format!("{} {}", s(&v["metric"]["instance"]), s(&v["metric"]["mountpoint"])) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let id = sheet(k);
    let register = list(&k.sheet_rows("Read volume register", &id, "Volumes")?);
    let log = list(&k.sheet_rows("Read open findings", &id, "Findings")?);
    let now = k.now();
    let end = seconds(&now)?;
    let base = k.setting("PROMETHEUS_URL", "https://prometheus.example.com");
    let (start, stop) = ((end - 86400).to_string(), end.to_string());
    let asks = [("Fetch free space", "query_range", "node_filesystem_avail_bytes"), ("Fetch volume size", "query", "node_filesystem_size_bytes"),
        ("Fetch free inodes", "query_range", "node_filesystem_files_free"), ("Fetch inode total", "query", "node_filesystem_files")];
    let mut replies = vec![];
    for (step, path, metric) in asks {
        let text = format!("{metric}{FILTER}");
        let query: Vec<(&str, &str)> = if path == "query_range" { vec![("query", &text), ("start", &start), ("end", &stop), ("step", "3600")] } else { vec![("query", &text), ("time", &stop)] };
        replies.push(k.fetch(step, "GET", &format!("{base}/api/v1/{path}"), Req { query: &query, auth: Some("bearer:PROMETHEUS_TOKEN"), soft: true, ..Default::default() })?);
    }
    let bad = replies.iter().position(|r| r["status"] != "success");
    let error = bad.map(|i| format!("{}: {}", asks[i].0, replies[i]["error"].as_str().unwrap_or("unexpected answer")));
    let result: Vec<Vec<Value>> = replies.iter().map(|r| if bad.is_none() { list(&r["data"]["result"]) } else { vec![] }).collect();
    let find = |i: usize, key: &str| result[i].iter().find(|v| series_key(v) == key);
    let points = |v: Option<&Value>| -> Vec<Value> { v.map(|v| list(&v["values"]).iter().map(|p| json!([float(&p[0]), float(&p[1])])).collect()).unwrap_or_default() };
    let value = |v: Option<&Value>| v.map(|v| float(&v["value"][1])).unwrap_or(0.0);

    let volumes: Vec<Value> = result[0].iter().map(|v| {
        let key = series_key(v);
        json!({ "instance": v["metric"]["instance"], "mountpoint": v["metric"]["mountpoint"], "sizeBytes": value(find(1, &key)), "free": points(Some(v)),
            "inodesTotal": value(find(3, &key)), "inodesFree": points(find(2, &key)) })
    }).collect();
    let registered: Vec<Value> = register.iter().filter(|r| !s(&r["instance"]).is_empty()).map(|r| json!({ "key": format!("{} {}", s(&r["instance"]), s(&r["mountpoint"])),
        "owner": cell(&r["owner"]), "pageable": cell(&r["pageable"]).to_lowercase() != "no", "muteUntil": cell(&r["muteUntil"]) })).collect();
    let mut latest: Vec<&Value> = vec![];
    for row in log.iter().filter(|r| !s(&r["key"]).is_empty()) {
        match latest.iter().position(|r| r["key"] == row["key"]) { Some(i) => latest[i] = row, None => latest.push(row) }
    }
    let findings: Vec<Value> = latest.iter().filter(|r| r["level"] != "ok").map(|r| json!({ "key": r["key"], "level": r["level"], "issueKey": r["issueKey"] })).collect();
    Ok(json!({ "now": now, "metricsError": error, "volumes": volumes, "registered": registered, "findings": findings }))
}

// Decide

struct Part { cause: &'static str, level: &'static str, free: f64, recent: Option<f64>, day: Option<f64>, holds_page: bool, holds_ticket: bool }

fn within(hours: Option<f64>, limit: f64) -> bool { hours.is_some_and(|h| h <= limit) }
fn rank(level: &str) -> u8 { match level { "page" => 2, "ticket" => 1, _ => 0 } }

fn hours_left(points: &[(f64, f64)], now: f64, least: usize) -> Option<f64> {
    if points.len() < least { return None; }
    let x: Vec<f64> = points.iter().map(|p| (p.0 - now) / 3600.0).collect();
    let n = points.len() as f64;
    let (mx, my) = (x.iter().sum::<f64>() / n, points.iter().map(|p| p.1).sum::<f64>() / n);
    let top: f64 = x.iter().zip(points).map(|(v, p)| (v - mx) * (p.1 - my)).sum();
    let bottom: f64 = x.iter().map(|v| (v - mx) * (v - mx)).sum();
    (bottom > 0.0 && top < 0.0).then(|| round(points[points.len() - 1].1 / (-top / bottom), 1))
}

fn assess(cause: &'static str, raw: &Value, total: f64, now: f64) -> Part {
    let all: Vec<(f64, f64)> = list(raw).iter().map(|p| (float(&p[0]), float(&p[1]))).collect();
    // Data since the last jump of more than 5% of the volume: a clean-up or a resize.
    let from = (1..all.len()).rfind(|&i| all[i].1 - all[i - 1].1 > 0.05 * total).unwrap_or(0);
    let data = &all[from..];
    let last6: Vec<(f64, f64)> = data.iter().filter(|p| p.0 >= now - 6.0 * 3600.0).copied().collect();
    let (recent, day) = (hours_left(&last6, now, 3), hours_left(data, now, 4));
    let free = round(data.last().map_or(0.0, |p| p.1) / total * 100.0, 1);
    let known = data.len() >= 4;
    let page = free < 3.0 || within(recent, 4.0) || (within(recent, 24.0) && within(day, 48.0) && free <= 40.0);
    let ticket = free < 10.0 || within(day, 336.0) || within(recent, 24.0);
    Part { cause, level: if page { "page" } else if ticket { "ticket" } else { "ok" }, free, recent, day,
        holds_page: !(known && free >= 5.0 && !within(recent, 48.0)), holds_ticket: !(known && free >= 12.0 && !within(day, 504.0)) }
}

fn run(data: Value) -> Result<Value> {
    let mut out = json!({ "status": "ok", "pages": [], "resolves": [], "tickets": [], "updates": [], "recoveries": [], "missing": [], "muted": [], "volumes": [], "message": "" });
    if let Some(error) = data["metricsError"].as_str() {
        out["status"] = json!("blind");
        out["message"] = json!(format!(":warning: Disk forecast could not read Prometheus, so no volume was checked: {error}"));
        return Ok(out);
    }
    let now = s(&data["now"]);
    let at = seconds(now)? as f64;
    let (registered, findings) = (list(&data["registered"]), list(&data["findings"]));
    let (mut seen, mut lines) = (HashSet::new(), Vec::<String>::new());
    let add = |out: &mut Value, name: &str, item: Value| if let Some(a) = out[name].as_array_mut() { a.push(item) };
    for v in list(&data["volumes"]) {
        let (instance, mount) = (s(&v["instance"]), s(&v["mountpoint"]));
        let key = format!("{instance} {mount}");
        let (size, inodes) = (float(&v["sizeBytes"]), float(&v["inodesTotal"]));
        if size <= 0.0 || list(&v["free"]).is_empty() { continue; }
        seen.insert(key.clone());
        let mut parts = vec![assess("space", &v["free"], size, at)];
        if inodes > 0.0 && !list(&v["inodesFree"]).is_empty() { parts.push(assess("inodes", &v["inodesFree"], inodes, at)); }
        let worst = if parts.len() > 1 && rank(parts[1].level) > rank(parts[0].level) { &parts[1] } else { &parts[0] };
        let info = registered.iter().find(|r| r["key"] == *key);
        let found = findings.iter().find(|f| f["key"] == *key);
        let before = found.map_or("ok", |f| s(&f["level"]));

        let mut level = worst.level;
        // Hysteresis: an alert clears only when the trend is clearly safe again, so it does not flap.
        if before == "page" && level != "page" && parts.iter().any(|p| p.holds_page) { level = "page"; }
        if before != "ok" && level == "ok" && parts.iter().any(|p| p.holds_ticket) { level = "ticket"; }
        let no_pager = level == "page" && info.is_some_and(|i| i["pageable"] == false);
        if no_pager { level = "ticket"; }
        let mute = info.map_or("", |i| s(&i["muteUntil"]));
        if level == "ticket" && before == "ok" && !mute.is_empty() && mute >= &now[..10] {
            add(&mut out, "muted", json!(key));
            level = "ok";
        }

        let hours = worst.recent.or(worst.day);
        let eta = hours.map_or("no downward trend".to_string(), |h| format!("full in about {h} h"));
        let text = format!("{instance} {mount}: {}% {} free, {eta}", worst.free, worst.cause);
        let owner = info.map(|i| s(&i["owner"])).filter(|o| !o.is_empty()).unwrap_or("no owner registered");
        let dedup = format!("disk:{instance}:{mount}");
        add(&mut out, "volumes", json!({ "key": key, "level": level, "cause": worst.cause, "freePct": worst.free, "hoursLeft": hours }));

        if level == "page" && before != "page" { add(&mut out, "pages", json!({ "dedupKey": dedup, "summary": text, "source": instance, "owner": owner })); }
        if before == "page" && level != "page" { add(&mut out, "resolves", json!({ "dedupKey": dedup })); }
        match found {
            None if level != "ok" => {
                let left = |h: Option<f64>| h.map_or("flat".to_string(), |h| h.to_string());
                let advice = if no_pager { "Urgent, but this volume is marked as not pageable." } else { "Free space or grow the volume before it fills." };
                let description = format!("{text}\nOwner: {owner}\nLast 6 hours: {} h left. Last 24 hours: {} h left.\n{advice}", left(worst.recent), left(worst.day));
                add(&mut out, "tickets", json!({ "key": key, "level": level, "hoursLeft": hours, "summary": format!("Disk filling up: {instance} {mount}"), "description": description }));
                lines.push(format!("• {} {text} ({owner})", if level == "page" { "PAGE" } else { "ticket" }));
            }
            Some(f) if level != "ok" && level != before => {
                let issue = s(&f["issueKey"]);
                let comment = format!("{}: {text}", if level == "page" { "Now urgent" } else { "No longer urgent" });
                add(&mut out, "updates", json!({ "key": key, "level": level, "hoursLeft": hours, "issueKey": issue, "comment": comment }));
                lines.push(format!("• {} {text} ({issue})", if level == "page" { "now PAGE" } else { "calmer" }));
            }
            Some(f) if level == "ok" => {
                let issue = s(&f["issueKey"]);
                add(&mut out, "recoveries", json!({ "key": key, "issueKey": issue, "comment": format!("Recovered: {text}. Check the cause before closing.") }));
                lines.push(format!("• recovered {text} ({issue})"));
            }
            _ => {}
        }
    }
    let missing: Vec<String> = registered.iter().map(|r| s(&r["key"]).to_string()).filter(|key| !seen.contains(key)).collect();
    // Silent volumes are repeated once a day, not every hour.
    if !missing.is_empty() && (!lines.is_empty() || now.get(11..13) == Some("08")) { lines.push(format!("• no metrics from: {}", missing.join(", "))); }
    out["missing"] = json!(missing);
    if !lines.is_empty() { out["message"] = json!(format!("Disk forecast, {} volume(s) checked:\n{}", list(&out["volumes"]).len(), lines.join("\n"))); }
    Ok(out)
}

// Act

fn pagerduty(k: &mut Kit, step: &str, mut body: Value) -> Result<()> {
    if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
    k.send(step, "POST", PAGERDUTY, Req { body: Some(body), ..Default::default() })?;
    Ok(())
}

fn jira(k: &mut Kit, step: &str, path: &str, body: Value) -> Result<Value> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue" + path;
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })
}

fn record(k: &mut Kit, step: &str, item: &Value, level: &Value, issue: &Value, now: &Value) -> Result<()> {
    let row = json!({ "key": item["key"], "level": level, "issueKey": issue, "hoursLeft": item["hoursLeft"], "loggedAt": now });
    let id = sheet(k);
    k.sheet_append(step, &id, "Findings", &COLUMNS, &[row])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#infra-alerts");
    let now = &input["now"];
    if out["status"] == "blind" {
        k.slack("Warn that monitoring is blind", &channel, s(&out["message"]))?;
        return Ok(());
    }
    for p in list(&out["pages"]) {
        pagerduty(k, "Page on-call", json!({ "event_action": "trigger", "dedup_key": p["dedupKey"], "payload": { "summary": p["summary"], "source": p["source"], "severity": "critical", "custom_details": { "owner": p["owner"] } } }))?;
    }
    for r in list(&out["resolves"]) { pagerduty(k, "Resolve page", json!({ "event_action": "resolve", "dedup_key": r["dedupKey"] }))?; }
    for (i, t) in list(&out["tickets"]).iter().enumerate() {
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": t["summary"], "description": t["description"] } });
        let made = jira(k, "Open ticket", "", body)?;
        let made = made.as_array().filter(|a| !a.is_empty()).map(|a| a[i % a.len()].clone()).unwrap_or(made);
        record(k, "Record ticket", t, &t["level"], &json!(s(&made["key"])), now)?;
    }
    for u in list(&out["updates"]) {
        jira(k, "Comment change", &format!("/{}/comment", s(&u["issueKey"])), json!({ "body": u["comment"] }))?;
        record(k, "Record change", &u, &u["level"], &u["issueKey"], now)?;
    }
    for r in list(&out["recoveries"]) {
        jira(k, "Comment recovery", &format!("/{}/comment", s(&r["issueKey"])), json!({ "body": r["comment"] }))?;
        record(k, "Record recovery", &r, &json!("ok"), &r["issueKey"], now)?;
    }
    if !s(&out["message"]).is_empty() { k.slack("Post summary", &channel, s(&out["message"]))?; }
    Ok(())
}

adesk::automation!(build_input, run, act);
