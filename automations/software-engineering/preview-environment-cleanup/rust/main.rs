//! Preview environment cleanup: warn, sleep and, with approval, delete stale Kubernetes previews. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const COLUMNS: [&str; 5] = ["at", "kind", "namespace", "prNumber", "detail"];
const GH: &str = "bearer:GITHUB_TOKEN";
const K8S: &str = "bearer:KUBE_TOKEN";
const NEON: &str = "bearer:NEON_API_KEY";

#[derive(Deserialize)]
struct Input { now: String, settings: Settings, environments: Vec<Env>, branches: Vec<Branch> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { grace_hours: f64, idle_days: f64, notice_hours: f64, max_deletes: usize, namespace_prefix: String, branch_prefix: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Env { namespace: String, phase: String, pr_number: Option<u64>, protected: bool, keep_until: Option<String>, deployed_at: String, pr: Option<Pr>, warned_at: Option<String>, deployments: Vec<Deployment> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pr { state: String, merged: bool, closed_at: Option<String> }
#[derive(Deserialize)]
struct Deployment { name: String, replicas: u64 }
#[derive(Deserialize)]
struct Branch { id: String, name: String, default: bool, protected: bool }

enum Verdict<'a> { Keep, Review(String), Delete(String, String), Warn(i64), Sleep(i64, Vec<&'a Deployment>) }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn cluster(k: &Kit) -> String { k.setting("CLUSTER_URL", "https://k8s.example.com") }
fn github(k: &Kit) -> String { format!("https://api.github.com/repos/{}", k.setting("GITHUB_REPO", "acme/shop")) }
fn neon(k: &Kit) -> String { format!("https://console.neon.tech/api/v2/projects/{}/branches", k.setting("NEON_PROJECT_ID", "prj-example")) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let mut settings = json!({});
    for (name, env, default) in [("graceHours", "GRACE_HOURS", 4), ("idleDays", "IDLE_DAYS", 5), ("noticeHours", "NOTICE_HOURS", 24), ("maxDeletes", "MAX_DELETES", 20)] {
        settings[name] = k.setting_json(env, json!(default))?;
    }
    let prefix = k.setting("NAMESPACE_PREFIX", "preview-pr-");
    settings["namespacePrefix"] = json!(prefix);
    settings["branchPrefix"] = json!(k.setting("BRANCH_PREFIX", "preview/pr-"));

    let selector = [("labelSelector", "preview=true")];
    let url = cluster(k) + "/api/v1/namespaces";
    let namespaces = k.fetch("List preview namespaces", "GET", &url, Req { query: &selector, auth: Some(K8S), ..Default::default() })?;
    let url = cluster(k) + "/apis/apps/v1/deployments";
    let deployments = k.fetch("List preview deployments", "GET", &url, Req { query: &selector, auth: Some(K8S), ..Default::default() })?;
    let url = neon(k);
    let branches = k.fetch("List database branches", "GET", &url, Req { auth: Some(NEON), ..Default::default() })?;
    let id = sheet(k);
    let log = k.sheet_rows("Read event log", &id, "Events")?;

    let mut environments = vec![];
    for (i, ns) in list(&namespaces["items"]).iter().enumerate() {
        let meta = &ns["metadata"];
        let (name, notes) = (text(&meta["name"]), &meta["annotations"]);
        let written = notes["preview/pr"].as_str().unwrap_or_else(|| name.get(prefix.len()..).unwrap_or(""));
        let number: Option<u64> = if written.bytes().all(|b| b.is_ascii_digit()) { written.parse().ok() } else { None };
        let url = format!("{}/pulls/{}", github(k), number.unwrap_or(0));
        let pr = k.fetch("Fetch pull request", "GET", &url, Req { auth: Some(GH), item: Some(i), soft: true, ..Default::default() })?;
        let warned = list(&log).iter().filter(|r| r["kind"] == "warned" && r["namespace"] == name).map(|r| text(&r["at"])).max();
        let readable = number.is_some() && pr["error"].is_null() && !text(&pr["state"]).is_empty();
        let own: Vec<Value> = list(&deployments["items"]).iter().filter(|d| d["metadata"]["namespace"] == name)
            .map(|d| json!({ "name": d["metadata"]["name"], "replicas": d["spec"]["replicas"].as_u64().unwrap_or(0) })).collect();
        environments.push(json!({
            "namespace": name, "phase": ns["status"]["phase"], "prNumber": number,
            "protected": meta["labels"]["preview/protected"] == "true", "keepUntil": notes["preview/keep-until"],
            "deployedAt": if notes["preview/last-deployed"].is_null() { &meta["creationTimestamp"] } else { &notes["preview/last-deployed"] },
            "pr": if readable { json!({ "state": pr["state"], "merged": pr["merged"] == true, "closedAt": pr["closed_at"] }) } else { Value::Null },
            "warnedAt": warned, "deployments": own,
        }));
    }
    let branches: Vec<Value> = list(&branches["branches"]).iter()
        .map(|b| json!({ "id": b["id"], "name": b["name"], "default": b["default"] == true, "protected": b["protected"] == true })).collect();
    Ok(json!({ "now": k.now(), "settings": settings, "environments": environments, "branches": branches }))
}

// Decide

fn hours_since(now: &str, then: &str) -> Result<f64> {
    Ok((DateTime::parse_from_rfc3339(now)? - DateTime::parse_from_rfc3339(then)?).num_milliseconds() as f64 / 3_600_000.0)
}

fn is_date(s: &str) -> bool { s.len() == 10 && s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }) }

