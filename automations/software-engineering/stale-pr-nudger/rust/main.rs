//! Remind whoever has the next move on a stale pull request. See ../README.md.
use adesk::chrono::{Datelike, NaiveDate, Weekday};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

const LOG_COLUMNS: [&str; 5] = ["loggedAt", "prNumber", "kind", "to", "detail"];
const QUERY: &str = concat!(
    "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){",
    "pullRequests(states:OPEN,first:50,orderBy:{field:UPDATED_AT,direction:ASC}){nodes{",
    "number title url isDraft createdAt mergeable reviewDecision author{login} ",
    "labels(first:20){nodes{name}} ",
    "reviewRequests(first:20){nodes{requestedReviewer{... on User{login} ... on Team{slug}}}} ",
    "reviews(last:30){nodes{author{login} state submittedAt}} ",
    "comments(last:20){nodes{author{login} createdAt}} ",
    "commits(last:1){nodes{commit{committedDate statusCheckRollup{state}}}}}}}}");

#[derive(Deserialize)]
struct Input { now: String, repo: String, prs: Vec<Pr>, log: Vec<Past>, team: HashMap<String, String>, settings: Settings }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pr { number: i64, title: String, url: String, draft: bool, created_at: String, author: String, mergeable: String, decision: Option<String>,
    labels: Vec<String>, requested: Vec<String>, reviews: Vec<Note>, comments: Vec<Note>, last_commit_at: String, checks: Option<String> }
#[derive(Deserialize)]
struct Note { author: String, at: String, state: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Past { logged_at: String, pr_number: i64, kind: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { reviewer_days: i64, author_days: i64, merge_days: i64, repeat_days: i64, max_nudges: usize, close_days: i64,
    channel: String, hold_labels: Vec<String>, ignore_users: Vec<String> }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn list(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }
fn login(node: &Value) -> &str { node["author"]["login"].as_str().unwrap_or("ghost") }

// Collect

fn pull_request(n: &Value) -> Value {
    let commit = &n["commits"]["nodes"][0]["commit"];
    let requested: Vec<&Value> = list(&n["reviewRequests"]["nodes"]).map(|r| &r["requestedReviewer"])
        .map(|r| if r["login"].is_string() { &r["login"] } else { &r["slug"] }).filter(|w| w.is_string()).collect();
    json!({
        "number": n["number"], "title": n["title"], "url": n["url"], "draft": n["isDraft"],
        "createdAt": n["createdAt"], "author": login(n), "mergeable": n["mergeable"],
        "decision": n["reviewDecision"], "labels": list(&n["labels"]["nodes"]).map(|x| x["name"].clone()).collect::<Vec<_>>(),
        "requested": requested,
        "reviews": list(&n["reviews"]["nodes"]).filter(|r| r["submittedAt"].is_string()).map(|r| json!({ "author": login(r), "state": r["state"], "at": r["submittedAt"] })).collect::<Vec<_>>(),
        "comments": list(&n["comments"]["nodes"]).map(|c| json!({ "author": login(c), "at": c["createdAt"] })).collect::<Vec<_>>(),
        "lastCommitAt": commit["committedDate"], "checks": commit["statusCheckRollup"]["state"],
    })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let owner = k.setting("REPO_OWNER", "example-org");
    let name = k.setting("REPO_NAME", "shop");
    let body = json!({ "query": QUERY, "variables": { "owner": owner, "name": name } });
    let reply = k.fetch("Fetch open pull requests", "POST", "https://api.github.com/graphql", Req { body: Some(body), auth: Some("bearer:GITHUB_TOKEN"), ..Default::default() })?;
    if !reply["errors"].is_null() { return Err(format!("GitHub GraphQL: {}", reply["errors"]).into()); }
    let id = sheet(k);
    let log = k.sheet_rows("Read reminder log", &id, "Reminders")?;
    let team = k.sheet_rows("Read team", &id, "Team")?;
    let number = |v: &Value| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()));
    Ok(json!({
        "now": now, "repo": format!("{owner}/{name}"),
        "prs": list(&reply["data"]["repository"]["pullRequests"]["nodes"]).map(pull_request).collect::<Vec<_>>(),
        "log": list(&log).filter_map(|r| number(&r["prNumber"]).map(|n| json!({ "loggedAt": r["loggedAt"], "prNumber": n, "kind": r["kind"] }))).collect::<Vec<_>>(),
        "team": list(&team).map(|r| (r["login"].as_str().unwrap_or("").to_string(), r["slackId"].clone())).collect::<adesk::Map<_, _>>(),
        "settings": {
            "reviewerDays": k.setting_json("REVIEWER_DAYS", json!(1))?, "authorDays": k.setting_json("AUTHOR_DAYS", json!(2))?,
            "mergeDays": k.setting_json("MERGE_DAYS", json!(1))?, "repeatDays": k.setting_json("REPEAT_DAYS", json!(2))?,
            "maxNudges": k.setting_json("MAX_NUDGES", json!(3))?, "closeDays": k.setting_json("CLOSE_DAYS", json!(10))?,
            "channel": k.setting("SLACK_CHANNEL", "#pull-requests"),
            "holdLabels": k.setting_json("HOLD_LABELS", json!(["on-hold", "blocked"]))?,
            "ignoreUsers": k.setting_json("IGNORE_USERS", json!(["github-actions", "codecov"]))?,
        },
    }))
}

