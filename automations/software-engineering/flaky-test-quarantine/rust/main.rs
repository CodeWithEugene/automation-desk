//! Quarantine flaky tests with approval and release them when stable. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const AUTH: Option<&str> = Some("bearer:GITHUB_TOKEN");
const RUNS_SQL: &str = r#"
SELECT test_id AS "testId", file, sha, run_id AS "runId", branch, passed, message,
       to_char(ran_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS at,
       run_failed::int AS "runFailed", run_total::int AS "runTotal"
FROM (SELECT *, count(*) FILTER (WHERE NOT passed) OVER w AS run_failed, count(*) OVER w AS run_total
      FROM test_results WHERE ran_at > $1::timestamptz - interval '14 days'
      WINDOW w AS (PARTITION BY run_id, attempt)) r
WHERE test_id IN (SELECT test_id FROM test_results WHERE NOT passed
                  UNION SELECT test_id FROM quarantine WHERE status = 'active')
ORDER BY ran_at, test_id"#;
const QUARANTINE_SQL: &str = r#"
SELECT test_id AS "testId", status, issue_number::int AS "issueNumber",
       to_char(since AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS since,
       to_char(reminded_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "remindedAt",
       to_char(decided_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "decidedAt"
FROM quarantine WHERE status IN ('active', 'rejected')"#;
const ADD_SQL: &str = r#"
INSERT INTO quarantine (test_id, file, status, since, issue_number, decided_at)
VALUES ($1, $2, 'active', $3::timestamptz, NULLIF($4, '')::int, $3::timestamptz)
ON CONFLICT (test_id) DO UPDATE SET status = 'active', since = excluded.since,
  issue_number = excluded.issue_number, reminded_at = NULL, decided_at = excluded.decided_at
RETURNING test_id"#;
const REJECT_SQL: &str = r#"
INSERT INTO quarantine (test_id, file, status, decided_at)
VALUES ($1, $2, 'rejected', $3::timestamptz)
ON CONFLICT (test_id) DO UPDATE SET status = 'rejected', decided_at = excluded.decided_at
RETURNING test_id"#;
const RELEASE_SQL: &str = r#"
UPDATE quarantine SET status = 'released', decided_at = $2::timestamptz
WHERE test_id = $1 RETURNING test_id"#;
const REMIND_SQL: &str = r#"
UPDATE quarantine SET reminded_at = $2::timestamptz WHERE test_id = $1 RETURNING test_id"#;

#[derive(Deserialize)]
struct Input { now: String, repo: String, runs: Vec<Run>, quarantine: Vec<Held>, codeowners: Option<String>, settings: Settings }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run { test_id: String, file: String, sha: String, run_id: String, branch: String, passed: bool, message: Option<String>, at: String, run_failed: f64, run_total: f64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Held { test_id: String, status: String, issue_number: Option<i64>, since: Option<String>, reminded_at: Option<String>, decided_at: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { window_days: i64, infra_share: f64, infra_min_tests: f64, broken_streak: usize, min_flaky_shas: usize, ask_again_days: i64,
    max_quarantined: usize, release_passes: usize, max_days: i64, remind_days: i64, main_branch: String }

struct Flaky { test_id: String, file: String, owners: Vec<String>, shas: usize, pct: f64, message: String }

fn list(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let repo = k.setting("REPO", "example-org/shop");
    let runs = k.sql_rows("Read test results", RUNS_SQL, &[json!(now)])?;
    let quarantine = k.sql_rows("Read quarantine", QUARANTINE_SQL, &[])?;
    let url = format!("https://api.github.com/repos/{repo}/contents/.github/CODEOWNERS");
    let owners = k.fetch("Fetch CODEOWNERS", "GET", &url, Req { headers: &[("accept", "application/vnd.github.raw+json")], auth: AUTH, soft: true, ..Default::default() })?;
    let mut settings = json!({ "mainBranch": k.setting("MAIN_BRANCH", "main") });
    for (key, env, value) in [("windowDays", "WINDOW_DAYS", json!(14)), ("infraShare", "INFRA_SHARE", json!(0.3)), ("infraMinTests", "INFRA_MIN_TESTS", json!(20)),
        ("brokenStreak", "BROKEN_STREAK", json!(5)), ("minFlakyShas", "MIN_FLAKY_SHAS", json!(2)), ("askAgainDays", "ASK_AGAIN_DAYS", json!(7)),
        ("maxQuarantined", "MAX_QUARANTINED", json!(10)), ("releasePasses", "RELEASE_PASSES", json!(30)), ("maxDays", "MAX_DAYS", json!(14)), ("remindDays", "REMIND_DAYS", json!(7))] {
        settings[key] = k.setting_json(env, value)?;
    }
    Ok(json!({ "now": now, "repo": repo, "runs": runs, "quarantine": quarantine, "codeowners": owners["data"], "settings": settings }))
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

fn owners_of(codeowners: Option<&str>, file: &str) -> Vec<String> {
    let table: Vec<Vec<&str>> = codeowners.unwrap_or("").split('\n').map(|l| l.split('#').next().unwrap_or("").split_whitespace().collect::<Vec<_>>()).filter(|p| !p.is_empty()).collect();
    table.iter().rev().find(|r| matches(r[0], file)).map_or(vec![], |r| r[1..].iter().map(|s| s.to_string()).collect())
}

fn days(start: &str, end: &str) -> Result<i64> {
    Ok((DateTime::parse_from_rfc3339(end)?.timestamp() - DateTime::parse_from_rfc3339(start)?.timestamp()).div_euclid(86400))
}

fn who(owners: &[String]) -> String { if owners.is_empty() { "no owner".into() } else { owners.join(" ") } }
fn first_line(s: &str) -> &str { s.split('\n').next().unwrap_or("") }

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let cfg = &d.settings;
    // A run where much of the suite failed points at the runner, not at single tests.
    let broad = |r: &Run| r.run_total >= cfg.infra_min_tests && r.run_failed / r.run_total > cfg.infra_share;
    let infra: BTreeSet<&str> = d.runs.iter().filter(|r| broad(r)).map(|r| r.run_id.as_str()).collect();
    let mut sorted: Vec<&Run> = d.runs.iter().collect();
    sorted.sort_by(|a, b| a.at.cmp(&b.at));
    let mut tests: BTreeMap<&str, Vec<&Run>> = BTreeMap::new();
    for r in sorted {
        if broad(r) || days(&r.at, &d.now)? >= cfg.window_days { continue; }
        tests.entry(&r.test_id).or_default().push(r);
    }
    let known: HashMap<&str, &Held> = d.quarantine.iter().map(|q| (q.test_id.as_str(), q)).collect();
    let mut active: Vec<&Held> = d.quarantine.iter().filter(|q| q.status == "active").collect();
    active.sort_by(|a, b| a.test_id.cmp(&b.test_id));

    let (mut found, mut broken, mut watch) = (vec![], vec![], vec![]);
    for (test_id, rows) in &tests {
        let q = known.get(test_id);
        if q.is_some_and(|q| q.status == "active") { continue; }
        let file = &rows[rows.len() - 1].file;
        let owners = owners_of(d.codeowners.as_deref(), file);
        let on_main: Vec<&&Run> = rows.iter().filter(|r| r.branch == cfg.main_branch).collect();
        let head = &on_main[on_main.len().saturating_sub(cfg.broken_streak)..];
        // Failing every time on the main branch is a real break. Hiding it would be wrong.
        if head.len() >= cfg.broken_streak && !head.iter().any(|r| r.passed) {
            broken.push((test_id.to_string(), owners, head.last().and_then(|r| r.message.clone())));
            continue;
        }
        // Flaky means the same commit both passed and failed.
        let mut shas: HashMap<&str, HashSet<bool>> = HashMap::new();
        for r in rows { shas.entry(&r.sha).or_default().insert(r.passed); }
        let flaky = shas.values().filter(|s| s.len() == 2).count();
        if flaky == 0 { continue; }
        if flaky < cfg.min_flaky_shas { watch.push(*test_id); continue; }
        if let Some(q) = q.filter(|q| q.status == "rejected") {
            if days(q.decided_at.as_deref().unwrap_or(""), &d.now)? < cfg.ask_again_days { continue; }
        }
        let fails: Vec<&&Run> = rows.iter().filter(|r| !r.passed).collect();
        let message = fails.last().and_then(|r| r.message.as_deref()).unwrap_or("");
        found.push(Flaky { test_id: test_id.to_string(), file: file.clone(), owners, shas: flaky, pct: round(fails.len() as f64 / rows.len() as f64 * 100.0, 0), message: first_line(message).into() });
    }

    found.sort_by(|a, b| b.shas.cmp(&a.shas).then(b.pct.total_cmp(&a.pct)).then(a.test_id.cmp(&b.test_id)));
    let room = cfg.max_quarantined.saturating_sub(active.len());
    let over: Vec<&str> = found.iter().skip(room).map(|c| c.test_id.as_str()).collect();
    let picked: Vec<&Flaky> = found.iter().take(room).collect();
    let candidates: Vec<Value> = picked.iter().map(|c| {
        let owners = if c.owners.is_empty() { "none in CODEOWNERS".to_string() } else { c.owners.join(" ") };
        let body = format!("`{}` passed and failed on the same commit {} times in {} days and failed {}% of runs.\nFile: {}\nOwners: {owners}\nLast failure: {}\n\nIt is quarantined. It returns after {} passing runs in a row. Please fix or delete it within {} days.",
            c.test_id, c.shas, cfg.window_days, c.pct, c.file, c.message, cfg.release_passes, cfg.max_days);
        json!({ "testId": c.test_id, "file": c.file, "owners": c.owners, "flakyShas": c.shas, "failPct": c.pct, "message": c.message, "title": format!("Flaky test: {}", c.test_id), "body": body })
    }).collect();

    let (mut releases, mut overdue) = (vec![], vec![]);
    for q in &active {
        let from = q.since.as_deref().unwrap_or("");
        let since: Vec<&&Run> = tests.get(q.test_id.as_str()).into_iter().flatten().filter(|r| r.at.as_str() > from).collect();
        let passes = since.iter().rev().take_while(|r| r.passed).count();
        let age = days(from, &d.now)?;
        let quiet = match q.reminded_at.as_deref() { Some(at) => days(at, &d.now)? < cfg.remind_days, None => false };
        if passes >= cfg.release_passes {
            releases.push(json!({ "testId": q.test_id, "issueNumber": q.issue_number, "passes": passes }));
        } else if age > cfg.max_days && !quiet {
            overdue.push(json!({ "testId": q.test_id, "issueNumber": q.issue_number, "days": age,
                "comment": format!("Still quarantined after {age} days, {passes} passing runs in a row. It protects nothing while it is off. Fix it or delete it.") }));
        }
    }

    let repo = &d.repo;
    let listed = picked.iter().map(|c| format!("- {} ({}): {} flaky commits, {}% failures", c.test_id, who(&c.owners), c.shas, c.pct)).collect::<Vec<_>>().join("\n");
    let dead = broken.iter().map(|(id, o, m)| format!("- {id} ({}): {}", who(o), first_line(m.as_deref().unwrap_or("")))).collect::<Vec<_>>().join("\n");
    let ask = if candidates.is_empty() { String::new() } else { format!("Quarantine {} flaky test(s) in {repo}? They will stop blocking merges.\n{listed}", candidates.len()) };
    let red = if broken.is_empty() { String::new() } else { format!(":red_circle: Broken on {} in {repo}, not quarantined:\n{dead}", cfg.main_branch) };
    let digest = format!("Flaky tests in {repo}: {} proposed, {} released, {} overdue, {} broken, {} on watch, {} stay quarantined, {} over the limit of {}, {} infrastructure run(s) ignored.",
        candidates.len(), releases.len(), overdue.len(), broken.len(), watch.len(), active.len() - releases.len(), over.len(), cfg.max_quarantined, infra.len());
    let broken: Vec<Value> = broken.iter().map(|(id, o, m)| json!({ "testId": id, "owners": o, "message": m })).collect();
    Ok(json!({ "candidates": candidates, "releases": releases, "overdue": overdue, "broken": broken, "watch": watch, "overCap": over, "infraRuns": infra,
        "approvalText": ask, "brokenText": red, "digest": digest }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#ci-health");
    let base = format!("https://api.github.com/repos/{}/issues", input["repo"].as_str().unwrap_or(""));
    let now = &input["now"];
    let text = |key: &str| out[key].as_str().unwrap_or("");
    let call = |body: Value| Req { body: Some(body), auth: AUTH, ..Default::default() };
    if list(&out["broken"]).next().is_some() { k.slack("Report broken tests", &channel, text("brokenText"))?; }
    if list(&out["candidates"]).next().is_some() {
        if k.approval("Ask before quarantine", &channel, text("approvalText"))? {
            for c in list(&out["candidates"]) {
                let issue = k.send("Open tracking issue", "POST", &base, call(json!({ "title": c["title"], "body": c["body"], "labels": ["flaky-test"] })))?;
                let number = issue["number"].as_i64().map(|n| n.to_string()).unwrap_or_default();
                k.sql_write("Add to quarantine", ADD_SQL, &[c["testId"].clone(), c["file"].clone(), now.clone(), json!(number)])?;
            }
        } else {
            for c in list(&out["candidates"]) { k.sql_write("Remember the no", REJECT_SQL, &[c["testId"].clone(), c["file"].clone(), now.clone()])?; }
        }
    }
    for r in list(&out["releases"]) {
        if r["issueNumber"].is_i64() { k.send("Close fixed issue", "PATCH", &format!("{base}/{}", r["issueNumber"]), call(json!({ "state": "closed" })))?; }
        k.sql_write("Release from quarantine", RELEASE_SQL, &[r["testId"].clone(), now.clone()])?;
    }
    for o in list(&out["overdue"]) {
        if o["issueNumber"].is_i64() { k.send("Remind on the issue", "POST", &format!("{base}/{}/comments", o["issueNumber"]), call(json!({ "body": o["comment"] })))?; }
        k.sql_write("Note the reminder", REMIND_SQL, &[o["testId"].clone(), now.clone()])?;
    }
    k.slack("Post the digest", &channel, text("digest"))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
