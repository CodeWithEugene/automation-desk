//! Gate dependency update pull requests by risk. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

const LOG_COLUMNS: [&str; 6] = ["loggedAt", "repo", "prNumber", "sha", "outcome", "detail"];
const SECTIONS: [&str; 4] = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];
const AUTH: Option<&str> = Some("bearer:GITHUB_TOKEN");

#[derive(Deserialize)]
struct Input { now: String, pr: Pr, packages: Vec<Package>, checks: Vec<Check>, policy: HashMap<String, String>, settings: Settings }
#[derive(Deserialize)]
struct Pr { url: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Package { name: String, dev: bool, from_spec: Option<String>, to_spec: String, old: Option<Facts>, new: Option<Facts>, vulns_from: Vec<String>, vulns_to: Vec<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Facts { install_script: bool, publisher: String, provenance: bool, published_at: Option<String>, deprecated: Option<bool> }
#[derive(Deserialize)]
struct Check { name: String, status: String, conclusion: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_age_days: i64 }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn list(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }

fn log_row(k: &mut Kit, step: &str, now: &Value, pr: &Value, outcome: &str, detail: &str) -> Result<()> {
    let id = sheet(k);
    let row = json!({ "loggedAt": now, "repo": pr["repo"], "prNumber": pr["number"], "sha": pr["sha"], "outcome": outcome, "detail": detail });
    k.sheet_append(step, &id, "Decisions", &LOG_COLUMNS, &[row])?;
    Ok(())
}

// Collect

/// A line such as `+    "lodash": "^4.17.21",` as (sign, name, spec).
fn version_line(line: &str) -> Option<(char, &str, &str)> {
    let sign = line.chars().next().filter(|c| *c == '+' || *c == '-')?;
    let rest = line[1..].trim().trim_end_matches(',').strip_prefix('"')?;
    let (name, rest) = rest.split_once('"')?;
    let spec = rest.strip_prefix(':')?.trim_start().strip_prefix('"')?.strip_suffix('"')?;
    (!name.is_empty() && !spec.contains('"')).then_some((sign, name, spec))
}

/// Names whose version line changed in package.json, with the old and new spec.
fn changed_packages(files: &Value, manifest: &Value) -> Vec<Value> {
    let (mut old, mut new) = (BTreeMap::new(), BTreeMap::new());
    for f in list(files).filter(|f| f["filename"] == "package.json") {
        for (sign, name, spec) in f["patch"].as_str().unwrap_or("").split('\n').filter_map(version_line) {
            if sign == '-' { old.insert(name, spec); } else { new.insert(name, spec); }
        }
    }
    new.iter().filter_map(|(name, spec)| {
        let section = SECTIONS.iter().find(|s| manifest[**s].get(*name).is_some())?;
        (old.get(name) != Some(spec)).then(|| json!({ "name": name, "dev": *section == "devDependencies", "fromSpec": old.get(name), "toSpec": spec }))
    }).collect()
}

fn plain(spec: &Value) -> &str { spec.as_str().unwrap_or("").trim_start_matches(['^', '~', '>', '=', 'v', ' ']) }

fn facts(doc: &Value, spec: &Value, published: bool) -> Value {
    let v = &doc["versions"][plain(spec)];
    if v.is_null() { return Value::Null; }
    let scripts = ["preinstall", "install", "postinstall"].iter().any(|s| !v["scripts"][*s].is_null());
    let mut out = json!({ "installScript": scripts,
        "publisher": v["_npmUser"]["name"].as_str().unwrap_or(""), "provenance": !v["dist"]["attestations"].is_null() });
    if published {
        out["publishedAt"] = doc["time"][plain(spec)].clone();
        out["deprecated"] = json!(!v["deprecated"].is_null() && v["deprecated"] != false && v["deprecated"] != "");
    }
    out
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let event = k.event("Dependency PR event")?;
    let now = json!(k.now());
    let (p, name) = (&event["pull_request"], event["repository"]["full_name"].as_str().ok_or("no repository")?);
    let pr = json!({ "repo": name, "number": p["number"], "sha": p["head"]["sha"], "url": p["html_url"] });
    let bots = k.setting_json("BOTS", json!(["renovate[bot]", "dependabot[bot]"]))?;
    if !list(&bots).any(|b| *b == p["user"]["login"]) {
        log_row(k, "Log other author", &now, &pr, "ignored", "not a dependency bot")?;
        k.stop("Not a dependency bot");
    }
    let id = sheet(k);
    let seen = k.sheet_rows("Read past decisions", &id, "Decisions")?;
    if list(&seen).any(|r| r["sha"] == pr["sha"] && r["outcome"] != "wait") { k.stop("This commit was already judged"); }
    let base = format!("https://api.github.com/repos/{name}");
    let sha = pr["sha"].as_str().ok_or("no sha")?.to_string();
    let get = || Req { auth: AUTH, ..Default::default() };
    let files = k.fetch("Fetch changed files", "GET", &format!("{base}/pulls/{}/files?per_page=100", pr["number"]), get())?;
    let text = k.fetch("Fetch package.json", "GET", &format!("{base}/contents/package.json?ref={sha}"), Req { headers: &[("accept", "application/vnd.github.raw+json")], ..get() })?;
    let manifest = match text["data"].as_str() { Some(s) => serde_json::from_str(s)?, None => text };
    let changes = changed_packages(&files, &manifest);
    if changes.is_empty() {
        k.send("Ask for a human look", "POST", &format!("{base}/issues/{}/labels", pr["number"]), Req { body: Some(json!({ "labels": ["deps:review"] })), ..get() })?;
        log_row(k, "Log unreadable change", &now, &pr, "review", "no package.json change")?;
        k.stop("No package.json dependency change");
    }
    let mut docs = vec![];
    for (i, c) in changes.iter().enumerate() {
        let url = format!("https://registry.npmjs.org/{}", encode(c["name"].as_str().unwrap_or("")));
        docs.push(k.fetch("Fetch registry record", "GET", &url, Req { item: Some(i), ..Default::default() })?);
    }
    let queries: Vec<Value> = changes.iter().flat_map(|c| ["fromSpec", "toSpec"].map(|side| json!({ "package": { "name": c["name"], "ecosystem": "npm" }, "version": plain(&c[side]) }))).collect();
    let osv = k.fetch("Query OSV", "POST", "https://api.osv.dev/v1/querybatch", Req { body: Some(json!({ "queries": queries })), ..Default::default() })?;
    let ids: Vec<Vec<Value>> = list(&osv["results"]).map(|r| list(&r["vulns"]).map(|v| v["id"].clone()).collect()).collect();
    let checks = k.fetch("Fetch check runs", "GET", &format!("{base}/commits/{sha}/check-runs?per_page=100"), get())?;
    let policy = k.sheet_rows("Read package policy", &id, "Policy")?;
    let packages: Vec<Value> = changes.iter().enumerate().map(|(i, c)| {
        let mut c = c.clone();
        c["old"] = facts(&docs[i], &c["fromSpec"], false);
        c["new"] = facts(&docs[i], &c["toSpec"], true);
        c["vulnsFrom"] = if c["fromSpec"].is_null() { json!([]) } else { json!(ids.get(2 * i)) };
        c["vulnsTo"] = json!(ids.get(2 * i + 1));
        c
    }).collect();
    Ok(json!({ "now": now, "pr": pr, "packages": packages,
        "checks": list(&checks["check_runs"]).map(|c| json!({ "name": c["name"], "status": c["status"], "conclusion": c["conclusion"] })).collect::<Vec<_>>(),
        "policy": list(&policy).map(|r| (r["package"].as_str().unwrap_or("").to_string(), r["rule"].clone())).collect::<adesk::Map<_, _>>(),
        "settings": { "minAgeDays": k.setting_json("MIN_AGE_DAYS", json!(3))? } }))
}

// Decide

/// (numbers, is pre-release), or None for anything that is not a plain version.
fn version(spec: &str) -> Option<([u64; 3], bool)> {
    let s = spec.trim_start_matches(['^', '~', '>', '=', 'v', ' ']);
    let (core, pre) = match s.split_once('-') { Some((a, b)) => (a, Some(b)), None => (s, None) };
    if pre.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')) { return None; }
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) { return None; }
    Some(([parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?], pre.is_some()))
}

fn bump_of(old: [u64; 3], new: [u64; 3]) -> &'static str {
    let Some(i) = (0..3).find(|&x| old[x] != new[x]) else { return "patch" };
    if new[i] < old[i] { return "downgrade"; }
    // Before 1.0.0 the minor number carries breaking changes.
    if i == 1 && old[0] == 0 { return "major"; }
    ["major", "minor", "patch"][i]
}