/// One verdict per namespace. Anything that cannot be proved goes to a person, never to deletion.
fn judge<'a>(env: &'a Env, settings: &Settings, now: &str) -> Result<Verdict<'a>> {
    if env.protected || !env.namespace.starts_with(&settings.namespace_prefix) { return Ok(Verdict::Keep); }
    if env.phase == "Terminating" { return Ok(Verdict::Review("stuck in Terminating, check its finalizers".into())); }
    let Some(number) = env.pr_number else { return Ok(Verdict::Review("no pull request number".into())) };
    let Some(pr) = &env.pr else { return Ok(Verdict::Review(format!("pull request #{number} could not be read"))) };
    if let Some(until) = &env.keep_until {
        if !is_date(until) { return Ok(Verdict::Review(format!("keep-until \"{until}\" is not a date (YYYY-MM-DD)"))); }
        if until.as_str() >= &now[..10] { return Ok(Verdict::Keep); }
    }
    if pr.state == "closed" {
        let closed = pr.closed_at.as_deref().ok_or("closed pull request without a date")?;
        let hours = hours_since(now, closed)?.floor();
        if hours < settings.grace_hours { return Ok(Verdict::Keep); }
        let how = if pr.merged { "merged" } else { "closed" };
        return Ok(Verdict::Delete(format!("#{number} {how} {hours} hours ago"), closed.into()));
    }
    let idle = (hours_since(now, &env.deployed_at)? / 24.0).floor();
    if idle < settings.idle_days { return Ok(Verdict::Keep); }
    let running: Vec<&Deployment> = env.deployments.iter().filter(|d| d.replicas > 0).collect();
    if running.is_empty() { return Ok(Verdict::Keep); }
    // A warning only counts if it was sent after the latest deployment.
    let warned = match &env.warned_at { Some(at) if hours_since(at, &env.deployed_at)? >= 0.0 => at, _ => return Ok(Verdict::Warn(idle as i64)) };
    if hours_since(now, warned)? < settings.notice_hours { return Ok(Verdict::Keep); }
    Ok(Verdict::Sleep(idle as i64, running))
}

fn run(data: Value) -> Result<Value> {
    let Input { now, settings, environments, branches } = serde_json::from_value(data)?;
    let (mut deletions, mut warnings, mut sleeps, mut review, mut kept) = (vec![], vec![], vec![], vec![], 0);
    let ours: Vec<&Branch> = branches.iter().filter(|b| b.name.starts_with(&settings.branch_prefix) && !b.default && !b.protected).collect();
    for env in &environments {
        let (ns, number) = (&env.namespace, env.pr_number);
        match judge(env, &settings, &now)? {
            Verdict::Keep => kept += 1,
            Verdict::Review(reason) => review.push((ns.clone(), reason)),
            Verdict::Delete(reason, closed) => {
                let name = format!("{}{}", settings.branch_prefix, number.unwrap_or(0));
                let branch = ours.iter().find(|b| b.name == name);
                let value = json!({ "namespace": ns, "prNumber": number, "reason": reason, "closedAt": closed, "branchId": branch.map(|b| &b.id), "branchName": branch.map(|b| &b.name) });
                deletions.push((closed, ns.clone(), value));
            }
            Verdict::Warn(idle) => warnings.push(json!({ "namespace": ns, "prNumber": number, "idleDays": idle, "comment": format!(
                "The preview environment `{ns}` has not been deployed for {idle} days. It will be scaled to zero in {} hours. Push a commit, or set the namespace annotation preview/keep-until to a date, to keep it running.", settings.notice_hours) })),
            Verdict::Sleep(idle, running) => sleeps.extend(running.iter().map(|d| json!({ "namespace": ns, "prNumber": number, "deployment": d.name, "replicas": d.replicas, "idleDays": idle }))),
        }
    }
    for b in &ours {
        let number = &b.name[settings.branch_prefix.len()..];
        if !environments.iter().any(|e| e.pr_number.is_some_and(|n| n.to_string() == number)) { review.push((b.name.clone(), "database branch has no namespace".into())); }
    }
    deletions.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let deferred = deletions.len().saturating_sub(settings.max_deletes);
    let chosen: Vec<Value> = deletions.into_iter().take(settings.max_deletes).map(|d| d.2).collect();
    let lines: Vec<String> = chosen.iter().map(|d| {
        let extra = d["branchName"].as_str().map(|b| format!(", with database branch {b}")).unwrap_or_default();
        format!("- {}: {}{extra}", text(&d["namespace"]), text(&d["reason"]))
    }).collect();
    let listed: Vec<String> = review.iter().map(|(name, reason)| format!("- {name}: {reason}")).collect();
    let summary = format!("{} preview(s): {} to delete, {} to warn, {} deployment(s) to scale down, {} to check, {kept} kept, {deferred} deferred.",
        environments.len(), chosen.len(), warnings.len(), sleeps.len(), review.len());
    Ok(json!({
        "approvalMessage": if chosen.is_empty() { String::new() } else { format!("Delete {} preview environment(s)? This cannot be undone.\n{}", chosen.len(), lines.join("\n")) },
        "reviewMessage": if review.is_empty() { String::new() } else { format!("Preview environments that need a person:\n{}", listed.join("\n")) },
        "review": review.iter().map(|(name, reason)| json!({ "name": name, "reason": reason })).collect::<Vec<_>>(),
        "deletions": chosen, "deferred": deferred, "warnings": warnings, "sleeps": sleeps, "kept": kept, "summary": summary,
    }))
}

