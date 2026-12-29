//! CODEOWNERS gap check: unowned files, ignored lines, thin teams and a proposed owner. See ../README.md.
use adesk::chrono::{DateTime, Days};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

const GH: &str = "bearer:GITHUB_TOKEN";
/// The commit that was measured, reused if a pull request is opened.
static HEAD: OnceLock<Value> = OnceLock::new();

#[derive(Deserialize)]
struct Input { now: String, settings: Settings, files: Vec<String>, truncated: bool, codeowners: Option<String>, errors: Vec<Broken>, teams: Vec<Team>, exceptions: Vec<Exception>, previous: Vec<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { sensitive: Vec<String>, min_team_members: u64, big_gap: u64 }
#[derive(Deserialize)]
struct Broken { line: usize, kind: String }
#[derive(Deserialize)]
struct Team { name: String, members: Option<u64> }
#[derive(Deserialize)]
struct Exception { path: String, until: String }

struct Rule { line: usize, pattern: String, owners: usize, used: bool, glob: Glob }
struct Glob { segments: Vec<String>, dir_only: bool, shallow: bool }
struct Area { dir: String, files: u64, sensitive: bool, example: String }

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn api(k: &Kit) -> String { format!("https://api.github.com/repos/{}", k.setting("GITHUB_REPO", "acme/shop")) }
fn channel(k: &Kit) -> String { k.setting("SLACK_CHANNEL", "#engineering") }
fn get<'a>(query: &'a [(&'a str, &'a str)]) -> Req<'a> { Req { query, auth: Some(GH), ..Default::default() } }

/// `@org/team` and nothing else.
fn is_team(token: &str) -> bool {
    token.strip_prefix('@').and_then(|t| t.split_once('/')).is_some_and(|(org, slug)| !org.is_empty() && !slug.is_empty() && !slug.contains('/'))
}

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let path = k.setting("CODEOWNERS_PATH", ".github/CODEOWNERS");
    let base = api(k);
    let head = k.fetch("Read head commit", "GET", &format!("{base}/commits/{}", k.setting("BRANCH", "main")), get(&[]))?;
    let sha = text(&head["sha"]).to_string();
    let _ = HEAD.set(head);
    let tree = k.fetch("Read file tree", "GET", &format!("{base}/git/trees/{sha}"), get(&[("recursive", "1")]))?;
    let query = [("ref", sha.as_str())];
    let headers = [("accept", "application/vnd.github.raw+json")];
    let owners = k.fetch("Read CODEOWNERS", "GET", &format!("{base}/contents/{path}"), Req { query: &query, headers: &headers, auth: Some(GH), soft: true, ..Default::default() })?;
    let errors = k.fetch("Read broken lines", "GET", &format!("{base}/codeowners/errors"), get(&query))?;
    let id = sheet(k);
    let agreed = k.sheet_rows("Read exceptions", &id, "Exceptions")?;
    let exceptions: Vec<Value> = list(&agreed).iter().filter(|e| !text(&e["path"]).is_empty()).map(|e| json!({ "path": e["path"], "until": text(&e["until"]) })).collect();
    let snapshot = k.sheet_rows("Read last snapshot", &id, "Gaps")?;
    let rows: Vec<&Value> = list(&snapshot).iter().filter(|r| !text(&r["at"]).is_empty()).collect();
    let last = rows.iter().map(|r| text(&r["at"])).max();
    let previous: Vec<&Value> = rows.iter().filter(|r| Some(text(&r["at"])) == last).map(|r| &r["dir"]).collect();

    let codeowners = owners["data"].as_str();
    let names: BTreeSet<&str> = codeowners.unwrap_or_default().split('\n').filter(|l| !l.trim().starts_with('#'))
        .flat_map(|l| l.split([' ', '\t'])).filter(|t| is_team(t)).collect();
    let mut teams = vec![];
    for (i, name) in names.iter().enumerate() {
        let (org, slug) = name[1..].split_once('/').ok_or("bad team")?;
        let answer = k.fetch("Fetch team members", "GET", &format!("https://api.github.com/orgs/{org}/teams/{slug}"), Req { auth: Some(GH), item: Some(i), soft: true, ..Default::default() })?;
        teams.push(json!({ "name": name, "members": answer["members_count"] }));
    }
    let files: Vec<&Value> = list(&tree["tree"]).iter().filter(|t| t["type"] == "blob").map(|t| &t["path"]).collect();
    let errors: Vec<Value> = list(&errors["errors"]).iter().map(|e| json!({ "line": e["line"], "kind": e["kind"] })).collect();
    Ok(json!({
        "now": k.now(),
        "settings": {
            "sensitive": k.setting_json("SENSITIVE_PATHS", json!([".github/", "infra/", "src/auth/", "src/payments/", "*.tf"]))?,
            "minTeamMembers": k.setting_json("MIN_TEAM_MEMBERS", json!(2))?, "bigGap": k.setting_json("BIG_GAP", json!(10))?,
        },
        "files": files, "truncated": tree["truncated"] == true, "codeowners": codeowners, "errors": errors, "teams": teams, "exceptions": exceptions, "previous": previous,
    }))
}

