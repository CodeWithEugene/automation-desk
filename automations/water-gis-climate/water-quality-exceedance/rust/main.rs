//! Judge lab water results against limits, open incidents and draft notices. See ../README.md.
use adesk::chrono::{DateTime, Duration, SecondsFormat, Utc};
use adesk::{json, round, Kit, Req, Result, Value};

const RESULT_COLUMNS: [&str; 8] = ["reportId", "pointId", "parameter", "value", "unit", "status", "sampledAt", "loggedAt"];
const INCIDENT_COLUMNS: [&str; 6] = ["incidentId", "pointId", "parameter", "status", "openedAt", "detail"];
const REPORT_COLUMNS: [&str; 3] = ["reportId", "severity", "loggedAt"];
const NAMES: [&str; 4] = ["urgent", "health", "operational", "clean"];

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn f(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
fn value(n: f64) -> Value { if n.fract() == 0.0 { json!(n as i64) } else { json!(n) } }
fn number(v: &Value) -> Value { v.as_f64().or_else(|| s(v).trim().parse().ok()).map_or(Value::Null, value) }
fn or_null(v: &Value) -> Value { if s(v).is_empty() { Value::Null } else { v.clone() } }
fn low(t: &str) -> String { t.trim().to_lowercase().replace(['µ', 'μ'], "u") }
fn when(t: &str) -> Result<DateTime<Utc>> { Ok(DateTime::parse_from_rfc3339(t)?.with_timezone(&Utc)) }
fn severity(name: &str) -> usize { match name { "microbial" | "acute" => 0, "health" => 1, _ => 2 } }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn on_call(k: &Kit) -> String { k.setting("ON_CALL_CHANNEL", "#water-oncall") }
fn quality(k: &Kit) -> String { k.setting("QUALITY_CHANNEL", "#water-quality") }
fn operations(k: &Kit) -> String { k.setting("OPS_CHANNEL", "#water-ops") }
fn lab(k: &Kit) -> String { k.setting("LAB_EMAIL", "lab@example.com") }

fn rows(k: &mut Kit, step: &str, tab: &str) -> Result<Vec<Value>> {
    let id = sheet(k);
    Ok(list(&k.sheet_rows(step, &id, tab)?))
}

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let b = k.event("Lab report arrives")?;
    let limits: Vec<Value> = rows(k, "Read limits", "Limits")?.iter().filter(|r| !s(&r["parameter"]).is_empty()).map(|r| {
        let aliases: Vec<&str> = s(&r["aliases"]).split(';').map(str::trim).filter(|a| !a.is_empty()).collect();
        let age = number(&r["maxAgeHours"]);
        json!({ "parameter": r["parameter"], "aliases": aliases, "unit": r["unit"], "max": number(&r["max"]), "min": number(&r["min"]), "severity": r["severity"],
            "group": or_null(&r["group"]), "maxAgeHours": if age.is_null() { json!(0) } else { age } })
    }).collect();
    let point = rows(k, "Read sampling points", "Points")?.into_iter().find(|p| p["pointId"] == b["pointId"]);
    let past: Vec<Value> = rows(k, "Read past results", "Results")?.into_iter().filter(|r| !s(&r["reportId"]).is_empty()).collect();
    let mut latest: Vec<Value> = vec![];
    for i in rows(k, "Read incidents", "Incidents")?.into_iter().filter(|i| !s(&i["incidentId"]).is_empty()) {
        match latest.iter_mut().find(|x| x["incidentId"] == i["incidentId"]) { Some(x) => *x = i, None => latest.push(i) }
    }
    let incidents: Vec<Value> = latest.iter().filter(|i| i["pointId"] == b["pointId"] && i["status"] == "open")
        .map(|i| json!({ "incidentId": i["incidentId"], "parameter": i["parameter"], "openedAt": i["openedAt"] })).collect();
    let results: Vec<Value> = list(&b["results"]).iter().map(|r| json!({ "parameter": r["parameter"], "value": if r["value"].is_number() { r["value"].clone() } else { Value::Null }, "unit": r["unit"], "below": r["below"] == true })).collect();
    let history: Vec<Value> = past.iter().filter(|r| r["pointId"] == b["pointId"]).map(|r| json!({ "parameter": r["parameter"], "status": r["status"], "sampledAt": r["sampledAt"] })).collect();
    let settings = json!({ "processed": past.iter().any(|r| r["reportId"] == b["reportId"]), "urgentResampleHours": k.setting_json("URGENT_RESAMPLE_HOURS", json!(24))?,
        "resampleHours": k.setting_json("RESAMPLE_HOURS", json!(168))?, "cleanToClose": k.setting_json("CLEAN_TO_CLOSE", json!(2))? });
    Ok(json!({ "now": k.now(), "report": { "id": b["reportId"], "pointId": b["pointId"], "sampledAt": b["sampledAt"], "receivedAt": b["receivedAt"], "results": results },
        "point": point.map(|p| json!({ "name": p["name"], "type": p["type"], "contactEmail": p["contactEmail"] })), "limits": limits, "history": history, "incidents": incidents, "settings": settings }))
}

