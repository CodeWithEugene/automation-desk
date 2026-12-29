//! Public Cloud Storage bucket detector. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const API: &str = "https://storage.googleapis.com/storage/v1/b";
const AUTH: &str = "bearer:GOOGLE_ACCESS_TOKEN";
const OPEN: &str = "SELECT coalesce(json_agg(json_build_object('bucket', bucket, 'severity', severity, 'lastAlerted', to_char(last_alerted AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'))), '[]'::json) AS open FROM bucket_findings";
const SAVE: &str = "INSERT INTO bucket_findings (bucket, severity, first_seen, last_alerted) SELECT bucket, severity, $2::timestamptz, \"lastAlerted\"::timestamptz FROM jsonb_to_recordset($1::jsonb) AS x(bucket text, severity text, \"lastAlerted\" text) ON CONFLICT (bucket) DO UPDATE SET severity = excluded.severity, last_alerted = excluded.last_alerted RETURNING bucket";
const FORGET: &str = "DELETE FROM bucket_findings WHERE bucket IN (SELECT jsonb_array_elements_text($1::jsonb)) RETURNING bucket";
const PUBLIC: [&str; 2] = ["allUsers", "allAuthenticatedUsers"];
const WRITE_ROLES: [&str; 7] = ["roles/storage.admin", "roles/storage.objectAdmin", "roles/storage.objectCreator", "roles/storage.objectUser", "roles/storage.legacyBucketWriter", "roles/storage.legacyBucketOwner", "roles/storage.legacyObjectOwner"];
const EXTENSIONS: [&str; 9] = [".sql", ".bak", ".dump", ".env", ".pem", ".key", ".p12", ".pfx", ".tfstate"];
const WORDS: [&str; 5] = ["backup", "credential", "secret", "passport", "payroll"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, buckets: Vec<Bucket>, failed_projects: Vec<String>, exceptions: Vec<Exception>, open: Vec<Open> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket { name: String, project: String, owner: String, pap: String, uniform: bool, website: bool, acl: Vec<Acl>, default_acl: Vec<Acl>, iam: Option<Vec<Binding>>, objects: Option<Vec<String>>, anonymous: bool }
#[derive(Deserialize)]
struct Acl { entity: String, role: String }
#[derive(Deserialize)]
struct Binding { role: String, members: Vec<String> }
#[derive(Deserialize)]
struct Exception { bucket: String, expires: String, reason: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Open { bucket: String, severity: String, last_alerted: String }

struct Grant { who: String, via: String, write: bool }

fn rows(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }

// Collect

fn acl(v: &Value) -> Vec<Value> { rows(v).map(|a| json!({ "entity": a["entity"], "role": a["role"] })).collect() }

fn build_input(k: &mut Kit) -> Result<Value> {
    let projects = k.setting_json("PROJECTS", json!(["example-prod", "example-data"]))?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let exceptions = k.sheet_rows("Read exceptions", &sheet, "Exceptions")?;
    let opened = k.sql_rows("Read open findings", OPEN, &[])?;
    let now = k.now();
    let (mut buckets, mut failed): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
    for (i, project) in rows(&projects).enumerate() {
        let query = [("project", project.as_str().ok_or("project names must be text")?), ("projection", "full"), ("maxResults", "1000")];
        let page = k.fetch("List buckets", "GET", API, Req { query: &query, auth: Some(AUTH), item: Some(i), soft: true, ..Default::default() })?;
        if page.get("error").is_some() { failed.push(project.clone()); }
        for b in rows(&page["items"]) {
            let cfg = &b["iamConfiguration"];
            buckets.push(json!({ "name": b["name"], "project": project, "owner": b["labels"]["owner"].as_str().unwrap_or(""), "pap": cfg["publicAccessPrevention"].as_str().unwrap_or("inherited"),
                "uniform": cfg["uniformBucketLevelAccess"]["enabled"] == true, "website": b.get("website").is_some_and(|w| !w.is_null()), "acl": acl(&b["acl"]), "defaultAcl": acl(&b["defaultObjectAcl"]) }));
        }
    }
    if buckets.is_empty() { k.stop("No buckets listed"); }
    for (i, b) in buckets.iter_mut().enumerate() {
        let name = b["name"].as_str().unwrap_or_default().to_string();
        let iam = k.fetch("Read IAM policy", "GET", &format!("{API}/{name}/iam"), Req { auth: Some(AUTH), item: Some(i), soft: true, ..Default::default() })?;
        let names = k.fetch("Sample object names", "GET", &format!("{API}/{name}/o?maxResults=200&fields=items(name)"), Req { auth: Some(AUTH), item: Some(i), soft: true, ..Default::default() })?;
        let anon = k.fetch("Try it anonymously", "GET", &format!("{API}/{name}/o?maxResults=1&fields=items(name)"), Req { item: Some(i), soft: true, ..Default::default() })?;
        b["iam"] = if iam.get("error").is_some() { Value::Null } else { rows(&iam["bindings"]).map(|x| json!({ "role": x["role"], "members": x["members"].as_array().cloned().unwrap_or_default() })).collect() };
        b["objects"] = if names.get("error").is_some() { Value::Null } else { rows(&names["items"]).map(|o| o["name"].clone()).collect() };
        b["anonymous"] = json!(anon.get("error").is_none());
    }
    let exceptions: Vec<Value> = rows(&exceptions).filter(|e| e["bucket"].as_str().is_some_and(|s| !s.is_empty()))
        .map(|e| json!({ "bucket": e["bucket"], "expires": e["expires"].as_str().unwrap_or(""), "reason": e["reason"].as_str().unwrap_or("") })).collect();
    let open = opened[0]["open"].as_array().cloned().unwrap_or_default();
    Ok(json!({ "now": now, "failedProjects": failed, "buckets": buckets, "exceptions": exceptions, "open": open }))
}

// Decide

fn sensitive(name: &str) -> bool {
    let n = name.to_lowercase();
    let n = n.strip_suffix(".gz").or_else(|| n.strip_suffix(".zip")).unwrap_or(&n);
    EXTENSIONS.iter().any(|e| n.ends_with(e)) || WORDS.iter().any(|w| n.contains(w))
}

/// Who outside the organisation can do what. IAM always counts; ACLs only without uniform access.
fn grants(b: &Bucket, iam: &[Binding]) -> Vec<Grant> {
    let mut out = vec![];
    for x in iam {
        for m in x.members.iter().filter(|m| PUBLIC.contains(&m.as_str())) { out.push(Grant { who: m.clone(), via: x.role.clone(), write: WRITE_ROLES.contains(&x.role.as_str()) }); }
    }
    if !b.uniform {
        for a in b.acl.iter().filter(|a| PUBLIC.contains(&a.entity.as_str())) { out.push(Grant { who: a.entity.clone(), via: format!("bucket ACL {}", a.role), write: a.role != "READER" }); }
        for a in b.default_acl.iter().filter(|a| PUBLIC.contains(&a.entity.as_str())) { out.push(Grant { who: a.entity.clone(), via: format!("default object ACL {}", a.role), write: false }); }
    }
    out
}

fn rank(severity: &str) -> u8 { match severity { "medium" => 1, "high" => 2, "critical" => 3, _ => 0 } }
fn seconds(v: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(v)?.timestamp()) }
fn entry(action: &str, bucket: &str, title: &str, detail: &str, question: &str) -> Value { json!({ "action": action, "bucket": bucket, "title": title, "detail": detail, "question": question }) }

fn run(value: Value) -> Result<Value> {
    let Input { now, buckets, failed_projects, exceptions, open } = serde_json::from_value(value)?;
    let (mut actions, mut state): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
    let (mut closed, mut unread): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let (mut allowed, mut latent, mut quiet) = (0, 0, 0);
    let today = now.get(..10).ok_or("bad now")?;
    for b in &buckets {
        let Some(iam) = &b.iam else { unread.push(b.name.clone()); continue };
        let found = grants(b, iam);
        let before = open.iter().find(|o| o.bucket == b.name);
        let exception = exceptions.iter().find(|e| e.bucket == b.name);
        let exposed = !found.is_empty() && b.pap != "enforced";
        if !found.is_empty() && !exposed { latent += 1; }
        let files: Vec<&str> = b.objects.iter().flatten().map(String::as_str).filter(|o| sensitive(o)).collect();
        let mut severity = None;
        if exposed {
            if found.iter().any(|g| g.write) || !files.is_empty() { severity = Some("critical"); }
            else if exception.is_some_and(|e| e.expires.as_str() >= today) { allowed += 1; }
            else { severity = Some(if exception.is_some() { "medium" } else { "high" }); }
        }
        let Some(severity) = severity else {
            if before.is_some() { closed.push(b.name.clone()); actions.push(entry("resolved", &b.name, &format!("{} is no longer an open finding", b.name), "", "")); }
            continue;
        };
        let worse = before.is_none_or(|o| rank(severity) > rank(&o.severity));
        let due = match before { Some(o) if !worse => seconds(&now)? - seconds(&o.last_alerted)? >= 86400, _ => true };
        let last = match before { Some(o) if !due => o.last_alerted.as_str(), _ => now.as_str() };
        state.push(json!({ "bucket": b.name, "severity": severity, "lastAlerted": last }));
        if !due { quiet += 1; continue; }
        let title = format!("{}: gs://{} is public ({}, owner {})", severity.to_uppercase(), b.name, b.project, if b.owner.is_empty() { "unlabelled" } else { &b.owner });
        let mut lines = vec![title.clone(), format!("Grants: {}", found.iter().map(|g| format!("{} via {}", g.who, g.via)).collect::<Vec<_>>().join("; "))];
        lines.push(if files.is_empty() { "No sensitive names in the first 200 objects".into() } else { format!("Sensitive names: {}", files.iter().take(5).copied().collect::<Vec<_>>().join(", ")) });
        if b.objects.is_none() { lines.push("Object names could not be read".into()); }
        lines.push(if b.anonymous { "Confirmed: listing works without a credential" } else { "Anonymous listing was refused; single objects may still be readable" }.into());
        if b.website { lines.push("The bucket is set up as a website".into()); }
        if let (true, Some(e)) = (severity == "medium", exception) { lines.push(format!("The exception expired on {}: {}", e.expires, e.reason)); }
        let detail = lines.join("\n");
        let action = if severity == "critical" { "lock" } else if worse { "ticket" } else { "remind" };
        let question = if action == "lock" { format!("{detail}\n\nEnforce public access prevention on this bucket now?") } else { String::new() };
        actions.push(entry(action, &b.name, &title, &detail, &question));
    }
    if failed_projects.is_empty() {
        for o in open.iter().filter(|o| !buckets.iter().any(|b| b.name == o.bucket)) {
            closed.push(o.bucket.clone());
            actions.push(entry("resolved", &o.bucket, &format!("{} no longer exists; finding closed", o.bucket), "", ""));
        }
    }
    let count = |a: &str| actions.iter().filter(|x| x["action"] == a).count();
    let mut lines = vec![];
    if !actions.is_empty() || !unread.is_empty() || !failed_projects.is_empty() {
        lines.push(format!("Bucket check of {}: {} critical, {} new, {} reminders, {} closed, {allowed} allowed by exception, {latent} blocked by prevention, {quiet} already reported.",
            buckets.len(), count("lock"), count("ticket"), count("remind"), count("resolved")));
    }
    if !unread.is_empty() { lines.push(format!(":warning: IAM policy unreadable, not judged: {}", unread.join(", "))); }
    if !failed_projects.is_empty() { lines.push(format!(":warning: Projects not listed: {}", failed_projects.join(", "))); }
    Ok(json!({ "actions": actions, "state": state, "closed": closed, "summary": lines.join("\n") }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("CHANNEL", "#cloud-security");
    if let Some(summary) = out["summary"].as_str().filter(|s| !s.is_empty()) { k.slack("Post summary", &channel, summary)?; }
    for a in rows(&out["actions"]) {
        let s = |key: &str| a[key].as_str().unwrap_or_default();
        let bucket = s("bucket");
        match s("action") {
            "lock" => {
                if k.approval("Ask to block public access", &channel, s("question"))? {
                    let body = json!({ "iamConfiguration": { "publicAccessPrevention": "enforced" } });
                    let done = k.send("Enforce public access prevention", "PATCH", &format!("{API}/{bucket}"), Req { body: Some(body), auth: Some(AUTH), ..Default::default() })?;
                    let note = if done["iamConfiguration"]["publicAccessPrevention"] == "enforced" { format!("Public access is now prevented on {bucket}. Review who downloaded from it.") }
                        else { format!(":warning: {bucket} did not report enforced. Check it by hand.") };
                    k.slack("Confirm blocked", &channel, &note)?;
                } else {
                    k.slack("Warn still exposed", &channel, &format!(":rotating_light: {bucket} is still public. Nobody approved the block."))?;
                }
            }
            "ticket" => {
                let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
                let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": s("title"), "description": s("detail") } });
                k.send("Open exposure ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
                k.slack("Tell channel about ticket", &channel, &format!("Ticket opened: {}", s("title")))?;
            }
            "remind" => { k.slack("Remind owner", &channel, &format!("Still open: {}", s("title")))?; }
            _ => { k.slack("Report closed finding", &channel, s("title"))?; }
        }
    }
    // Key order matches JavaScript so that the stored text is the same.
    let state: Vec<String> = rows(&out["state"]).map(|r| format!("{{\"bucket\":{},\"severity\":{},\"lastAlerted\":{}}}", r["bucket"], r["severity"], r["lastAlerted"])).collect();
    k.sql_write("Save open findings", SAVE, &[json!(format!("[{}]", state.join(","))), input["now"].clone()])?;
    k.sql_write("Forget closed findings", FORGET, &[json!(out["closed"].to_string())])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
