//! Work out the next version from commits and keep a release pull request. See ../README.md.
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::HashSet;

const LOG_COLUMNS: [&str; 5] = ["loggedAt", "repo", "head", "outcome", "detail"];
const AUTH: Option<&str> = Some("bearer:GITHUB_TOKEN");
const BRANCH: &str = "release/next";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { repo: String, last_tag: String, manifest: String, commits: Vec<Commit>, files: Vec<File>, release_pr: Option<Pr>, branch_commits: Vec<String>, settings: Settings }
#[derive(Deserialize)]
struct Commit { sha: String, message: String }
#[derive(Deserialize)]
struct File { filename: String, status: String, previous: Option<String> }
#[derive(Deserialize)]
struct Pr { number: i64, title: String, body: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { public_paths: Vec<String> }

struct Parsed { sha: String, header: String, kind: String, subject: String, breaking: bool, level: u8, conventional: bool, release_as: Option<String> }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn list(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }

fn log_row(k: &mut Kit, step: &str, data: &Value, outcome: &str, detail: &str) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "Versions", &LOG_COLUMNS, &[json!({ "loggedAt": data["now"], "repo": data["repo"], "head": data["head"], "outcome": outcome, "detail": detail })])?;
    Ok(())
}

fn semver(v: &str) -> Option<[u64; 3]> {
    let parts: Vec<&str> = v.strip_prefix('v').unwrap_or(v).split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) { return None; }
    Some([parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?])
}

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let event = k.event("Push to main")?;
    let now = k.now();
    let repo = event["repository"]["full_name"].as_str().ok_or("no repository")?;
    let head = event["after"].as_str().ok_or("no head")?;
    let main_branch = k.setting("MAIN_BRANCH", "main");
    let mut data = json!({ "now": now, "repo": repo, "head": head });
    let message = event["head_commit"]["message"].as_str().unwrap_or("");
    if event["ref"] != format!("refs/heads/{main_branch}") || message.starts_with("chore(release): ") {
        log_row(k, "Log ignored push", &data, "ignored", "not a normal push to the main branch")?;
        k.stop("Not a normal push to the main branch");
    }
    let base = format!("https://api.github.com/repos/{repo}");
    let get = || Req { auth: AUTH, ..Default::default() };
    let tags = k.fetch("List tags", "GET", &format!("{base}/tags?per_page=100"), get())?;
    let Some(last) = list(&tags).filter_map(|t| t["name"].as_str()).filter(|t| semver(t).is_some()).max_by_key(|t| semver(t)) else {
        let channel = k.setting("SLACK_CHANNEL", "#releases");
        k.slack("Ask for a first tag", &channel, &format!("{repo}: no version tag yet. Tag the current release once, for example v0.1.0."))?;
        k.stop("No version tag");
    };
    let diff = k.fetch("Compare since last tag", "GET", &format!("{base}/compare/{last}...{head}?per_page=250"), get())?;
    let manifest = k.fetch("Fetch package.json", "GET", &format!("{base}/contents/package.json?ref={head}"), Req { headers: &[("accept", "application/vnd.github.raw+json")], ..get() })?;
    let owner = repo.split('/').next().unwrap_or("");
    let pulls = k.fetch("Find release pull request", "GET", &format!("{base}/pulls?state=open&head={owner}:{BRANCH}"), get())?;
    let pr = list(&pulls).next();
    let on_branch = match pr {
        Some(p) => k.fetch("Fetch release branch commits", "GET", &format!("{base}/pulls/{}/commits?per_page=100", p["number"]), get())?,
        None => json!([]),
    };
    let refs = k.fetch("Look for release branch", "GET", &format!("{base}/git/matching-refs/heads/{BRANCH}"), get())?;
    data["lastTag"] = json!(last);
    data["manifest"] = json!(manifest["data"].as_str().unwrap_or(""));
    data["commits"] = list(&diff["commits"]).map(|c| json!({ "sha": c["sha"], "message": c["commit"]["message"] })).collect();
    data["files"] = list(&diff["files"]).map(|f| json!({ "filename": f["filename"], "status": f["status"], "previous": f["previous_filename"] })).collect();
    data["releasePr"] = pr.map(|p| json!({ "number": p["number"], "title": p["title"], "body": p["body"].as_str().unwrap_or("") })).unwrap_or(Value::Null);
    data["branchCommits"] = list(&on_branch).map(|c| json!(c["commit"]["message"].as_str().unwrap_or("").split('\n').next())).collect();
    data["branchExists"] = json!(list(&refs).any(|r| r["ref"] == format!("refs/heads/{BRANCH}")));
    data["settings"] = json!({ "publicPaths": k.setting_json("PUBLIC_PATHS", json!(["src/api/"]))? });
    Ok(data)
}

// Decide

/// Splits `type(scope)!: subject` into (type, breaking mark, subject).
fn header_parts(header: &str) -> Option<(&str, bool, &str)> {
    let end = header.find(|c: char| !c.is_ascii_alphabetic())?;
    if end == 0 { return None; }
    let mut rest = &header[end..];
    if rest.starts_with('(') { rest = &rest[rest.find(')')? + 1..]; }
    let bang = rest.starts_with('!');
    if bang { rest = &rest[1..]; }
    let subject = rest.strip_prefix(": ")?;
    (!subject.is_empty()).then_some((&header[..end], bang, subject))
}