// Decide

/// The value in the limit's unit, or None when the units cannot be compared.
fn convert(v: f64, source: &str, target: &str) -> Option<f64> {
    match (low(source).as_str(), low(target).as_str()) {
        (a, b) if a == b => Some(v),
        ("ug/l", "mg/l") => Some(v / 1000.0),
        ("mg/l", "ug/l") => Some(v * 1000.0),
        _ => None,
    }
}

fn finding(parameter: &str, status: &str, severity: &Value, amount: Value, unit: &Value, text: String) -> Value {
    json!({ "parameter": parameter, "status": status, "severity": severity, "value": amount, "unit": unit, "text": text })
}

fn judge(r: &Value, limit: Option<&Value>, age: f64) -> Value {
    let Some(limit) = limit else {
        return finding(s(&r["parameter"]), "unknown", &Value::Null, r["value"].clone(), &r["unit"], format!("{}: no limit is configured", s(&r["parameter"])));
    };
    let (name, sev) = (s(&limit["parameter"]), &limit["severity"]);
    let Some(raw) = r["value"].as_f64().filter(|v| *v >= 0.0) else {
        return finding(name, "invalid", sev, r["value"].clone(), &r["unit"], format!("{name}: the value is missing or negative"));
    };
    let unit = &limit["unit"];
    let Some(v) = convert(raw, s(&r["unit"]), s(unit)) else {
        return finding(name, "unit", sev, r["value"].clone(), &r["unit"], format!("{name}: unit {} cannot be compared with {}", s(&r["unit"]), s(unit)));
    };
    let (high, floor, max_age) = (limit["max"].as_f64(), limit["min"].as_f64(), f(&limit["maxAgeHours"]));
    let below = r["below"] == true;
    let shown = format!("{name}: {}{v} {}", if below { "<" } else { "" }, s(unit));
    if below {
        // A non-detect only clears a sample if the method could have seen the limit.
        if let Some(h) = high.filter(|h| v > *h) { return finding(name, "inconclusive", sev, value(v), unit, format!("{shown}, but the detection limit is above the limit of {h}")); }
    } else {
        let (over, under) = (high.filter(|h| v > *h), floor.filter(|m| v < *m));
        if let Some(h) = over {
            // A detection in an old sample is still a warning. Only a clean result expires.
            let odd = if h > 0.0 && v > h * 1000.0 { ". Check the units with the lab" } else { "" };
            return finding(name, "exceed", sev, value(v), unit, format!("{shown} is above the limit of {h}{odd}"));
        }
        if let Some(m) = under { return finding(name, "exceed", sev, value(v), unit, format!("{shown} is below the minimum of {m}")); }
    }
    if max_age > 0.0 && age > max_age {
        return finding(name, "stale", sev, value(v), unit, format!("{shown}, analysed {} hours after sampling; a clean result this old does not count", age.floor()));
    }
    finding(name, "ok", sev, value(v), unit, shown)
}

/// Every result, then the substances whose ratios add up.
fn assess(data: &Value) -> Result<Vec<Value>> {
    let (report, limits) = (&data["report"], list(&data["limits"]));
    let age = (when(s(&report["receivedAt"]))? - when(s(&report["sampledAt"]))?).num_seconds() as f64 / 3600.0;
    let mut findings = vec![];
    let mut groups: Vec<(String, Vec<(Value, f64)>)> = vec![];
    for r in list(&report["results"]) {
        let wanted = low(s(&r["parameter"]));
        let limit = limits.iter().find(|x| low(s(&x["parameter"])) == wanted || list(&x["aliases"]).iter().any(|a| low(s(a)) == wanted));
        let found = judge(&r, limit, age);
        if let Some(limit) = limit.filter(|l| !s(&l["group"]).is_empty() && r["below"] != true && ["ok", "exceed", "stale"].contains(&s(&found["status"]))) {
            let entry = (limit.clone(), f(&found["value"]));
            match groups.iter_mut().find(|g| g.0 == s(&limit["group"])) { Some(g) => g.1.push(entry), None => groups.push((s(&limit["group"]).into(), vec![entry])) }
        }
        findings.push(found);
    }
    for (group, members) in groups {
        if members.len() < 2 || !members.iter().all(|(m, v)| *v <= f(&m["max"])) { continue; }
        let total: f64 = members.iter().map(|(m, v)| v / f(&m["max"])).sum();
        if total > 1.0 {
            let worst = members.iter().map(|(m, _)| severity(s(&m["severity"]))).min().unwrap_or(2);
            let shown = round(total, 2);
            findings.push(finding(&group, "exceed", &json!(if worst == 0 { "acute" } else { NAMES[worst] }), value(shown), &json!("ratio"), format!("{group}: the ratios to the limits add to {shown}, above 1")));
        }
    }
    Ok(findings)
}

