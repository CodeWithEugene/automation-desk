//! Assign reviewers from code ownership, load and availability. See ../README.md.
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

const LOG_COLUMNS: [&str; 6] = ["loggedAt", "repo", "prNumber", "outcome", "reviewers", "detail"];
const GH: &str = "https://api.github.com/repos/";
const AUTH: Option<&str> = Some("bearer:GITHUB_TOKEN");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, pr: Pr, files: Vec<String>, codeowners: Option<String>, open_prs: Vec<OpenPr>, reviews: Vec<Review>, requested: Vec<String>, roster: Vec<Member>, history: Vec<Past>, settings: Settings }
#[derive(Deserialize)]
struct Pr { repo: String, number: i64, title: String, url: String, author: String, additions: i64, deletions: i64 }
#[derive(Deserialize)]
struct OpenPr { number: i64, requested: Vec<String> }
#[derive(Deserialize)]
struct Review { login: String, state: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member { login: String, slack_id: String, teams: Vec<String>, senior: bool, max_open: Option<usize>, away_until: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Past { reviewers: Vec<String>, assigned_at: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { large_lines: i64, max_open_default: usize, risk_paths: Vec<String> }

struct Candidate<'a> { login: String, load: usize, last: &'a str, owns: usize, senior: bool, slack_id: &'a str }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn split(v: &Value) -> Vec<String> { v.as_str().unwrap_or("").split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect() }
fn list(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }
fn logins(v: &Value) -> Vec<Value> { list(v).map(|u| u["login"].clone()).collect() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let event = k.event("PR opened or updated")?;
    let (pr, repo, now) = (&event["pull_request"], event["repository"]["full_name"].as_str().ok_or("no repository")?.to_string(), k.now());
    let (action, draft) = (event["action"].as_str().unwrap_or(""), pr["draft"] == true);
    let id = sheet(k);
    if !["opened", "ready_for_review", "reopened"].contains(&action) || draft {
        let reason = if draft { "draft".to_string() } else { format!("action {action}") };
        k.sheet_append("Log ignored event", &id, "Assignments", &LOG_COLUMNS, &[json!({ "loggedAt": now, "repo": repo, "prNumber": pr["number"], "outcome": "ignored", "reviewers": "", "detail": reason })])?;
        k.stop(&format!("Ignored: {reason}"));
    }
    let base = format!("{GH}{repo}");
    let get = || Req { auth: AUTH, ..Default::default() };
    let files = k.fetch("Fetch changed files", "GET", &format!("{base}/pulls/{}/files?per_page=100", pr["number"]), get())?;
    let url = format!("{base}/contents/.github/CODEOWNERS?ref={}", pr["base"]["ref"].as_str().unwrap_or(""));
    let owners = k.fetch("Fetch CODEOWNERS", "GET", &url, Req { headers: &[("accept", "application/vnd.github.raw+json")], soft: true, ..get() })?;
    let open = k.fetch("Fetch open PRs", "GET", &format!("{base}/pulls?state=open&per_page=100"), get())?;
    let reviews = k.fetch("Fetch reviews", "GET", &format!("{base}/pulls/{}/reviews?per_page=100", pr["number"]), get())?;
    let team = k.sheet_rows("Read team roster", &id, "Team")?;
    let log = k.sheet_rows("Read assignment log", &id, "Assignments")?;
    let roster: Vec<Value> = list(&team).map(|m| {
        let max = m["maxOpen"].as_u64().or_else(|| m["maxOpen"].as_str().and_then(|s| s.parse().ok()));
        json!({ "login": m["login"], "slackId": m["slackId"], "teams": split(&m["teams"]), "senior": m["senior"] == "yes", "maxOpen": max, "awayUntil": m["awayUntil"] })
    }).collect();
    Ok(json!({
        "now": now,
        "pr": { "repo": repo, "number": pr["number"], "title": pr["title"], "url": pr["html_url"], "author": pr["user"]["login"], "additions": pr["additions"], "deletions": pr["deletions"] },
        "files": list(&files).flat_map(|f| [&f["filename"], &f["previous_filename"]]).filter(|n| n.is_string()).cloned().collect::<Vec<_>>(),
        "codeowners": owners["data"],
        "openPrs": list(&open).map(|p| json!({ "number": p["number"], "requested": logins(&p["requested_reviewers"]) })).collect::<Vec<_>>(),
        "reviews": list(&reviews).map(|r| json!({ "login": r["user"]["login"], "state": r["state"] })).collect::<Vec<_>>(),
        "requested": logins(&pr["requested_reviewers"]),
        "roster": roster,
        "history": list(&log).filter(|r| r["outcome"] == "assigned").map(|r| json!({ "reviewers": split(&r["reviewers"]), "assignedAt": r["loggedAt"] })).collect::<Vec<_>>(),
        "settings": { "largeLines": k.setting_json("LARGE_LINES", json!(400))?, "maxOpenDefault": k.setting_json("MAX_OPEN_DEFAULT", json!(4))?, "riskPaths": k.setting_json("RISK_PATHS", json!(["infra/", "db/migrations/", "src/auth/"]))? },
    }))
}

// Decide

/// One * matches inside a path segment.
fn segment(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') => segment(&p[1..], s) || (!s.is_empty() && segment(p, &s[1..])),
        Some(c) => s.first() == Some(c) && segment(&p[1..], &s[1..]),
    }
}

fn walk(pat: &[&str], path: &[&str], i: usize, j: usize, dir_only: bool) -> bool {
    if i == pat.len() {
        if j == path.len() { return !dir_only; }
        return pat[i - 1] != "*" || dir_only;
    }
    if pat[i] == "**" { return walk(pat, path, i + 1, j, dir_only) || (j < path.len() && walk(pat, path, i, j + 1, dir_only)); }
    j < path.len() && segment(pat[i].as_bytes(), path[j].as_bytes()) && walk(pat, path, i + 1, j + 1, dir_only)
}

/// CODEOWNERS follows .gitignore rules: a directory match covers everything below it, "docs/*" only direct children.
fn matches(pattern: &str, file: &str) -> bool {
    let dir_only = pattern.ends_with('/');
    let p = pattern.strip_suffix('/').unwrap_or(pattern);
    let anchored = p.contains('/');
    let mut pat: Vec<&str> = p.strip_prefix('/').unwrap_or(p).split('/').collect();
    if !anchored { pat.insert(0, "**"); }
    walk(&pat, &file.split('/').collect::<Vec<_>>(), 0, 0, dir_only)
}

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let (pr, set) = (&d.pr, &d.settings);
    let table: Vec<Vec<&str>> = d.codeowners.as_deref().unwrap_or("").split('\n').map(|l| l.split('#').next().unwrap_or("").split_whitespace().collect::<Vec<_>>()).filter(|p| !p.is_empty()).collect();
    let (today, author) = (&d.now[..10], pr.author.to_lowercase());

