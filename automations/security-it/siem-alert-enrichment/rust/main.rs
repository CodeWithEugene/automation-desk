//! SIEM alert enrichment and triage. See ../README.md.
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const CLAIM: &str = "INSERT INTO siem_alerts (alert_id, received_at, host, srcip, rule_id) VALUES ($1, $2::timestamptz, $3, $4, $5) ON CONFLICT (alert_id) DO NOTHING RETURNING alert_id";
const ASSET: &str = "SELECT coalesce((SELECT criticality FROM assets WHERE hostname = $1), 'unknown') AS criticality, coalesce((SELECT owner FROM assets WHERE hostname = $1), '') AS owner";
const IDENTITY: &str = "SELECT coalesce((SELECT privileged FROM identities WHERE username = $1), false) AS privileged";
const HISTORY: &str = "SELECT count(*) FILTER (WHERE srcip = $1 AND srcip <> '')::int AS same_source, count(DISTINCT rule_id) FILTER (WHERE host = $2)::int AS host_rules FROM siem_alerts WHERE received_at > $3::timestamptz - interval '24 hours' AND alert_id <> $4";
const ALLOW: &str = "SELECT EXISTS (SELECT 1 FROM siem_allowlist WHERE ip = $1 AND expires_at > $2::timestamptz) AS allowlisted";
const SAVE: &str = "UPDATE siem_alerts SET priority = $2, score = $3 WHERE alert_id = $1 RETURNING alert_id";
const COLUMNS: [&str; 6] = ["alertId", "priority", "score", "summary", "reasons", "loggedAt"];