// Decide

/// One path segment against one pattern segment with * and ?.
fn fits(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n, mut star, mut mark) = (0, 0, None, 0);
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => { star = Some(p); p += 1; mark = n; }
            Some(&c) if c == '?' || c == name[n] => { p += 1; n += 1; }
            _ => match star {
                Some(s) => { p = s + 1; mark += 1; n = mark; }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// GitHub's gitignore-like rules: a slash anchors to the root, a matched directory covers what is below it, docs/* does not go deeper.
fn compile(pattern: &str) -> Glob {
    let body = pattern.strip_prefix('/').unwrap_or(pattern);
    let body = body.strip_suffix('/').unwrap_or(body);
    let anchored = pattern.starts_with('/') || body.contains('/');
    let mut segments: Vec<String> = body.split('/').map(String::from).collect();
    let shallow = anchored && segments.last().is_some_and(|s| s == "*");
    if !anchored { segments.insert(0, "**".into()); }
    Glob { segments, dir_only: pattern.ends_with('/'), shallow }
}

fn matches(rule: &Glob, parts: &[&str], i: usize, j: usize) -> bool {
    if i == rule.segments.len() { return if j == parts.len() { !rule.dir_only } else { !rule.shallow }; }
    if rule.segments[i] == "**" {
        if i == rule.segments.len() - 1 { return j < parts.len(); }
        return matches(rule, parts, i + 1, j) || (j < parts.len() && matches(rule, parts, i, j + 1));
    }
    j < parts.len() && fits(&rule.segments[i], parts[j]) && matches(rule, parts, i + 1, j + 1)
}

/// GitHub skips lines it cannot read, so ownership that looks present on screen is not there.
fn parse(codeowners: &str, errors: &[Broken]) -> Vec<Rule> {
    codeowners.split('\n').enumerate().filter_map(|(index, raw)| {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        let (line, pattern) = (index + 1, *tokens.first()?);
        if pattern.starts_with(['#', '!']) || pattern.contains('[') || errors.iter().any(|e| e.line == line) { return None; }
        let end = tokens.iter().position(|t| t.starts_with('#')).unwrap_or(tokens.len());
        Some(Rule { line, pattern: pattern.into(), owners: end - 1, used: false, glob: compile(pattern) })
    }).collect()
}

fn severity(rank: u8) -> &'static str { ["high", "medium", "low"][rank as usize] }

fn area_of(path: &str) -> String {
    let dirs: Vec<&str> = path.split('/').collect();
    let dirs = &dirs[..(dirs.len() - 1).min(2)];
    if dirs.is_empty() { "/".into() } else { dirs.join("/") + "/" }
}

fn blocked(report: &str) -> Value {
    json!({ "status": "blocked", "coverage": null, "unowned": 0, "gaps": [], "broken": [], "deadRules": [], "thinTeams": [], "target": null, "rows": [], "report": report })
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    if data.truncated { return Ok(blocked("CODEOWNERS check blocked: GitHub cut the file list short, so coverage cannot be measured.")); }
    let Some(codeowners) = &data.codeowners else { return Ok(blocked("CODEOWNERS check blocked: the CODEOWNERS file could not be read.")) };
    let mut rules = parse(codeowners, &data.errors);
    let watched: Vec<Glob> = data.settings.sensitive.iter().map(|p| compile(p)).collect();
    let excused: Vec<&Exception> = data.exceptions.iter().filter(|e| e.until.as_str() >= &data.now[..10]).collect();
    let mut areas: BTreeMap<String, Area> = BTreeMap::new();
    let mut unowned = 0u64;
    for path in &data.files {
        let parts: Vec<&str> = path.split('/').collect();
        let mut winner = None;
        for rule in &mut rules {
            if matches(&rule.glob, &parts, 0, 0) { rule.used = true; winner = Some(rule.owners); }
        }
        if winner.is_some_and(|owners| owners > 0) { continue; }
        let sensitive = watched.iter().any(|c| matches(c, &parts, 0, 0));
        // An ownerless line is a deliberate hole, accepted unless the file is sensitive.
        if winner.is_some() && !sensitive { continue; }
        if excused.iter().any(|e| path.starts_with(&e.path)) { continue; }
        unowned += 1;
        let dir = area_of(path);
        let area = areas.entry(dir.clone()).or_insert_with(|| Area { dir, files: 0, sensitive: false, example: path.clone() });
        area.files += 1;
        area.sensitive |= sensitive;
    }
    let mut ranked: Vec<(u8, Area)> = areas.into_values().map(|a| (if a.sensitive { 0 } else if a.files >= data.settings.big_gap { 1 } else { 2 }, a)).collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.files.cmp(&a.1.files)).then(a.1.dir.cmp(&b.1.dir)));
    let gaps: Vec<Value> = ranked.iter().map(|(rank, a)| json!({ "dir": a.dir, "files": a.files, "sensitive": a.sensitive, "example": a.example,
        "severity": severity(*rank), "isNew": !data.previous.contains(&a.dir) })).collect();
    let lines: Vec<&str> = codeowners.split('\n').collect();
    let broken: Vec<Value> = data.errors.iter().map(|e| json!({ "line": e.line, "text": e.line.checked_sub(1).and_then(|i| lines.get(i)).map_or("", |l| l.trim()), "kind": e.kind })).collect();
    let dead: Vec<Value> = rules.iter().filter(|r| !r.used).map(|r| json!({ "line": r.line, "pattern": r.pattern })).collect();
    let thin: Vec<&Team> = data.teams.iter().filter(|t| t.members.is_none_or(|m| m < data.settings.min_team_members)).collect();
    let total = data.files.len();
    let coverage = if total == 0 { 100.0 } else { round((total as f64 - unowned as f64) / total as f64 * 100.0, 1) };

    let mut report = vec![format!("CODEOWNERS coverage: {coverage}% of {total} files. {unowned} without an owner.")];
    if !gaps.is_empty() {
        report.extend([String::new(), "Unowned areas:".into()]);
        report.extend(gaps.iter().take(15).map(|g| format!("- [{}{}] {} ({} file(s), for example {})", text(&g["severity"]), if g["isNew"] == true { ", new" } else { "" }, text(&g["dir"]), g["files"], text(&g["example"]))));
    }
    if gaps.len() > 15 { report.push(format!("- and {} more", gaps.len() - 15)); }
    if !broken.is_empty() {
        report.extend([String::new(), "Lines GitHub ignores:".into()]);
        report.extend(broken.iter().map(|b| format!("- line {} ({}): {}", b["line"], text(&b["kind"]), text(&b["text"]))));
    }
    if !dead.is_empty() {
        report.extend([String::new(), "Patterns that match no file:".into()]);
        report.extend(dead.iter().map(|d| format!("- line {}: {}", d["line"], text(&d["pattern"]))));
    }
    if !thin.is_empty() {
        report.extend([String::new(), "Teams that cannot cover each other:".into()]);
        report.extend(thin.iter().map(|t| format!("- {}: {}", t.name, t.members.map_or("could not be read".into(), |m| format!("{m} member(s)")))));
    }
    let target = gaps.iter().find(|g| g["dir"] != "/" && (g["sensitive"] == true || g["isNew"] == true)).map(|g| json!({ "dir": g["dir"], "files": g["files"], "severity": g["severity"] }));
    let rows: Vec<Value> = gaps.iter().map(|g| json!({ "at": data.now, "dir": g["dir"], "files": g["files"], "severity": g["severity"] })).collect();
    let status = if gaps.is_empty() && broken.is_empty() && dead.is_empty() && thin.is_empty() { "ok" } else { "gaps" };
    let thin: Vec<Value> = thin.iter().map(|t| json!({ "team": t.name, "members": t.members })).collect();
    Ok(json!({ "status": status, "coverage": coverage, "unowned": unowned, "gaps": gaps, "broken": broken, "deadRules": dead, "thinTeams": thin, "target": target, "rows": rows, "report": report.join("\n") }))
}