    let (mut owned, mut unowned): (HashMap<String, usize>, usize) = (HashMap::new(), 0);
    for file in &d.files {
        let mut who: HashSet<String> = HashSet::new();
        for owner in table.iter().rev().find(|r| matches(r[0], file)).map_or(&[][..], |r| &r[1..]) {
            let Some(name) = owner.strip_prefix('@').map(str::to_lowercase) else { continue };
            match name.split('/').nth(1) {
                Some(team) => who.extend(d.roster.iter().filter(|m| m.teams.iter().any(|t| t == team)).map(|m| m.login.to_lowercase())),
                None => { who.insert(name); }
            }
        }
        unowned += usize::from(who.is_empty());
        for login in who { *owned.entry(login).or_default() += 1; }
    }

    let risky: Vec<&String> = d.files.iter().filter(|f| set.risk_paths.iter().any(|p| f.starts_with(p))).collect();
    let lines = pr.additions + pr.deletions;
    let needed: usize = if !risky.is_empty() || lines > set.large_lines { 2 } else { 1 };
    let mut already: Vec<String> = d.requested.iter().chain(d.reviews.iter().filter(|r| r.state == "APPROVED" || r.state == "CHANGES_REQUESTED").map(|r| &r.login))
        .map(|l| l.to_lowercase()).filter(|l| *l != author).collect();
    already.sort();
    already.dedup();

    let (mut excluded, mut eligible) = (vec![], vec![]);
    for m in &d.roster {
        let login = m.login.to_lowercase();
        if login == author || already.contains(&login) { continue; }
        let load = d.open_prs.iter().filter(|o| o.number != pr.number && o.requested.iter().any(|r| r.to_lowercase() == login)).count();
        let limit = m.max_open.unwrap_or(set.max_open_default);
        if !m.away_until.is_empty() && m.away_until.as_str() >= today { excluded.push((login, format!("away until {}", m.away_until))); }
        else if load >= limit { excluded.push((login, format!("already has {load} open review requests (limit {limit})"))); }
        else {
            let last = d.history.iter().filter(|h| h.reviewers.contains(&login)).map(|h| h.assigned_at.as_str()).max().unwrap_or("");
            let owns = owned.get(&login).copied().unwrap_or(0);
            eligible.push(Candidate { login, load, last, owns, senior: m.senior, slack_id: &m.slack_id });
        }
    }
    eligible.sort_by(|a, b| b.owns.cmp(&a.owns).then(a.load.cmp(&b.load)).then(a.last.cmp(b.last)).then(a.login.cmp(&b.login)));

    let listed: Vec<Value> = excluded.iter().map(|(l, w)| json!({ "login": l, "why": w })).collect();
    let head = format!("{}#{} \"{}\" by {} ({lines} changed lines) {}", pr.repo, pr.number, pr.title, pr.author, pr.url);
    let out = |status: &str, reviewers: Vec<&str>, message: String, comment: String, detail: String| json!({ "prNumber": pr.number, "needed": needed, "risky": !risky.is_empty(),
        "unownedFiles": unowned, "excluded": listed, "status": status, "reviewers": reviewers, "message": message, "comment": comment, "detail": detail });
    if already.len() >= needed {
        let names = already.join(", ");
        return Ok(out("covered", vec![], format!("{head}\nAlready covered by {names}."), String::new(), format!("covered by {names}")));
    }