fn age_days(start: &str, end: &str) -> Result<i64> {
    Ok((DateTime::parse_from_rfc3339(end)?.timestamp() - DateTime::parse_from_rfc3339(start)?.timestamp()).div_euclid(86400))
}

struct Judged { name: String, from: String, to: String, dev: bool, bump: &'static str, fixes: Vec<String>, grade: &'static str, reasons: Vec<String> }

fn judge(p: &Package, rule: &str, now: &str, min_age: i64) -> Result<Judged> {
    let (mut block, mut review): (Vec<String>, Vec<String>) = Default::default();
    let from = p.from_spec.as_deref().unwrap_or("");
    let (old, new) = (version(from), version(&p.to_spec));
    let bump = if from.is_empty() { "new" } else { match (old, new) { (Some(a), Some(b)) => bump_of(a.0, b.0), _ => "unknown" } };
    let fixes: Vec<String> = p.vulns_from.iter().filter(|v| !p.vulns_to.contains(v)).cloned().collect();
    if rule == "hold" { block.push("is on the hold list".into()); }
    if !p.vulns_to.is_empty() { block.push(format!("target version has known vulnerabilities: {}", p.vulns_to.join(", "))); }
    if p.new.as_ref().is_some_and(|f| f.deprecated == Some(true)) { block.push("target version is deprecated".into()); }
    if p.new.as_ref().is_some_and(|f| f.install_script) && p.old.as_ref().is_some_and(|f| !f.install_script) { block.push("adds an install script that the current version does not have".into()); }

    if bump == "new" { review.push("is a new dependency".into()); }
    if bump == "unknown" { review.push(format!("version \"{}\" cannot be compared", p.to_spec)); }
    if bump == "major" || bump == "downgrade" { review.push(format!("is a {bump}{}", if bump == "major" { " change" } else { "" })); }
    if bump == "minor" && !p.dev && rule != "trusted" { review.push("is a minor change to a runtime dependency".into()); }
    if new.is_some_and(|n| n.1) { review.push("target is a pre-release".into()); }
    match &p.new {
        None => review.push("target version was not found in the registry".into()),
        Some(f) => {
            let age = age_days(f.published_at.as_deref().unwrap_or(""), now)?;
            // A security fix should not wait out the cooling period.
            if age < min_age && fixes.is_empty() { review.push(format!("was published {age} days ago, under the {min_age} day wait")); }
            if let Some(o) = &p.old {
                if o.publisher != f.publisher { review.push(format!("was published by {}, not {} as before", f.publisher, o.publisher)); }
                if o.provenance && !f.provenance { review.push("no longer has build provenance".into()); }
            }
        }
    }
    let grade = if !block.is_empty() { "block" } else if !review.is_empty() { "review" } else { "approve" };
    block.append(&mut review);
    Ok(Judged { name: p.name.clone(), from: from.into(), to: p.to_spec.clone(), dev: p.dev, bump, fixes, grade, reasons: block })
}