fn parse(c: &Commit) -> Parsed {
    let mut lines = c.message.split('\n');
    let header = lines.next().unwrap_or("");
    let rest: Vec<&str> = lines.collect();
    let m = header_parts(header);
    let kind = m.map(|x| x.0.to_lowercase()).unwrap_or_default();
    let breaking = m.is_some_and(|x| x.1) || rest.iter().any(|l| l.starts_with("BREAKING CHANGE: ") || l.starts_with("BREAKING-CHANGE: "));
    let revert = header.starts_with("Revert \"") && header.ends_with('"');
    // 3 breaking, 2 feature, 1 fix, 0 nothing to release.
    let level = if breaking { 3 } else if kind == "feat" { 2 } else { u8::from(["fix", "perf", "revert"].contains(&kind.as_str()) || revert) };
    let release_as = rest.iter().filter_map(|l| l.strip_prefix("Release-As: ")).map(str::trim).find(|v| !v.is_empty()).map(String::from);
    Parsed { sha: c.sha.chars().take(7).collect(), header: header.into(), subject: m.map(|x| x.2.to_string()).unwrap_or_default(), kind, breaking, level, conventional: m.is_some() || revert, release_as }
}

/// Drops a trailing " (#12)".
fn bare(h: &str) -> &str {
    let Some((head, tail)) = h.rsplit_once(" (#") else { return h };
    match tail.strip_suffix(')') { Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head, _ => h }
}

fn without_reverted(items: Vec<Parsed>) -> Vec<Parsed> {
    let mut gone: HashSet<usize> = HashSet::new();
    for (i, c) in items.iter().enumerate() {
        let target = c.header.strip_prefix("Revert \"").and_then(|t| t.strip_suffix('"')).or_else(|| (c.kind == "revert").then_some(c.subject.as_str()));
        let Some(target) = target else { continue };
        if let Some(j) = (0..i).find(|&j| !gone.contains(&j) && bare(&items[j].header) == bare(target)) { gone.extend([i, j]); }
    }
    items.into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, c)| c).collect()
}

/// Before 1.0.0 a breaking change moves the minor number.
fn bump([major, minor, patch]: [u64; 3], level: u8) -> String {
    if level == 3 && major > 0 { return format!("{}.0.0", major + 1); }
    if level >= 2 { return format!("{major}.{}.0", minor + 1); }
    format!("{major}.{minor}.{}", patch + 1)
}

/// Byte range of the version value in `"version": "x"`.
fn version_span(text: &str) -> Option<(usize, usize)> {
    for (at, key) in text.match_indices("\"version\"") {
        let rest = text[at + key.len()..].trim_start();
        let Some(value) = rest.strip_prefix(':').and_then(|r| r.trim_start().strip_prefix('"')) else { continue };
        let start = text.len() - value.len();
        if let Some(len) = value.find('"') { return Some((start, start + len)); }
    }
    None
}

fn done(repo: &str, status: &str, detail: String) -> Value {
    json!({ "status": status, "detail": detail, "needsConfirm": false, "normal": null, "breaking": null, "warnings": [], "message": format!("{repo}: {detail}") })
}