// Act

fn suggest(commits: &[Value], dir: &str, data: &Value, min_commits: u64, min_share: f64) -> Value {
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    for c in commits {
        let login = text(&c["author"]["login"]);
        if !login.is_empty() && !login.ends_with("[bot]") { *counts.entry(login).or_default() += 1; }
    }
    let total: u64 = counts.values().sum();
    let (login, most) = counts.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map_or(("", 0), |(l, n)| (*l, *n));
    let owner = (most >= min_commits && most as f64 / total as f64 >= min_share).then(|| format!("@{login}"));
    let content = format!("{}\n/{dir} {}\n", text(&data["codeowners"]).trim_end_matches('\n'), owner.as_deref().unwrap_or("null"));
    json!({ "owner": owner, "dir": dir, "commits": most, "total": total, "branch": format!("codeowners-gap-{}", &text(&data["now"])[..10]), "content": content })
}

fn propose(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let base = api(k);
    let pulls = k.fetch("List open pull requests", "GET", &format!("{base}/pulls"), get(&[("state", "open"), ("per_page", "100")]))?;
    if out["target"].is_null() || list(&pulls).iter().any(|p| text(&p["head"]["ref"]).starts_with("codeowners-gap-")) { return Ok(()); }
    let days = k.setting_json("HISTORY_DAYS", json!(180))?.as_u64().unwrap_or(180);
    let since = DateTime::parse_from_rfc3339(text(&data["now"]))?.to_utc() - Days::new(days);
    let since = since.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let dir = text(&out["target"]["dir"]);
    let commits = k.fetch("Read recent commits", "GET", &format!("{base}/commits"), get(&[("path", dir), ("since", &since), ("per_page", "100")]))?;
    let min_commits = k.setting_json("MIN_COMMITS", json!(3))?.as_u64().unwrap_or(3);
    let min_share = k.setting_json("MIN_SHARE", json!(0.5))?.as_f64().unwrap_or(0.5);
    let s = suggest(list(&commits), dir, data, min_commits, min_share);
    let slack = channel(k);
    let Some(owner) = s["owner"].as_str() else {
        k.slack("Ask for a person to choose", &slack, &format!("No clear owner for {dir}: {} recent commit(s), at most {} by one person. Please add a line to CODEOWNERS.", s["total"], s["commits"]))?;
        return Ok(());
    };
    let question = format!("Open a pull request adding `/{dir} {owner}` to CODEOWNERS? {owner} wrote {} of the last {} commits there.", s["commits"], s["total"]);
    if !k.approval("Approve the new line", &slack, &question)? {
        let id = sheet(k);
        k.sheet_append("Log declined proposal", &id, "Runs", &["at", "status", "coverage", "detail"], &[json!({ "at": data["now"], "status": "declined", "detail": dir })])?;
        return Ok(());
    }
    let head = HEAD.get().ok_or("head commit was not read")?;
    let path = k.setting("CODEOWNERS_PATH", ".github/CODEOWNERS");
    let branch = k.setting("BRANCH", "main");
    let write = |body| Req { body: Some(body), auth: Some(GH), ..Default::default() };
    let tree = k.send("Create tree", "POST", &format!("{base}/git/trees"), write(json!({ "base_tree": head["commit"]["tree"]["sha"], "tree": [{ "path": path, "mode": "100644", "type": "blob", "content": s["content"] }] })))?;
    let commit = k.send("Create commit", "POST", &format!("{base}/git/commits"), write(json!({ "message": format!("Add owner for {dir}"), "tree": tree["sha"], "parents": [head["sha"]] })))?;
    k.send("Create branch", "POST", &format!("{base}/git/refs"), write(json!({ "ref": format!("refs/heads/{}", text(&s["branch"])), "sha": commit["sha"] })))?;
    k.send("Open pull request", "POST", &format!("{base}/pulls"), write(json!({ "title": format!("Add CODEOWNERS entry for {dir}"), "head": s["branch"], "base": branch,
        "body": format!("This area had no owner. {owner} wrote most of its recent commits. Change the owner here if that is wrong.") })))?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let slack = channel(k);
    let id = sheet(k);
    if out["status"] == "ok" {
        k.sheet_append("Log clean run", &id, "Runs", &["at", "status", "coverage", "detail"], &[json!({ "at": data["now"], "status": "ok", "coverage": out["coverage"] })])?;
    } else if out["status"] == "blocked" {
        k.slack("Warn check blocked", &slack, text(&out["report"]))?;
    } else {
        k.slack("Post report", &slack, text(&out["report"]))?;
        k.sheet_append("Record snapshot", &id, "Gaps", &["at", "dir", "files", "severity"], list(&out["rows"]))?;
        propose(k, data, out)?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