// Decide

/// Weekdays after the date of `start`, up to and including the date of `end`.
fn working_days(start: &str, end: &str) -> Result<i64> {
    let day = |s: &str| NaiveDate::parse_from_str(s.get(..10).unwrap_or(""), "%Y-%m-%d");
    let (from, to) = (day(start)?, day(end)?);
    Ok(from.iter_days().skip(1).take_while(|d| *d <= to).filter(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun)).count() as i64)
}

fn why_text(why: &str) -> &'static str {
    match why {
        "conflict" => "has merge conflicts", "checks" => "has failing checks", "changes" => "has review feedback to answer",
        "review" => "is waiting for your review", "merge" => "is approved and not merged", _ => "has no reviewer",
    }
}

/// Who has to move next, why, and since when.
fn ball<'a>(pr: &'a Pr, ignore: &[String]) -> (&'static str, &'static str, Vec<&'a str>, &'a str) {
    let person = |who: &str| !who.is_empty() && who != pr.author && !ignore.iter().any(|i| i == who);
    let reviews: Vec<&Note> = pr.reviews.iter().filter(|r| person(&r.author)).collect();
    let author_at = pr.comments.iter().chain(&pr.reviews).filter(|c| c.author == pr.author).map(|c| c.at.as_str())
        .chain([pr.created_at.as_str(), pr.last_commit_at.as_str()]).max().unwrap_or("");
    let review_at = reviews.iter().copied().chain(pr.comments.iter().filter(|c| person(&c.author))).map(|r| r.at.as_str()).max();
    let author = vec![pr.author.as_str()];
    if pr.mergeable == "CONFLICTING" { return ("author", "conflict", author, author_at); }
    if matches!(pr.checks.as_deref(), Some("FAILURE" | "ERROR")) { return ("author", "checks", author, author_at); }
    if pr.decision.as_deref() == Some("APPROVED") {
        let approved = reviews.iter().filter(|r| r.state.as_deref() == Some("APPROVED")).map(|r| r.at.as_str()).max();
        return ("merge", "merge", author, approved.unwrap_or(author_at));
    }
    if !pr.requested.is_empty() { return ("reviewer", "review", pr.requested.iter().map(String::as_str).collect(), author_at); }
    if let Some(at) = review_at.filter(|at| *at > author_at) { return ("author", "changes", author, at); }
    let mut reviewers: Vec<&str> = reviews.iter().map(|r| r.author.as_str()).collect();
    reviewers.sort_unstable();
    reviewers.dedup();
    if !reviewers.is_empty() { return ("reviewer", "review", reviewers, author_at); }
    ("lead", "unassigned", vec![], author_at)
}

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let cfg = &d.settings;
    let (mut per_person, mut rows, mut escalations, mut closes): (BTreeMap<&str, Vec<String>>, Vec<Value>, Vec<String>, Vec<Value>) = Default::default();
    let (mut skipped, mut moving, mut nudged_count, mut quiet) = (0, 0, 0, 0);
    let mut prs: Vec<&Pr> = d.prs.iter().collect();
    prs.sort_by_key(|p| p.number);
    for pr in prs {
        if pr.draft || pr.labels.iter().any(|l| cfg.hold_labels.contains(l)) { skipped += 1; continue; }
        let (role, why, who, since) = ball(pr, &cfg.ignore_users);
        let age = working_days(since, &d.now)?;
        let limit = match role { "author" => cfg.author_days, "merge" => cfg.merge_days, _ => cfg.reviewer_days };
        if age < limit { moving += 1; continue; }
        // Only reminders sent since the ball last moved count. A reply or a push starts again.
        let past: Vec<&Past> = d.log.iter().filter(|x| x.pr_number == pr.number && x.logged_at.as_str() >= since).collect();
        let line = format!("<{}|#{} {}> {} ({age} working days)", pr.url, pr.number, pr.title, why_text(why));
        if role == "author" && age >= cfg.close_days {
            if past.iter().any(|x| x.kind == "kept") { quiet += 1; }
            else { closes.push(json!({ "number": pr.number, "line": line, "author": pr.author, "days": age })); }
            continue;
        }
        let nudged = past.iter().filter(|x| ["reviewer", "author", "merge"].contains(&x.kind.as_str())).count();
        let recent = match past.iter().map(|x| x.logged_at.as_str()).max() { Some(last) => working_days(last, &d.now)? < cfg.repeat_days, None => false };
        if recent || past.iter().any(|x| x.kind == "escalate") { quiet += 1; continue; }
        let mut row = |kind: &str, to: String| rows.push(json!({ "loggedAt": d.now, "prNumber": pr.number, "kind": kind, "to": to, "detail": why_text(why) }));
        if role == "lead" || nudged >= cfg.max_nudges {
            let tail = if role == "lead" { String::new() } else { format!(". {nudged} reminders to {} had no effect", who.join(", ")) };
            escalations.push(line + &tail);
            row("escalate", "lead".into());
            continue;
        }
        for w in &who { per_person.entry(w).or_default().push(line.clone()); }
        nudged_count += 1;
        row(role, who.join(", "));
    }

    let bullets = |items: &[String]| items.iter().map(|x| format!("- {x}")).collect::<Vec<_>>().join("\n");
    let repo = &d.repo;
    let nudges: Vec<Value> = per_person.iter().map(|(who, lines)| {
        let id = d.team.get(*who).filter(|s| !s.is_empty());
        let opening = if id.is_some() { "These are".to_string() } else { format!("{who}: these are") };
        json!({ "login": who, "to": id.unwrap_or(&cfg.channel), "text": format!("{opening} waiting on you in {repo}:\n{}", bullets(lines)) })
    }).collect();
    let digest = format!("Open pull requests in {repo}: {}. Reminded about {nudged_count}, escalated {}, {} proposed for closing, {moving} moving, {quiet} recently reminded, {skipped} draft or on hold.",
        d.prs.len(), escalations.len(), closes.len());
    let listed: Vec<String> = closes.iter().map(|c| format!("{}, by {}", c["line"].as_str().unwrap_or(""), c["author"].as_str().unwrap_or(""))).collect();
    let stuck = if escalations.is_empty() { String::new() } else { format!("Stuck pull requests in {repo}:\n{}", bullets(&escalations)) };
    let ask = if closes.is_empty() { String::new() } else { format!("Close these abandoned pull requests in {repo}? Branches are kept and they can be reopened.\n{}", bullets(&listed)) };
    Ok(json!({ "nudges": nudges, "rows": rows, "closes": closes, "escalations": escalations,
        "counts": { "open": d.prs.len(), "skipped": skipped, "moving": moving, "nudged": nudged_count, "quiet": quiet },
        "digest": digest, "escalationText": stuck, "closeText": ask }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = input["settings"]["channel"].as_str().unwrap_or("");
    let lead = k.setting("LEAD_CHANNEL", "#eng-leads");
    let base = format!("https://api.github.com/repos/{}", input["repo"].as_str().unwrap_or(""));
    let id = sheet(k);
    for n in list(&out["nudges"]) { k.slack("Remind the person", n["to"].as_str().unwrap_or(""), n["text"].as_str().unwrap_or(""))?; }
    k.sheet_append("Log reminders", &id, "Reminders", &LOG_COLUMNS, out["rows"].as_array().ok_or("rows")?)?;
    if list(&out["escalations"]).next().is_some() { k.slack("Escalate to lead", &lead, out["escalationText"].as_str().unwrap_or(""))?; }
    if list(&out["closes"]).next().is_some() {
        let yes = k.approval("Ask lead to close", &lead, out["closeText"].as_str().unwrap_or(""))?;
        if yes {
            let note = "Closed after a long wait for the author. The branch is kept. Reopen it when you pick the work up again.";
            let post = |body: Value| Req { body: Some(body), auth: Some("bearer:GITHUB_TOKEN"), ..Default::default() };
            for c in list(&out["closes"]) {
                k.send("Explain the close", "POST", &format!("{base}/issues/{}/comments", c["number"]), post(json!({ "body": note })))?;
                k.send("Close the pull request", "PATCH", &format!("{base}/pulls/{}", c["number"]), post(json!({ "state": "closed" })))?;
            }
        }
        let (kind, step) = if yes { ("closed", "Log closed") } else { ("kept", "Log kept open") };
        let rows: Vec<Value> = list(&out["closes"]).map(|c| json!({ "loggedAt": input["now"], "prNumber": c["number"], "kind": kind, "to": c["author"], "detail": format!("{} working days", c["days"]) })).collect();
        k.sheet_append(step, &id, "Reminders", &LOG_COLUMNS, &rows)?;
    }
    k.slack("Post the digest", channel, out["digest"].as_str().unwrap_or(""))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