/// An incident closes only after enough clean samples in a row, this one included.
fn closures(data: &Value, findings: &[Value]) -> Result<Vec<Value>> {
    let report = &data["report"];
    let need = (f(&data["settings"]["cleanToClose"]) as usize).saturating_sub(1);
    let sampled = when(s(&report["sampledAt"]))?;
    let mut out = vec![];
    for i in list(&data["incidents"]) {
        let mine: Vec<&Value> = findings.iter().filter(|x| x["parameter"] == i["parameter"]).collect();
        if mine.is_empty() || mine.iter().any(|x| x["status"] != "ok") { continue; }
        let opened = when(s(&i["openedAt"]))?;
        let mut earlier = vec![];
        for h in list(&data["history"]).into_iter().filter(|h| h["parameter"] == i["parameter"]) {
            let at = when(s(&h["sampledAt"]))?;
            if opened < at && at < sampled { earlier.push((at, h)); }
        }
        earlier.sort_by_key(|x| std::cmp::Reverse(x.0));
        earlier.truncate(need);
        if earlier.len() == need && earlier.iter().all(|(_, h)| h["status"] == "ok") { out.push(json!({ "incidentId": i["incidentId"], "pointId": report["pointId"], "parameter": i["parameter"] })); }
    }
    Ok(out)
}

fn run(data: Value) -> Result<Value> {
    let (now, report, point, cfg) = (s(&data["now"]), &data["report"], &data["point"], &data["settings"]);
    let (id, point_id) = (s(&report["id"]), s(&report["pointId"]));
    if cfg["processed"] == true {
        return Ok(json!({ "severity": "clean", "route": 3, "findings": [], "rows": [], "toOpen": [], "repeats": [], "toClose": [], "questions": [], "advisory": null,
            "duplicate": true, "summary": format!("Report {id} was already processed.") }));
    }
    let findings = assess(&data)?;
    let mut questions: Vec<String> = if point.is_null() { vec![format!("Sampling point {point_id} is not in the register")] } else { vec![] };
    questions.extend(findings.iter().filter(|x| ["unknown", "unit", "invalid", "stale", "inconclusive"].contains(&s(&x["status"]))).map(|x| s(&x["text"]).to_string()));
    let exceeded: Vec<&Value> = findings.iter().filter(|x| x["status"] == "exceed").collect();
    let route = exceeded.iter().map(|x| severity(s(&x["severity"]))).min().unwrap_or(3);
    let place = point["name"].as_str().unwrap_or(point_id);

    let (mut to_open, mut repeats) = (vec![], vec![]);
    for x in &exceeded {
        if let Some(open) = list(&data["incidents"]).iter().find(|i| i["parameter"] == x["parameter"]) {
            repeats.push(json!({ "incidentId": open["incidentId"], "parameter": x["parameter"], "text": x["text"] }));
            continue;
        }
        let hours = f(&cfg[if severity(s(&x["severity"])) == 0 { "urgentResampleHours" } else { "resampleHours" }]) as i64;
        let due = (when(now)? + Duration::hours(hours)).to_rfc3339_opts(SecondsFormat::Millis, true);
        to_open.push(json!({ "incidentId": format!("{point_id}:{}:{id}", s(&x["parameter"])), "pointId": point_id, "parameter": x["parameter"], "severity": x["severity"], "dueAt": due, "detail": x["text"] }));
    }

    // A notice to the public is drafted only for water people drink, never for a raw source.
    let urgent: Vec<&str> = exceeded.iter().filter(|x| severity(s(&x["severity"])) == 0).map(|x| s(&x["parameter"])).collect();
    let sampled = s(&report["sampledAt"]);
    let advisory = (!urgent.is_empty() && !point.is_null() && point["type"] != "source").then(|| format!(
        "Water advisory for {place}: a test on {} found a problem ({}). Until we confirm it is safe, do not drink this water or use it for infant feed. Boiling does not remove nitrate. We will send an update after resampling.",
        &sampled[..sampled.len().min(10)], urgent.join(", ")));
    let rows: Vec<Value> = findings.iter().filter(|x| x["unit"] != "ratio").map(|x| json!({ "reportId": id, "pointId": point_id, "parameter": x["parameter"], "value": x["value"], "unit": x["unit"], "status": x["status"], "sampledAt": sampled, "loggedAt": now })).collect();
    let mut lines = vec![format!("{place}, report {id}: {}", NAMES[route])];
    lines.extend(exceeded.iter().map(|x| format!("• {}", s(&x["text"]))));
    if !repeats.is_empty() { lines.push(format!("Already open: {}", repeats.iter().map(|r| s(&r["parameter"])).collect::<Vec<_>>().join(", "))); }
    let to_close = closures(&data, &findings)?;
    Ok(json!({ "severity": NAMES[route], "route": route, "duplicate": false, "findings": findings, "rows": rows, "toOpen": to_open, "repeats": repeats,
        "toClose": to_close, "questions": questions, "advisory": advisory, "summary": lines.join("\n") }))
}