fn option(v: &str, d: &Input, items: &[Parsed], warnings: &[String], span: (usize, usize)) -> Value {
    let mut parts = vec![format!("Releases {v} (last tag {}). Merge to accept, then tag the merge commit.", d.last_tag)];
    let groups: [(&str, fn(&Parsed) -> bool); 3] = [("Breaking changes", |c| c.breaking), ("Features", |c| !c.breaking && c.level == 2), ("Fixes", |c| !c.breaking && c.level == 1)];
    for (title, pick) in groups {
        let chosen: Vec<String> = items.iter().filter(|c| pick(c)).map(|c| format!("- {} ({})", c.header, c.sha)).collect();
        if !chosen.is_empty() { parts.push(format!("## {title}\n{}", chosen.join("\n"))); }
    }
    if !warnings.is_empty() { parts.push(format!("## Check before merging\n{}", warnings.iter().map(|w| format!("- {w}")).collect::<Vec<_>>().join("\n"))); }
    let manifest = format!("{}{v}{}", &d.manifest[..span.0], &d.manifest[span.1..]);
    json!({ "version": v, "title": format!("chore(release): {v}"), "body": parts.join("\n\n"), "manifest": manifest })
}

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let repo = d.repo.as_str();
    let tag = d.last_tag.as_str();
    let last = semver(tag).ok_or("the last tag is not a version")?;
    let Some(span) = version_span(&d.manifest) else { return Ok(done(repo, "blocked", "package.json has no version field".into())) };
    let current = &d.manifest[span.0..span.1];
    if semver(current).is_some_and(|v| v > last) { return Ok(done(repo, "none", format!("version {current} is already in package.json and waits for its tag"))); }
    // The release branch is rewritten, so hand-made commits on it must not be lost.
    let manual = d.branch_commits.iter().filter(|m| !m.starts_with("chore(release): ")).count();
    if manual > 0 {
        let number = d.release_pr.as_ref().map_or(0, |p| p.number);
        return Ok(done(repo, "blocked", format!("release pull request #{number} has {manual} hand-made commit(s); merge or remove them first")));
    }
    let items = without_reverted(d.commits.iter().map(parse).collect());
    let level = items.iter().map(|c| c.level).max().unwrap_or(0);
    let forced = items.iter().filter_map(|c| c.release_as.as_deref()).next_back();
    let mut warnings: Vec<String> = vec![];
    let mut version = (level > 0).then(|| bump(last, level));
    if let Some(f) = forced {
        if semver(f).is_some_and(|v| v > last) { version = Some(f.into()); }
        else { warnings.push(format!("Release-As {f} is not newer than {tag} and was ignored")); }
    }
    let Some(version) = version else { return Ok(done(repo, "none", format!("no releasable commits since {tag}"))) };
    let odd: Vec<&str> = items.iter().filter(|c| !c.conventional).map(|c| c.sha.as_str()).collect();
    if !odd.is_empty() { warnings.push(format!("{} commit(s) are not Conventional Commits and did not count: {}", odd.len(), odd.iter().take(3).copied().collect::<Vec<_>>().join(", "))); }
    // A public file removed or renamed usually breaks callers, whatever the message says.
    let gone: Vec<&str> = d.files.iter().filter(|f| ["removed", "renamed"].contains(&f.status.as_str())).map(|f| f.previous.as_deref().unwrap_or(&f.filename))
        .filter(|name| d.settings.public_paths.iter().any(|p| name.starts_with(p))).collect();
    let would_be = bump(last, 3);
    let confirm = !gone.is_empty() && level < 3 && forced.is_none() && would_be != version;
    let normal = option(&version, &d, &items, &warnings, span);
    let breaking = if confirm { option(&would_be, &d, &items, &warnings, span) } else { Value::Null };
    if let Some(pr) = &d.release_pr {
        if [&normal, &breaking].iter().any(|o| o["title"] == pr.title.as_str() && o["body"] == pr.body.as_str()) {
            return Ok(done(repo, "none", format!("release pull request #{} is up to date", pr.number)));
        }
    }
    let message = if confirm {
        format!("{repo}: the commits say {version}, but public files were removed or renamed: {}.\nRelease it as {would_be} (breaking) instead? No keeps {version}.", gone.iter().take(5).copied().collect::<Vec<_>>().join(", "))
    } else { format!("{repo}: release pull request for {version} is ready.") };
    Ok(json!({ "status": "write", "detail": format!("{tag} to {version}"), "needsConfirm": confirm, "normal": normal, "breaking": breaking, "warnings": warnings, "message": message }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#releases");
    let message = out["message"].as_str().unwrap_or("");
    let detail = out["detail"].as_str().unwrap_or("");
    if out["status"] == "blocked" {
        k.slack("Report blocked release", &channel, message)?;
        return log_row(k, "Log blocked", data, "blocked", detail);
    }
    if out["status"] == "none" { return log_row(k, "Log nothing to do", data, "none", detail); }
    let mut chosen = &out["normal"];
    if out["needsConfirm"] == true && k.approval("Confirm the version", &channel, message)? { chosen = &out["breaking"]; }
    let repo = data["repo"].as_str().unwrap_or("");
    let base = format!("https://api.github.com/repos/{repo}");
    let send = |k: &mut Kit, step: &str, method: &str, path: &str, body: Value| k.send(step, method, &format!("{base}{path}"), Req { body: Some(body), auth: AUTH, ..Default::default() });
    let tree = send(k, "Create tree", "POST", "/git/trees", json!({ "base_tree": data["head"], "tree": [{ "path": "package.json", "mode": "100644", "type": "blob", "content": chosen["manifest"] }] }))?;
    let commit = send(k, "Create commit", "POST", "/git/commits", json!({ "message": chosen["title"], "tree": tree["sha"], "parents": [data["head"]] }))?;
    if data["branchExists"] == true {
        send(k, "Move release branch", "PATCH", &format!("/git/refs/heads/{BRANCH}"), json!({ "sha": commit["sha"], "force": true }))?;
    } else {
        send(k, "Create release branch", "POST", "/git/refs", json!({ "ref": format!("refs/heads/{BRANCH}"), "sha": commit["sha"] }))?;
    }
    let mut text = json!({ "title": chosen["title"], "body": chosen["body"] });
    if data["releasePr"].is_object() {
        send(k, "Update release pull request", "PATCH", &format!("/pulls/{}", data["releasePr"]["number"]), text)?;
    } else {
        text["head"] = json!(BRANCH);
        text["base"] = json!(k.setting("MAIN_BRANCH", "main"));
        send(k, "Open release pull request", "POST", "/pulls", text)?;
    }
    let version = chosen["version"].as_str().unwrap_or("");
    k.slack("Tell the team", &channel, &format!("{repo}: release pull request for {version} is ready to review."))?;
    log_row(k, "Log proposal", data, "proposed", version)
}

adesk::automation!(build_input, run, act);