    let want = needed - already.len();
    let mut picks: Vec<usize> = (0..eligible.len().min(want)).collect();
    let seniors: HashSet<String> = d.roster.iter().filter(|m| m.senior).map(|m| m.login.to_lowercase()).collect();
    let mut senior_missing = false;
    if !risky.is_empty() && !picks.is_empty() && !already.iter().any(|l| seniors.contains(l)) && !picks.iter().any(|&i| eligible[i].senior) {
        match eligible.iter().position(|p| p.senior) {
            Some(i) => { let n = picks.len(); picks[n - 1] = i; }
            None => senior_missing = true,
        }
    }

    let skipped = if excluded.is_empty() { String::new() } else { format!(" Skipped: {}.", excluded.iter().map(|(l, w)| format!("{l} {w}")).collect::<Vec<_>>().join("; ")) };
    if picks.is_empty() || senior_missing {
        let why = if senior_missing { format!("It touches {} and no senior reviewer is free.", risky[0]) } else { "No one on the roster is free to review it.".into() };
        return Ok(out("no_reviewer", vec![], format!(":warning: {head}\n{why}{skipped}"), String::new(), why));
    }

    let picked: Vec<&Candidate> = picks.iter().map(|&i| &eligible[i]).collect();
    let reason = |p: &Candidate| {
        let first = if p.owns > 0 { format!("owns {} of {} changed files", p.owns, d.files.len()) } else { "no owner was free, picked by lowest load".into() };
        format!("{first}, {} open review requests{}", p.load, if !risky.is_empty() && p.senior { ", senior for a risky path" } else { "" })
    };
    let bullets = picked.iter().map(|p| format!("- @{}: {}", p.login, reason(p))).collect::<Vec<_>>().join("\n");
    let short = if picked.len() < want { format!("\nOnly {} of {needed} reviewers could be found.", already.len() + picked.len()) } else { String::new() };
    let mentions = picked.iter().map(|p| if p.slack_id.is_empty() { p.login.clone() } else { format!("<@{}>", p.slack_id) }).collect::<Vec<_>>().join(" ");
    Ok(out("assign", picked.iter().map(|p| p.login.as_str()).collect(),
        format!("{mentions} please review {head}\n{bullets}{short}"),
        format!("Review requested automatically ({needed} needed).\n{bullets}{short}{skipped}"),
        picked.iter().map(|p| format!("{}: {}", p.login, reason(p))).collect::<Vec<_>>().join("; ")))
}

// Act

fn log_row(k: &mut Kit, step: &str, input: &Value, outcome: &str, reviewers: &str, detail: &str) -> Result<()> {
    let row = json!({ "loggedAt": input["now"], "repo": input["pr"]["repo"], "prNumber": input["pr"]["number"], "outcome": outcome, "reviewers": reviewers, "detail": detail });
    let id = sheet(k);
    k.sheet_append(step, &id, "Assignments", &LOG_COLUMNS, &[row])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#code-review");
    let lead = k.setting("LEAD_CHANNEL", "#eng-leads");
    let pr = &input["pr"];
    let base = format!("{GH}{}", pr["repo"].as_str().unwrap_or(""));
    let url = pr["url"].as_str().unwrap_or("");
    let text = |key: &str| out[key].as_str().unwrap_or("");
    let post = |body: Value| Req { body: Some(body), auth: AUTH, ..Default::default() };
    if text("status") == "covered" { return log_row(k, "Log already covered", input, "covered", "", text("detail")); }
    if text("status") == "no_reviewer" {
        k.send("Label needs-reviewer", "POST", &format!("{base}/issues/{}/labels", pr["number"]), post(json!({ "labels": ["needs-reviewer"] })))?;
        k.slack("Tell the lead", &lead, text("message"))?;
        return log_row(k, "Log no reviewer", input, "no_reviewer", "", text("detail"));
    }
    let names = list(&out["reviewers"]).filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    let reply = k.send("Request reviewers", "POST", &format!("{base}/pulls/{}/requested_reviewers", pr["number"]), post(json!({ "reviewers": out["reviewers"] })))
        .unwrap_or_else(|e| json!({ "error": e.to_string() }));
    if reply["number"].is_null() {
        k.slack("Report refused request", &lead, &format!(":warning: GitHub refused the review request for {url}. Check that {names} can access the repository."))?;
        return log_row(k, "Log refused request", input, "refused", &names, "GitHub refused the request");
    }
    k.send("Explain on the PR", "POST", &format!("{base}/issues/{}/comments", pr["number"]), post(json!({ "body": out["comment"] })))?;
    k.slack("Notify reviewers", &channel, text("message"))?;
    if out["risky"] == true { k.slack("Flag risky change", &lead, &format!("Risky paths in {url}. Reviewers: {names}."))?; }
    log_row(k, "Log assignment", input, "assigned", &names, text("detail"))
}

adesk::automation!(build_input, run, act);