// Act

fn text_message(k: &mut Kit, step: &str, body: &str) -> Result<()> {
    let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", k.setting("TWILIO_ACCOUNT_SID", "YOUR_ACCOUNT_SID"));
    let body = json!({ "From": k.setting("SMS_FROM", "+15550100000"), "To": k.setting("ON_CALL_PHONE", "+15550100009"), "Body": body });
    k.send(step, "POST", &url, Req { headers: &[("content-type", "application/x-www-form-urlencoded")], body: Some(body), auth: Some("basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn alert(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let summary = s(&out["summary"]);
    match out["route"].as_u64() {
        Some(0) => {
            let channel = on_call(k);
            k.slack("Page on-call channel", &channel, &format!(":rotating_light: {summary}"))?;
            text_message(k, "Text the on-call engineer", summary)?;
        }
        Some(1) => {
            let channel = quality(k);
            k.slack("Tell water quality", &channel, summary)?;
            let to = Some(s(&data["point"]["contactEmail"])).filter(|x| !x.is_empty()).map_or_else(|| lab(k), String::from);
            k.gmail("Email the supply owner", &to, &format!("Result above limit: {}", s(&data["report"]["id"])), summary)?;
        }
        Some(2) => {
            let channel = operations(k);
            k.slack("Note for operations", &channel, summary)?;
        }
        _ => {}
    }
    Ok(())
}

fn follow_up(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let id = sheet(k);
    for i in list(&out["toOpen"]) {
        let row = json!({ "incidentId": i["incidentId"], "pointId": i["pointId"], "parameter": i["parameter"], "status": "open", "openedAt": data["report"]["sampledAt"], "detail": i["detail"] });
        k.sheet_append("Open incident", &id, "Incidents", &INCIDENT_COLUMNS, &[row])?;
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let due = s(&i["dueAt"]);
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
            "summary": format!("Resample {} at {} by {}Z", s(&i["parameter"]), s(&i["pointId"]), &due[..due.len().min(16)]), "description": i["detail"] } });
        k.send("Order a resample", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    let questions: Vec<String> = list(&out["questions"]).iter().map(|q| s(q).into()).collect();
    if !questions.is_empty() {
        let to = lab(k);
        k.gmail("Ask the lab", &to, &format!("Questions on report {}", s(&data["report"]["id"])), &format!("Please check:\n{}", questions.join("\n")))?;
    }
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    if out["duplicate"] == true {
        let channel = operations(k);
        k.slack("Note repeat delivery", &channel, s(&out["summary"]))?;
        return Ok(());
    }
    let id = sheet(k);
    k.sheet_append("Save results", &id, "Results", &RESULT_COLUMNS, &list(&out["rows"]))?;
    alert(k, data, out)?;
    follow_up(k, data, out)?;
    let report = s(&data["report"]["id"]);
    if let Some(advisory) = out["advisory"].as_str() {
        let people = k.setting("ADVISORY_LIST", "notices@example.com");
        let channel = on_call(k);
        if k.approval("Ask to publish notice", &channel, &format!("Send this notice to {people}?\n\n{advisory}"))? {
            k.gmail("Send the notice", &people, "Water advisory", advisory)?;
        } else {
            k.slack("Record notice held", &channel, &format!("The notice for report {report} was not sent. Record why."))?;
        }
    }
    let to_close = list(&out["toClose"]);
    if !to_close.is_empty() {
        let listed = to_close.iter().map(|c| format!("{} at {}", s(&c["parameter"]), s(&c["pointId"]))).collect::<Vec<_>>().join("\n");
        let channel = quality(k);
        if k.approval("Ask to close", &channel, &format!("Clean samples in a row. Close these incidents?\n{listed}"))? {
            for mut row in to_close {
                row["status"] = json!("closed");
                row["detail"] = json!(format!("closed after report {report}"));
                k.sheet_append("Close incident", &id, "Incidents", &INCIDENT_COLUMNS, &[row])?;
            }
        }
    }
    k.sheet_append("Log report", &id, "Reports", &REPORT_COLUMNS, &[json!({ "reportId": report, "severity": out["severity"], "loggedAt": data["now"] })])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
