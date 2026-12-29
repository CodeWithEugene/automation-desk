//! Find TLS certificates that will expire, and say why they were not replaced. See ../README.md.
use adesk::chrono::{DateTime, Utc};
use adesk::{json, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const QUERY: &str = r#"{__name__=~"probe_success|probe_ssl_earliest_cert_expiry|probe_ssl_last_chain_info",job="tls"}"#;
const HISTORY: [&str; 6] = ["key", "stage", "cause", "ticket", "since", "notifiedOn"];

#[derive(Deserialize)]
struct Input { now: String, endpoints: Vec<Endpoint>, problems: Vec<String>, probes: Vec<Probe>, logs: Vec<Log>, history: Vec<Alert>, settings: Settings }

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint { id: String, host: String, domain: String, owner: String, owner_email: String, channel: String, renewal: String }

#[derive(Deserialize, Serialize)]
struct Probe { endpoint: String, region: String, up: bool, serial: String, names: Vec<String>, expires: Option<String> }

#[derive(Deserialize)]
struct Log { domain: String, ok: bool, certs: Vec<Cert> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cert { serial: String, names: Vec<String>, not_before: String, not_after: String }

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Alert { key: String, stage: String, cause: String, ticket: String, since: String, notified_on: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { deploy_hours: f64, remind_days: f64, max_names: usize, platform_channel: String, escalation_channel: String }

struct Finding { stage: &'static str, cause: &'static str, days_left: Option<i64>, expires: String, advice: String }
struct Line { channel: String, rank: usize, days_left: i64, text: String }

fn cell(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), v => v.to_string() } }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }

// Collect

fn serial(v: &Value) -> String { cell(v).to_lowercase().trim_start_matches('0').into() }
fn names(v: &Value, by: char) -> Vec<String> { cell(v).to_lowercase().split(by).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect() }
fn digits(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) }

fn check_list(rows: &[Value]) -> (Vec<Endpoint>, Vec<String>) {
    let (mut endpoints, mut problems): (Vec<Endpoint>, Vec<String>) = (vec![], vec![]);
    for (i, r) in rows.iter().enumerate() {
        let (host, mut port) = (cell(&r["host"]).to_lowercase(), cell(&r["port"]));
        if port.is_empty() { port = "443".into(); }
        let id = format!("{host}:{port}");
        let valid = host.contains('.') && host.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        if !valid || !digits(&port) { problems.push(format!("row {} has no valid host and port", i + 2)); continue; }
        if endpoints.iter().any(|e| e.id == id) { problems.push(format!("{id} is listed twice")); continue; }
        let owner = Some(cell(&r["owner"])).filter(|o| !o.is_empty()).unwrap_or("nobody".into());
        endpoints.push(Endpoint { id, host, domain: cell(&r["domain"]).to_lowercase(), owner, owner_email: cell(&r["ownerEmail"]), channel: cell(&r["channel"]),
            renewal: if cell(&r["renewal"]) == "manual" { "manual" } else { "automatic" }.into() });
    }
    (endpoints, problems)
}