#[derive(Deserialize)]
struct Input { now: String, alert: Alert, asset: Asset, privileged: bool, history: History, allowlisted: bool, vt: Option<Vt>, abuse: Option<Abuse> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Alert { id: String, rule_id: String, title: String, level: String, host: String, user: String, srcip: String, is_public: bool }
#[derive(Deserialize)]
struct Asset { criticality: String, owner: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History { same_source: i64, host_rules: i64 }
#[derive(Deserialize)]
struct Vt { malicious: i64 }
#[derive(Deserialize)]
struct Abuse { score: i64, whitelisted: bool, usage: String }

fn base(level: &str) -> Option<i64> { [("informational", 0), ("low", 10), ("medium", 30), ("high", 50), ("critical", 70)].iter().find(|x| x.0 == level).map(|x| x.1) }

// Collect

/// Private, loopback, link-local, carrier NAT and multicast addresses are never sent to outside services.
fn is_inside(ip: &str) -> bool {
    if ip.contains(':') { return ip == "::1" || ip == "::" || ["fc", "fd", "fe8", "fe9", "fea", "feb", "ff", "::ffff:"].iter().any(|p| ip.starts_with(p)); }
    let mut parts = ip.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let (x, y) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    [0, 10, 127].contains(&x) || x >= 224 || (x == 172 && (16..32).contains(&y)) || (x, y) == (192, 168) || (x, y) == (169, 254) || (x == 100 && (64..128).contains(&y))
}

fn normalise(body: &Value) -> (bool, Value) {
    let text = |v: &Value| match v { Value::String(s) => s.trim().to_string(), Value::Number(n) if n.is_i64() => n.to_string(), _ => String::new() };
    let raw = text(&body["srcip"]).to_lowercase();
    let parts: Vec<&str> = raw.split('.').collect();
    let v4 = parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n < 256));
    let v6 = raw.contains(':') && raw.bytes().all(|b| b.is_ascii_hexdigit() || b == b':');
    let ip = if v4 || v6 { raw.clone() } else { String::new() };
    let (id, rule, host, level) = (text(&body["id"]), text(&body["rule"]["id"]), text(&body["host"]).to_lowercase(), text(&body["rule"]["level"]).to_lowercase());
    let ok = !id.is_empty() && !rule.is_empty() && !host.is_empty() && base(&level).is_some();
    let public = !ip.is_empty() && !is_inside(&ip);
    let title: String = text(&body["rule"]["title"]).chars().take(200).collect();
    (ok, json!({ "id": id, "ruleId": rule, "title": title, "level": level, "host": host, "user": text(&body["user"]).to_lowercase(), "srcip": ip, "isPublic": public }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("SIEM alert webhook")?;
    let now = k.now();
    let (ok, alert) = normalise(&body);
    if !ok {
        let channel = k.setting("SOC_CHANNEL", "#soc");
        k.slack("Report broken feed", &channel, ":warning: The SIEM sent an alert without id, rule, host or a known level. It was not triaged.")?;
        k.stop("Unusable alert");
    }
    let (now_v, ip) = (json!(now), alert["srcip"].as_str().unwrap_or("").to_string());
    let claimed = k.sql_write("Claim alert", CLAIM, &[alert["id"].clone(), now_v.clone(), alert["host"].clone(), alert["srcip"].clone(), alert["ruleId"].clone()])?;
    if claimed.as_array().is_some_and(Vec::is_empty) { k.stop("Already triaged"); }
    let asset = k.sql_rows("Read asset", ASSET, std::slice::from_ref(&alert["host"]))?[0].clone();
    let identity = k.sql_rows("Read identity", IDENTITY, std::slice::from_ref(&alert["user"]))?[0].clone();
    let history = k.sql_rows("Read 24 hour history", HISTORY, &[alert["srcip"].clone(), alert["host"].clone(), now_v.clone(), alert["id"].clone()])?[0].clone();
    let allow = k.sql_rows("Read allowlist", ALLOW, &[alert["srcip"].clone(), now_v])?[0].clone();
    let (mut vt, mut abuse) = (Value::Null, Value::Null);
    if alert["isPublic"] == true {
        let url = format!("https://www.virustotal.com/api/v3/ip_addresses/{}", ip.replace(':', "%3A"));
        let v = k.fetch("Check VirusTotal", "GET", &url, Req { auth: Some("header:x-apikey:VIRUSTOTAL_API_KEY"), soft: true, ..Default::default() })?;
        let a = k.fetch("Check AbuseIPDB", "GET", "https://api.abuseipdb.com/api/v2/check", Req { query: &[("ipAddress", &ip), ("maxAgeInDays", "90")], auth: Some("header:Key:ABUSEIPDB_API_KEY"), soft: true, ..Default::default() })?;
        let stats = &v["data"]["attributes"]["last_analysis_stats"];
        if stats.is_object() { vt = json!({ "malicious": stats["malicious"].as_i64().unwrap_or(0) }); }
        let found = &a["data"];
        if found["abuseConfidenceScore"].is_i64() {
            abuse = json!({ "score": found["abuseConfidenceScore"], "whitelisted": found["isWhitelisted"] == true, "usage": found["usageType"].as_str().unwrap_or("") });
        }
    }
    Ok(json!({ "now": now, "alert": alert, "asset": { "criticality": asset["criticality"], "owner": asset["owner"] }, "privileged": identity["privileged"] == true,
        "history": { "sameSource": history["same_source"], "hostRules": history["host_rules"] }, "allowlisted": allow["allowlisted"] == true, "vt": vt, "abuse": abuse }))
}

// Decide

fn run(value: Value) -> Result<Value> {
    let Input { now, alert, asset, privileged, history, allowlisted, vt, abuse } = serde_json::from_value(value)?;
    let mut score = base(&alert.level).ok_or("unknown level")?;
    let mut reasons = vec![format!("rule level {}", alert.level)];
    let mut add = |reasons: &mut Vec<String>, points: i64, why: String| { score += points; reasons.push(format!("+{points} {why}")); };

    let public = alert.is_public;
    let bad = abuse.as_ref().is_some_and(|a| a.score >= 75) || vt.as_ref().is_some_and(|v| v.malicious >= 5);
    let doubtful = abuse.as_ref().is_some_and(|a| a.score >= 25) || vt.as_ref().is_some_and(|v| v.malicious >= 1);
    let verdict = if !public { "internal" } else if bad { "malicious" } else if doubtful { "suspicious" } else if vt.is_some() || abuse.is_some() { "no reports" } else { "not checked" };
    if verdict == "malicious" { add(&mut reasons, 25, "source reported as malicious".into()); }
    if verdict == "suspicious" { add(&mut reasons, 10, "source has some reports".into()); }
    let missing = public && (vt.is_none() || abuse.is_none());
    if missing { reasons.push("a reputation service did not answer".into()); }
    let weight = match asset.criticality.as_str() { "crown" => 20, "high" => 10, "unknown" => 5, _ => 0 };
    if weight > 0 { add(&mut reasons, weight, format!("asset criticality {}", asset.criticality)); }
    if privileged { add(&mut reasons, 15, "privileged account".into()); }
    if history.same_source >= 5 { add(&mut reasons, 10, format!("{} other alerts from this source in 24 hours", history.same_source)); }
    if history.host_rules >= 3 { add(&mut reasons, 10, format!("{} different rules fired on this host in 24 hours", history.host_rules)); }
    let score = score.min(100);

    let mut priority = if score >= 80 { "p1" } else if score >= 55 { "p2" } else if score >= 30 { "p3" } else { "closed" };
    if priority == "closed" && missing { priority = "p3"; reasons.push("kept for review because the source could not be checked".into()); }
    if allowlisted {
        if alert.level == "critical" { priority = "p2"; reasons.push("source is allowlisted, but the rule is critical".into()); }
        else { priority = "closed"; reasons.push("source is on the allowlist".into()); }
    }

    let offer = priority == "p1" && verdict == "malicious" && !allowlisted && !abuse.as_ref().is_some_and(|a| a.whitelisted);
    let summary = format!("{} {} on {}", priority.to_uppercase(), if alert.title.is_empty() { &alert.rule_id } else { &alert.title }, alert.host);
    let rep = if public {
        let first = abuse.as_ref().map_or("no answer".into(), |a| if a.usage.is_empty() { format!("{}/100", a.score) } else { format!("{}/100, {}", a.score, a.usage) });
        let second = vt.as_ref().map_or("no answer".into(), |v| format!("{} engines", v.malicious));
        format!("AbuseIPDB {first}; VirusTotal {second}")
    } else { "not a public address".into() };
    let or = |s: &str, d: &str| if s.is_empty() { d.to_string() } else { s.to_string() };
    let evidence = format!("{summary} (score {score})\nAlert {}, rule {}, user {}\nSource {}: {verdict}. {rep}\nAsset: {}, owner {}\nWhy: {}",
        alert.id, alert.rule_id, or(&alert.user, "none"), or(&alert.srcip, "none"), asset.criticality, or(&asset.owner, "unknown"), reasons.join("; "));
    let page = (priority == "p1").then(|| json!({ "event_action": "trigger", "dedup_key": format!("siem|{}|{}", alert.host, alert.rule_id),
        "payload": { "summary": summary, "source": alert.host, "severity": "critical", "timestamp": now } }));
    let block = offer.then(|| json!({ "mode": "block", "configuration": { "target": if alert.srcip.contains(':') { "ip6" } else { "ip" }, "value": alert.srcip }, "notes": format!("SIEM alert {}", alert.id) }));
    Ok(json!({ "alertId": alert.id, "priority": priority, "score": score, "verdict": verdict, "reasons": reasons, "summary": summary, "evidence": evidence, "offerBlock": offer, "ip": alert.srcip, "page": page, "block": block }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let text = |key: &str| out[key].as_str().unwrap_or_default();
    let (channel, priority) = (k.setting("SOC_CHANNEL", "#soc"), text("priority"));
    k.sql_write("Save score", SAVE, &[out["alertId"].clone(), out["priority"].clone(), out["score"].clone()])?;
    if priority == "p3" || priority == "closed" {
        let (step, tab) = if priority == "p3" { ("Queue for review", "Queue") } else { ("Log closed alert", "Closed") };
        let reasons: Vec<&str> = out["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let row = json!({ "alertId": out["alertId"], "priority": priority, "score": out["score"], "summary": out["summary"], "reasons": reasons.join("; "), "loggedAt": input["now"] });
        let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
        k.sheet_append(step, &sheet, tab, &COLUMNS, &[row])?;
        return Ok(());
    }
    if priority == "p1" {
        // As in n8n, the credential adds the key last. The recorded request leaves it out.
        let mut body = out["page"].clone();
        if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
        k.send("Page on-call", "POST", "https://events.pagerduty.com/v2/enqueue", Req { body: Some(body), ..Default::default() })?;
    }
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": text("summary"), "description": text("evidence") } });
    k.send("Open incident ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    k.slack("Post evidence", &channel, text("evidence"))?;
    if out["offerBlock"] != true { return Ok(()); }
    let ip = text("ip");
    if !k.approval("Ask to block address", &channel, &format!("Block {ip} at the edge for all zones? {}", text("summary")))? {
        k.slack("Note no block", &channel, &format!("No block was placed for {ip}. Declined or not answered in 30 minutes."))?;
        return Ok(());
    }
    let url = format!("https://api.cloudflare.com/client/v4/accounts/{}/firewall/access_rules/rules", k.setting("CLOUDFLARE_ACCOUNT_ID", "YOUR_ACCOUNT_ID"));
    let done = k.send("Block at Cloudflare", "POST", &url, Req { body: Some(out["block"].clone()), auth: Some("bearer:CLOUDFLARE_API_TOKEN"), ..Default::default() })?;
    let note = if done["success"] == true { format!("Blocked {ip}. Remove the rule when the incident closes.") } else { format!(":warning: The block for {ip} failed. Block it by hand.") };
    k.slack("Confirm block", &channel, &note)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
