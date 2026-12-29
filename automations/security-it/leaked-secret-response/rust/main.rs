//! Respond to a leaked secret: grade it, revoke or assign rotation, verify, escalate. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const API: &str = "https://api.github.com";
const CLAIM: &str = "INSERT INTO secret_incidents (alert_key, claimed_at) VALUES ($1, $2) ON CONFLICT (alert_key) DO UPDATE SET claimed_at = $2 WHERE secret_incidents.outcome IS NULL AND secret_incidents.claimed_at < $2::timestamptz - interval '15 minutes' RETURNING alert_key";
const NOTIFIED: &str = "UPDATE secret_incidents SET severity = $2, outcome = 'notified' WHERE alert_key = $1 RETURNING alert_key";
const CONTAINED: &str = "UPDATE secret_incidents SET severity = $2, outcome = 'contained' WHERE alert_key = $1 RETURNING alert_key";
const ESCALATED: &str = "UPDATE secret_incidents SET outcome = 'escalated' WHERE alert_key = $1 RETURNING alert_key";
const GH: &str = "bearer:GITHUB_TOKEN";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, repo: String, number: i64, alert: Alert, visibility: String, locations: Vec<Location>, author: Option<String>, committed_at: Option<String>, playbooks: Vec<Value>, settings: Settings }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Alert { secret_type: String, validity: String, publicly_leaked: bool, bypassed_by: Option<String>, created_at: String, url: String }
#[derive(Deserialize)]
struct Location { path: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { security_channel: String, security_owner: String }

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn security(k: &Kit) -> String { k.setting("SECURITY_CHANNEL", "#security") }
fn key_of(d: &Value) -> String { format!("{}#{}:{}", text(&d["repo"]), d["number"], text(&d["action"])) }
fn alert_url(d: &Value) -> String { format!("{API}/repos/{}/secret-scanning/alerts/{}", text(&d["repo"]), d["number"]) }
fn gh(query: &'static [(&'static str, &'static str)]) -> Req<'static> { Req { query, auth: Some(GH), ..Default::default() } }

// Collect

fn repo_ok(repo: &str, org: &str) -> bool {
    let part = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    repo.split_once('/').is_some_and(|(o, r)| o == org && part(o) && part(r))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Secret scanning webhook")?;
    let repo = text(&body["repository"]["full_name"]).to_string();
    let number = body["alert"]["number"].as_i64().unwrap_or(0);
    let action = text(&body["action"]).to_string();
    let now = k.now();
    if !(["created", "reopened", "publicly_leaked", "validated"].contains(&action.as_str()) && repo_ok(&repo, &k.setting("GITHUB_ORG", "example-org")) && number > 0) {
        k.stop("Not an alert this automation handles");
    }
    let ids = json!({ "repo": repo, "number": number, "action": action });
    if k.sql_write("Claim the alert", CLAIM, &[json!(key_of(&ids)), json!(now)])?.as_array().is_none_or(Vec::is_empty) { k.stop("Another delivery is handling this alert"); }

    let alert = k.fetch("Read the alert", "GET", &alert_url(&ids), gh(&[("hide_secret", "true")]))?;
    let locations = k.fetch("Read the locations", "GET", &(alert_url(&ids) + "/locations"), gh(&[("per_page", "100")]))?;
    let locations = locations.as_array().ok_or("locations is not a list")?;
    let repository = k.fetch("Read the repository", "GET", &format!("{API}/repos/{repo}"), gh(&[]))?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let playbooks = k.sheet_rows("Read playbooks", &sheet, "Playbooks")?;
    let sha = locations.iter().filter(|l| l["type"] == "commit").map(|l| text(&l["details"]["commit_sha"])).find(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    let commit = match sha { Some(s) => k.fetch("Read the commit", "GET", &format!("{API}/repos/{repo}/commits/{s}"), gh(&[]))?, None => Value::Null };
    let found: Vec<Value> = locations.iter().filter(|l| !text(&l["type"]).is_empty()).map(|l| json!({ "type": l["type"], "path": l["details"]["path"] })).collect();
    Ok(json!({ "now": now, "repo": repo, "number": number, "action": action, "alert": {
        "secretType": alert["secret_type"], "validity": alert["validity"].as_str().unwrap_or("unknown"), "publiclyLeaked": alert["publicly_leaked"] == true,
        "bypassedBy": alert["push_protection_bypassed_by"]["login"], "state": alert["state"], "createdAt": alert["created_at"], "url": alert["html_url"] },
        "visibility": repository["visibility"], "locations": found, "author": commit["author"]["login"], "committedAt": commit["commit"]["author"]["date"],
        "playbooks": playbooks, "settings": { "securityChannel": security(k), "securityOwner": k.setting("SECURITY_OWNER", "security-team") } }))
}

// Decide

fn test_path(path: &str) -> bool {
    let parts: Vec<String> = path.split('/').map(str::to_lowercase).collect();
    parts[..parts.len() - 1].iter().any(|p| ["test", "tests", "fixture", "fixtures", "example", "examples", "testdata", "docs"].contains(&p.as_str()))
}

/// The longest matching prefix wins. "*" is the fallback.
fn playbook_for<'a>(rows: &'a [Value], kind: &str) -> Option<&'a Value> {
    rows.iter().filter(|r| r["secretType"] != "*" && kind.starts_with(text(&r["secretType"]))).rev().max_by_key(|r| text(&r["secretType"]).len())
        .or_else(|| rows.iter().find(|r| r["secretType"] == "*"))
}

fn run(data: Value) -> Result<Value> {
    let Input { now, repo, number, alert, visibility, locations, author, committed_at, playbooks, settings } = serde_json::from_value(data)?;
    let book = playbook_for(&playbooks, &alert.secret_type);
    let field = |name: &str| book.map(|b| text(&b[name])).filter(|v| !v.is_empty());
    let critical = field("critical") == Some("yes");
    let public = visibility == "public" || alert.publicly_leaked;
    let test_only = !locations.is_empty() && locations.iter().all(|l| l.path.as_deref().is_some_and(test_path));
    let since = committed_at.as_deref().unwrap_or(&alert.created_at);
    let hours = (DateTime::parse_from_rfc3339(&now)? - DateTime::parse_from_rfc3339(since)?).num_seconds().div_euclid(3600).max(0);
    let mut reasons = vec![format!("Validity reported by GitHub: {}", alert.validity), if public { "Publicly exposed".into() } else { format!("Repository is {visibility}") }];
    if critical { reasons.push(format!("{} keys are marked critical", field("provider").unwrap_or_default())); }
    let bypass = alert.bypassed_by.filter(|s| !s.is_empty());
    if let Some(who) = bypass { reasons.push(format!("Push protection was bypassed by {who}")); }
    if book.is_none() { reasons.push("No playbook row matches this secret type".into()); }

    let act_route = if field("revoker") == Some("github") { "revoke" } else { "rotate" };
    let (severity, route) = if alert.validity == "inactive" { ("P4", "close") }
        else if test_only && alert.validity != "active" && !public {
            reasons.push("Every location is a test, example or docs path".into());
            ("P3", "review")
        } else {
            let severity = if alert.validity == "active" { if public || critical { "P1" } else { "P2" } }
                else if public { if critical { "P1" } else { "P2" } }
                else if critical { "P2" } else { "P3" };
            (severity, act_route)
        };
    let deadline = match severity { "P1" => 60, "P2" => 240, "P3" => 1440, _ => 0 };
    let owner = field("owner").map(str::to_string).unwrap_or(settings.security_owner);
    let channel = field("channel").map(str::to_string).unwrap_or(settings.security_channel);
    let steps = field("steps").unwrap_or("Find who owns this credential, issue a new one, replace it everywhere, then disable the old one at the provider.");
    let who = author.filter(|a| !a.is_empty()).map(|a| format!(" by {a}")).unwrap_or_default();
    let summary = format!("{severity} leaked {} in {repo} (alert #{number})", alert.secret_type);
    let mut lines = vec![format!("{summary}. Exposed for {hours} hour(s){who}.")];
    lines.extend(reasons.iter().map(|r| format!("- {r}")));
    lines.extend([format!("Owner: {owner}"), format!("Do now: {steps}"), alert.url]);
    Ok(json!({ "severity": severity, "route": route, "deadlineMinutes": deadline, "owner": owner, "ownerChannel": channel, "exposureHours": hours,
        "reasons": reasons, "steps": steps, "summary": summary, "message": lines.join("\n") }))
}

// Act

fn resolve(k: &mut Kit, data: &Value) -> Result<()> {
    let body = json!({ "state": "resolved", "resolution": "revoked", "resolution_comment": "GitHub reports the credential inactive. Closed by the response workflow." });
    k.send("Resolve the alert", "PATCH", &alert_url(data), Req { body: Some(body), auth: Some(GH), ..Default::default() })?;
    Ok(())
}

fn contained(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    k.sql_write("Record contained", CONTAINED, &[json!(key_of(data)), out["severity"].clone()])?;
    let c = security(k);
    k.slack("Report containment", &c, &format!(":white_check_mark: Contained: {}. Check the provider logs for use during the {} exposed hour(s).", text(&out["summary"]), out["exposureHours"]))?;
    Ok(())
}

fn revoke(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let c = security(k);
    if !k.approval("Ask to revoke", &c, &format!("{}\n\nRevoke it now? Whatever uses it stops working.", text(&out["summary"])))? { return Ok(()); }
    let secret = k.fetch("Fetch the secret value", "GET", &alert_url(data), gh(&[]))?["secret"].clone();
    // The revocation endpoint refuses authenticated calls, so no auth here.
    k.send("Revoke at GitHub", "POST", &format!("{API}/credentials/revoke"), Req { body: Some(json!({ "credentials": [secret] })), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    k.slack("Tell the owner", text(&out["ownerChannel"]), text(&out["message"]))?;
    if out["route"] == "close" {
        resolve(k, data)?;
        return contained(k, data, out);
    }
    if out["route"] == "revoke" { revoke(k, data, out)?; }
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": out["summary"], "description": out["message"] } });
    k.send("Open incident", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    k.sql_write("Mark notified", NOTIFIED, &[json!(key_of(data)), out["severity"].clone()])?;
    if k.live { std::thread::sleep(std::time::Duration::from_secs(out["deadlineMinutes"].as_u64().unwrap_or(0) * 60)); }
    let again = k.fetch("Check the alert again", "GET", &(alert_url(data) + "?hide_secret=true&recheck=1"), gh(&[]))?;
    if again["validity"] == "inactive" || again["state"] == "resolved" {
        if again["state"] == "open" { resolve(k, data)?; }
        return contained(k, data, out);
    }
    let c = security(k);
    k.slack("Escalate", &c, &format!(":rotating_light: Deadline passed: {}. Not confirmed revoked after {} minutes. Owner: {}.", text(&out["summary"]), out["deadlineMinutes"], text(&out["owner"])))?;
    k.sql_write("Record escalation", ESCALATED, &[json!(key_of(data))])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