fn verdict(results: &[Judged], checks: &[Check]) -> (&'static str, String) {
    let failed: Vec<&str> = checks.iter().filter(|c| c.status == "completed" && !matches!(c.conclusion.as_deref(), Some("success" | "neutral" | "skipped"))).map(|c| c.name.as_str()).collect();
    let pending: Vec<&str> = checks.iter().filter(|c| c.status != "completed").map(|c| c.name.as_str()).collect();
    let graded = |g: &str| results.iter().filter(|r| r.grade == g).map(|r| r.name.as_str()).collect::<Vec<_>>();
    let (blocked, doubtful) = (graded("block"), graded("review"));
    if !blocked.is_empty() { return ("block", format!("blocked: {}", blocked.join(", "))); }
    if !failed.is_empty() { return ("block", format!("checks failed: {}", failed.join(", "))); }
    if !pending.is_empty() || checks.is_empty() { return ("wait", if checks.is_empty() { "no checks have reported yet".into() } else { format!("waiting for checks: {}", pending.join(", ")) }); }
    if results.is_empty() { return ("review", "no dependency change could be read".into()); }
    if !doubtful.is_empty() { return ("review", format!("needs a person: {}", doubtful.join(", "))); }
    ("approve", "every update is low risk and checks pass".into())
}

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let results = d.packages.iter().map(|p| judge(p, d.policy.get(&p.name).map_or("", String::as_str), &d.now, d.settings.min_age_days)).collect::<Result<Vec<_>>>()?;
    let (decision, why) = verdict(&results, &d.checks);
    let security = results.iter().any(|r| !r.fixes.is_empty());
    let lines = results.iter().map(|r| format!("- {} {} -> {} ({}{}): {}{}", r.name, if r.from.is_empty() { "(new)" } else { &r.from }, r.to, r.bump, if r.dev { ", dev" } else { "" },
        if r.reasons.is_empty() { "low risk".into() } else { r.reasons.join("; ") }, if r.fixes.is_empty() { String::new() } else { format!(". Fixes {}", r.fixes.join(", ")) })).collect::<Vec<_>>().join("\n");
    let head = format!("{}Dependency risk gate: {why}.", if security { "Security update. " } else { "" });
    let state = match decision { "approve" => "success", "block" => "failure", _ => "pending" };
    let packages: Vec<Value> = results.iter().map(|r| json!({ "name": r.name, "from": r.from, "to": r.to, "dev": r.dev, "bump": r.bump, "fixes": r.fixes, "grade": r.grade, "reasons": r.reasons })).collect();
    Ok(json!({ "decision": decision, "security": security, "packages": packages,
        "vulnerable": results.iter().any(|r| r.reasons.iter().any(|x| x.starts_with("target version has known"))),
        "state": state, "description": why.chars().take(140).collect::<String>(), "label": format!("deps:{decision}"),
        "comment": format!("{head}\n{lines}"), "message": format!("{head}\n{}\n{lines}", d.pr.url) }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let pr = &input["pr"];
    let channel = k.setting("SLACK_CHANNEL", "#dependencies");
    let base = format!("https://api.github.com/repos/{}", pr["repo"].as_str().unwrap_or(""));
    let sha = pr["sha"].as_str().unwrap_or("");
    let text = |key: &str| out[key].as_str().unwrap_or("");
    let post = |k: &mut Kit, step: &str, path: String, body: Value| k.send(step, "POST", &(base.clone() + &path), Req { body: Some(body), auth: AUTH, ..Default::default() });
    let status = |k: &mut Kit, step: &str, state: &str, about: &str| post(k, step, format!("/statuses/{sha}"), json!({ "state": state, "context": "dependency-risk-gate", "description": about }));
    let review = |k: &mut Kit, step: &str, event: &str, body: &str| post(k, step, format!("/pulls/{}/reviews", pr["number"]), json!({ "event": event, "commit_id": sha, "body": body }));

    status(k, "Set commit status", text("state"), text("description"))?;
    post(k, "Label the risk", format!("/issues/{}/labels", pr["number"]), json!({ "labels": [out["label"]] }))?;
    post(k, "Explain the verdict", format!("/issues/{}/comments", pr["number"]), json!({ "body": out["comment"] }))?;
    let mut outcome = text("decision");
    if outcome == "approve" {
        review(k, "Approve low risk", "APPROVE", "Low risk under the dependency policy.")?;
    } else if outcome == "block" {
        let to = if out["vulnerable"] == true { k.setting("SECURITY_CHANNEL", "#security") } else { channel.clone() };
        k.slack("Alert on block", &to, text("message"))?;
    } else if outcome == "review" {
        if k.approval("Ask a maintainer", &channel, &format!("{}\n\nApprove this update?", text("message")))? {
            review(k, "Approve after review", "APPROVE", "Approved by a maintainer in Slack.")?;
            status(k, "Mark approved", "success", "Approved by a maintainer")?;
            outcome = "approved_by_person";
        } else {
            review(k, "Request changes", "REQUEST_CHANGES", "A maintainer did not approve this update.")?;
            status(k, "Mark rejected", "failure", "Not approved by a maintainer")?;
            outcome = "rejected_by_person";
        }
    }
    log_row(k, "Log decision", &input["now"], pr, outcome, text("description"))
}

adesk::automation!(build_input, run, act);