/// One probe is one endpoint seen from one region. Its three metrics arrive as separate series.
fn read_probes(result: &[Value]) -> Result<Vec<Probe>> {
    let mut probes: Vec<Probe> = vec![];
    for series in result {
        let (metric, value) = (&series["metric"], series["value"][1].as_str().unwrap_or("0").parse::<f64>()?);
        let instance = cell(&metric["instance"]);
        let bare = instance.strip_prefix("https://").or(instance.strip_prefix("http://")).unwrap_or(&instance).split('/').next().unwrap_or_default();
        let (host, port) = bare.split_once(':').unwrap_or((bare, "443"));
        let (endpoint, region) = (format!("{}:{port}", host.to_lowercase()), metric["region"].as_str().unwrap_or("default"));
        let at = probes.iter().position(|p| p.endpoint == endpoint && p.region == region).unwrap_or_else(|| {
            probes.push(Probe { endpoint, region: region.into(), up: false, serial: String::new(), names: vec![], expires: None });
            probes.len() - 1
        });
        let p = &mut probes[at];
        match metric["__name__"].as_str() {
            Some("probe_success") => p.up = value == 1.0,
            Some("probe_ssl_earliest_cert_expiry") => p.expires = Some(DateTime::<Utc>::from_timestamp(value as i64, 0).ok_or("bad expiry")?.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            _ => { p.serial = serial(&metric["serialnumber"]); p.names = names(&metric["subjectalternative"], ','); }
        }
    }
    Ok(probes)
}

fn read_log(k: &mut Kit, i: usize, domain: &str) -> Result<Value> {
    let query = [("q", domain), ("output", "json"), ("exclude", "expired"), ("deduplicate", "Y")];
    let mut reply = k.fetch("Fetch issued certificates", "GET", "https://crt.sh/", Req { query: &query, item: Some(i), soft: true, ..Default::default() })?;
    if let Some(text) = reply["data"].as_str() { reply = serde_json::from_str(text).unwrap_or(Value::Null); } // an error page is not JSON
    let time = |v: &Value| format!("{}Z", cell(v).chars().take(19).collect::<String>());
    let certs: Vec<Value> = list(&reply).iter().map(|c| json!({ "serial": serial(&c["serial_number"]), "names": names(&c["name_value"], '\n'), "notBefore": time(&c["not_before"]), "notAfter": time(&c["not_after"]) })).collect();
    Ok(json!({ "domain": domain, "ok": reply.is_array(), "certs": certs }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let (endpoints, problems) = check_list(&list(&k.sheet_rows("Read endpoints", &sheet, "Endpoints")?));
    let history: Vec<Value> = list(&k.sheet_rows("Read earlier alerts", &sheet, "Alerts")?).iter().filter(|r| !cell(&r["key"]).is_empty())
        .map(|r| HISTORY.iter().map(|c| (c.to_string(), json!(cell(&r[*c])))).collect()).collect();
    let url = k.setting("PROMETHEUS_URL", "https://prometheus.example.com") + "/api/v1/query";
    let served = k.fetch("Read served certificates", "GET", &url, Req { query: &[("query", QUERY)], auth: Some("header:Authorization:PROMETHEUS_AUTH"), ..Default::default() })?;
    let mut domains: Vec<&str> = vec![];
    for e in &endpoints { if !e.domain.is_empty() && !domains.contains(&e.domain.as_str()) { domains.push(&e.domain); } }
    let mut logs = vec![];
    for (i, d) in domains.iter().enumerate() { logs.push(read_log(k, i, d)?); }
    Ok(json!({ "now": k.now(), "endpoints": endpoints, "problems": problems, "probes": read_probes(&list(&served["data"]["result"]))?, "logs": logs, "history": history,
        "settings": { "deployHours": k.setting_json("DEPLOY_HOURS", json!(24))?, "remindDays": k.setting_json("REMIND_DAYS", json!(7))?, "maxNames": k.setting_json("MAX_NAMES", json!(20))?,
            "platformChannel": k.setting("PLATFORM_CHANNEL", "#platform"), "escalationChannel": k.setting("ESCALATION_CHANNEL", "#platform-leads") } }))
}

// Decide

fn days(from: &str, to: &str) -> Result<f64> {
    let parse = |s: &str| DateTime::parse_from_rfc3339(&if s.contains('T') { s.to_string() } else { format!("{s}T00:00:00Z") });
    Ok((parse(to)? - parse(from)?).num_milliseconds() as f64 / 86_400_000.0)
}
fn covers(names: &[String], host: &str) -> bool { names.iter().any(|n| n == host || n.strip_prefix("*.").is_some_and(|n| host.split_once('.').is_some_and(|h| h.1 == n))) }
fn rank(stage: &str) -> usize { ["ok", "watch", "warning", "critical"].iter().position(|s| *s == stage).unwrap_or(0) }

/// Limits follow the certificate's lifetime. A fixed 30 days is far too late for a yearly purchase and constant noise on a 47-day certificate.
fn limits(life: Option<f64>, manual: bool) -> (f64, f64) {
    match life {
        None => (30.0, 7.0),
        Some(l) if manual => ((l / 3.0).min(45.0), (l / 6.0).min(14.0)),
        Some(l) => ((l / 4.0).min(30.0), (l / 10.0).min(10.0)),
    }
}

fn inspect(e: &Endpoint, data: &Input) -> Result<Finding> {
    let (now, manual) = (&data.now, e.renewal == "manual");
    let served: Vec<(&Probe, &str)> = data.probes.iter().filter(|p| p.endpoint == e.id && p.up).filter_map(|p| Some((p, p.expires.as_deref()?))).collect();
    let Some((worst, expires)) = served.iter().copied().min_by_key(|p| p.1) else {
        return Ok(Finding { stage: "warning", cause: "unreachable", days_left: None, expires: String::new(), advice: "No probe could read a certificate. Check the endpoint, or remove it from the list if it is retired.".into() });
    };
    let log = data.logs.iter().find(|l| l.domain == e.domain && l.ok);
    let issued: Vec<&Cert> = log.iter().flat_map(|l| &l.certs).filter(|c| covers(&c.names, &e.host)).collect();
    let leaf = issued.iter().find(|c| c.serial == worst.serial);
    let left = days(now, expires)?;
    let (warn, critical) = limits(leaf.map(|c| days(&c.not_before, &c.not_after)).transpose()?, manual);
    let settled = |c: &Cert| -> Result<bool> { Ok(days(&c.not_before, now)? * 24.0 >= data.settings.deploy_hours) };
    let mut newer: Option<&Cert> = None;
    let serials: BTreeSet<&str> = served.iter().map(|p| p.0.serial.as_str()).collect();
    let mut rolling = false; // two certificates side by side are normal while a new one is being rolled out
    for c in &issued {
        if !settled(c)? { rolling |= serials.contains(c.serial.as_str()); continue; }
        // A renewal repeats a name of the old certificate. A wildcard bought for another service only happens to match.
        if !c.names.iter().any(|n| worst.names.contains(n)) { continue; }
        if c.not_after.as_str() > leaf.map_or(expires, |l| &l.not_after) && days(expires, &c.not_after)? > 1.0 && newer.is_none_or(|n| c.not_before > n.not_before) { newer = Some(c); }
    }
    let found = |stage, cause, advice| Ok(Finding { stage, cause, days_left: Some(left.floor() as i64), expires: expires[..10].into(), advice });
    let waiting = |c: &Cert| format!("A new certificate was issued on {} but the old one is still served. Reload or restart the server and check its deploy hook.", &c.not_before[..10]);

    if let Some((p, _)) = served.iter().find(|(p, _)| left > 0.0 && !p.names.is_empty() && !covers(&p.names, &e.host)) {
        let names = p.names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        return found("critical", "wrong name", format!("The certificate served in {} is for {names}. Browsers reject it. Install the right certificate.", p.region));
    }
    if left < warn {
        let stage = if left < critical { "critical" } else { "warning" };
        if let Some(l) = leaf {
            if days(expires, &l.not_after)? > 1.0 { return found(stage, "chain", format!("The certificate itself is valid until {}, but an intermediate in the chain ends first. Install the current chain from the issuer.", &l.not_after[..10])); }
        }
        if let Some(c) = newer { return found(stage, "not deployed", waiting(c)); }
        if manual { return found(stage, "manual renewal", "This certificate is renewed by hand. Order the new one now.".into()); }
        if log.is_some() { return found(stage, "renewal failed", "Automatic renewal should have happened by now and no new certificate is in the public logs. Read the ACME client log.".into()); }
        return found(stage, "renewal unconfirmed", "The public logs could not be used, so it is unknown whether a new certificate exists. Check the renewal by hand.".into());
    }
    if serials.len() > 1 && !rolling {
        let seen = served.iter().map(|(p, x)| format!("{}: {}", p.region, &x[..10])).collect::<Vec<_>>().join(", ");
        return found("warning", "split", format!("Probes see different certificates ({seen}). At least one server still has an old one."));
    }
    if let Some(c) = newer { return found("watch", "not deployed", waiting(c)); }
    found("ok", "", String::new())
}

fn when(f: &Finding) -> String {
    match f.days_left {
        None => "could not be checked".into(),
        Some(d) if d < 0 => format!("expired on {}", f.expires),
        Some(d) => format!("expires in {d} day{} ({})", if d == 1 { "" } else { "s" }, f.expires),
    }
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let Input { now, endpoints, history, settings: cfg, .. } = &data;
    // Without any probe data every endpoint would look unreachable. That is one monitoring fault, not many certificate faults.
    if endpoints.is_empty() || !data.probes.iter().any(|p| p.up) {
        let message = if endpoints.is_empty() { "The endpoint list is empty, so no certificate was checked." } else { "Prometheus returned no successful TLS probe, so no certificate was checked." };
        return Ok(json!({ "status": "blocked", "message": message, "pages": [], "tickets": [], "comments": [], "posts": [], "emails": [], "rows": [], "counts": { "ok": 0, "watch": 0, "warning": 0, "critical": 0 } }));
    }
    let today = &now[..10];
    let (mut pages, mut tickets, mut comments, mut emails, mut rows, mut lines) = (vec![], vec![], vec![], vec![], vec![], Vec::<Line>::new());
    let mut counts = [0; 4];
    for e in endpoints {
        let mut f = inspect(e, &data)?;
        let last = history.iter().rfind(|h| h.key == e.id).cloned().unwrap_or(Alert { key: String::new(), stage: "ok".into(), cause: String::new(), ticket: String::new(), since: today.into(), notified_on: String::new() });
        if f.cause == "unreachable" && last.stage == "critical" { f.stage = "critical"; } // losing sight of it is not an improvement
        let (now_rank, before) = (rank(f.stage), rank(&last.stage));
        counts[now_rank] += 1;
        let age = if last.notified_on.is_empty() { 0.0 } else { days(&last.notified_on, today)? };
        let due = now_rank == before && ((f.stage == "critical" && age >= 1.0) || (f.stage == "warning" && age >= cfg.remind_days));
        if now_rank == before && f.cause == last.cause && !due { continue; }

        let since = if before > 0 { last.since.as_str() } else { today };
        let what = if f.stage == "ok" { format!("is fine again, {}", when(&f)) } else { when(&f) };
        let advice = if f.advice.is_empty() { String::new() } else { format!(" {}", f.advice) };
        let text = format!("{} *{}* {what}.{advice}", [":white_check_mark:", ":eyes:", ":warning:", ":red_circle:"][now_rank], e.id);
        let days_left = f.days_left.unwrap_or(0);
        let channel = if e.channel.is_empty() { &cfg.platform_channel } else { &e.channel };
        lines.push(Line { channel: channel.clone(), rank: now_rank, days_left, text: format!("{text} Owner: {}.", e.owner) });
        if due { lines.push(Line { channel: cfg.escalation_channel.clone(), rank: now_rank, days_left, text: format!("{text} Open since {since}. Owner: {}.", e.owner) }); }
        let title = format!("TLS certificate {} {}", e.id, when(&f));
        if now_rank == 3 && before < 3 {
            pages.push(json!({ "event_action": "trigger", "dedup_key": format!("tls-{}", e.id), "payload": { "summary": title, "source": e.id, "severity": "critical", "component": e.owner, "class": f.cause, "custom_details": { "advice": f.advice } } }));
        }
        if now_rank < 3 && before == 3 { pages.push(json!({ "event_action": "resolve", "dedup_key": format!("tls-{}", e.id) })); }
        let new_ticket = now_rank >= 2 && last.ticket.is_empty();
        if new_ticket { tickets.push(json!({ "key": e.id, "summary": title, "description": format!("{}\nOwner: {}", f.advice, e.owner) })); }
        else if !last.ticket.is_empty() { comments.push(json!({ "ticket": last.ticket, "text": format!("{} {what}.{advice}", e.id) })); }
        if e.renewal == "manual" && !e.owner_email.is_empty() && now_rank > before && now_rank >= 2 {
            emails.push(json!({ "to": e.owner_email, "subject": format!("Renew the TLS certificate for {}", e.host), "text": format!("{} {}.{advice}\n\nA ticket tracks this until the new certificate is served.", e.id, when(&f)) }));
        }
        rows.push(json!({ "key": e.id, "stage": f.stage, "cause": f.cause, "ticket": if now_rank == 0 { "" } else { &last.ticket }, "since": since, "notifiedOn": today, "newTicket": new_ticket }));
    }

    // Names with a valid certificate that nobody listed. Each one is reported once.
    let known = |n: &str| endpoints.iter().any(|e| e.host == n) || history.iter().any(|h| h.key.strip_prefix("name:").unwrap_or(&h.key) == n);
    let found: BTreeSet<&str> = data.logs.iter().flat_map(|l| &l.certs).filter(|c| c.not_after > *now).flat_map(|c| &c.names).map(String::as_str).filter(|n| !n.starts_with("*.") && !known(n)).collect();
    let found: Vec<&str> = found.into_iter().take(cfg.max_names).collect();
    if !found.is_empty() {
        lines.push(Line { channel: cfg.platform_channel.clone(), rank: 1, days_left: 0, text: format!(":mag: Certificates exist for names that are not in the list: {}. Add them, or find out who requested them.", found.join(", ")) });
    }
    rows.extend(found.iter().map(|n| json!({ "key": format!("name:{n}"), "stage": "listed", "cause": "", "ticket": "", "since": today, "notifiedOn": today, "newTicket": false })));
    lines.extend(data.problems.iter().map(|p| Line { channel: cfg.platform_channel.clone(), rank: 1, days_left: 1, text: format!(":pencil2: Endpoint list: {p}") }));

    lines.sort_by_key(|l| (std::cmp::Reverse(l.rank), l.days_left));
    let mut posts: Vec<(&str, String)> = vec![];
    for l in &lines {
        match posts.iter_mut().find(|p| p.0 == l.channel) {
            Some(p) => p.1 += &format!("\n{}", l.text),
            None => posts.push((&l.channel, format!("*TLS certificates*\n{}", l.text))),
        }
    }
    let failed: Vec<&str> = data.logs.iter().filter(|l| !l.ok).map(|l| l.domain.as_str()).collect();
    let note = if failed.is_empty() { String::new() } else { format!(" No public log data for {}.", failed.join(", ")) };
    let [ok, watch, warning, critical] = counts;
    Ok(json!({ "status": if lines.is_empty() { "quiet" } else { "changes" }, "message": format!("{} endpoint(s): {critical} critical, {warning} warning, {watch} to watch, {ok} fine.{note}", endpoints.len()),
        "pages": pages, "tickets": tickets, "comments": comments, "posts": posts.iter().map(|(c, t)| json!({ "channel": c, "text": t })).collect::<Vec<_>>(), "emails": emails, "rows": rows,
        "counts": { "ok": ok, "watch": watch, "warning": warning, "critical": critical } }))
}

// Act

fn jira(k: &mut Kit, step: &str, path: &str, body: Value) -> Result<Value> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue" + path;
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append("Log run", &sheet, "Runs", &["ranAt", "status", "summary"], &[json!({ "ranAt": input["now"], "status": out["status"], "summary": out["message"] })])?;
    if out["status"] == "blocked" { k.slack("Report blind spot", &cell(&input["settings"]["platformChannel"]), &format!(":warning: TLS check did not run. {}", cell(&out["message"])))?; }
    for mut page in list(&out["pages"]) {
        if k.live { page["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
        k.send("Page or resolve", "POST", "https://events.pagerduty.com/v2/enqueue", Req { body: Some(page), ..Default::default() })?;
    }
    for p in list(&out["posts"]) { k.slack("Post to owners", &cell(&p["channel"]), &cell(&p["text"]))?; }
    for m in list(&out["emails"]) { k.gmail("Email buyer", &cell(&m["to"]), &cell(&m["subject"]), &cell(&m["text"]))?; }
    let mut created = vec![];
    for t in list(&out["tickets"]) {
        let fields = json!({ "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": t["summary"], "description": t["description"] });
        created.push(jira(k, "Open ticket", "", json!({ "fields": fields }))?["key"].clone());
    }
    for c in list(&out["comments"]) { jira(k, "Comment on ticket", &format!("/{}/comment", cell(&c["ticket"])), json!({ "body": c["text"] }))?; }
    let mut rows = list(&out["rows"]);
    let mut created = created.into_iter();
    for r in rows.iter_mut().filter(|r| r["newTicket"] == true) { r["ticket"] = created.next().unwrap_or_default(); }
    k.sheet_append("Save alert state", &sheet, "Alerts", &HISTORY, &rows)?; // last, so that people were told first
    Ok(())
}

adesk::automation!(build_input, run, act);