// Act

fn record(k: &mut Kit, step: &str, rows: &[Value]) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "Events", &COLUMNS, rows)?;
    Ok(())
}

fn comment(k: &mut Kit, step: &str, number: &Value, body: &str) -> Result<()> {
    let url = format!("{}/issues/{number}/comments", github(k));
    k.send(step, "POST", &url, Req { body: Some(json!({ "body": body })), auth: Some(GH), ..Default::default() })?;
    Ok(())
}

fn delete(k: &mut Kit, at: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#dev-platform");
    let chosen = list(&out["deletions"]);
    if !k.approval("Approve deletion", &channel, text(&out["approvalMessage"]))? {
        let names = chosen.iter().map(|d| text(&d["namespace"])).collect::<Vec<_>>().join(", ");
        return record(k, "Log declined deletion", &[json!({ "at": at, "kind": "declined", "detail": names })]);
    }
    let mut closed = vec![];
    for (i, d) in chosen.iter().enumerate() {
        let url = format!("{}/pulls/{}", github(k), d["prNumber"]);
        let pr = k.fetch("Recheck pull request", "GET", &url, Req { auth: Some(GH), item: Some(i), soft: true, ..Default::default() })?;
        if pr["state"] == "closed" { closed.push(d); }
    }
    for d in &closed {
        let url = format!("{}/api/v1/namespaces/{}", cluster(k), text(&d["namespace"]));
        k.send("Delete namespace", "DELETE", &url, Req { auth: Some(K8S), ..Default::default() })?;
    }
    for d in &closed {
        if let Some(branch) = d["branchId"].as_str() {
            let url = format!("{}/{branch}", neon(k));
            k.send("Delete database branch", "DELETE", &url, Req { auth: Some(NEON), ..Default::default() })?;
        }
    }
    for d in &closed {
        comment(k, "Tell the pull request", &d["prNumber"], &format!("The preview environment `{}` was removed: {}.", text(&d["namespace"]), text(&d["reason"])))?;
    }
    let rows: Vec<Value> = closed.iter().map(|d| json!({ "at": at, "kind": "deleted", "namespace": d["namespace"], "prNumber": d["prNumber"], "detail": d["reason"] })).collect();
    record(k, "Log deletion", &rows)
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let at = &data["now"];
    record(k, "Log run", &[json!({ "at": at, "kind": "run", "detail": out["summary"] })])?;
    if !list(&out["review"]).is_empty() {
        let channel = k.setting("SLACK_CHANNEL", "#dev-platform");
        k.slack("Report for a person", &channel, text(&out["reviewMessage"]))?;
    }
    for w in list(&out["warnings"]) { comment(k, "Warn on the pull request", &w["prNumber"], text(&w["comment"]))?; }
    let rows: Vec<Value> = list(&out["warnings"]).iter()
        .map(|w| json!({ "at": at, "kind": "warned", "namespace": w["namespace"], "prNumber": w["prNumber"], "detail": format!("Idle {} days", w["idleDays"]) })).collect();
    record(k, "Record warning", &rows)?;
    for s in list(&out["sleeps"]) {
        let url = format!("{}/apis/apps/v1/namespaces/{}/deployments/{}/scale", cluster(k), text(&s["namespace"]), text(&s["deployment"]));
        let headers = [("content-type", "application/merge-patch+json")];
        k.send("Scale to zero", "PATCH", &url, Req { headers: &headers, body: Some(json!({ "spec": { "replicas": 0 } })), auth: Some(K8S), ..Default::default() })?;
    }
    let rows: Vec<Value> = list(&out["sleeps"]).iter()
        .map(|s| json!({ "at": at, "kind": "slept", "namespace": s["namespace"], "prNumber": s["prNumber"], "detail": format!("{} had {} replica(s)", text(&s["deployment"]), s["replicas"]) })).collect();
    record(k, "Record scale down", &rows)?;
    if !list(&out["deletions"]).is_empty() { delete(k, at, out)?; } // last, because a live run stops here until someone decides
    Ok(())
}

adesk::automation!(build_input, run, act);
