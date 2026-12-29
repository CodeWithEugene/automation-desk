//! Weekly stale feature flag review for LaunchDarkly: issues for code removal, approved archiving. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const LD: &str = "header:Authorization:LAUNCHDARKLY_TOKEN";
const GH: &str = "bearer:GITHUB_TOKEN";
const API: &str = "https://app.launchdarkly.com/api/v2";
const PREFIX: &str = "Remove feature flag: ";
const DECISIONS: [&str; 3] = ["at", "key", "decision"];
const DAY: i64 = 86_400_000;

#[derive(Deserialize)]
struct Input { now: String, settings: Settings, flags: Vec<Flag>, statuses: Vec<Status>, scanned: bool, refs: Vec<Code>, tracked: Vec<String>, exceptions: Vec<Exception>, people: Vec<Person>, declined: Vec<Declined>, total: usize }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_age_days: i64, quiet_days: i64, long_lived_days: i64, ask_again_days: i64, max_issues: usize, max_archive: usize, keep_tags: Vec<String> }
#[derive(Deserialize)]
struct Flag { key: String, temporary: bool, tags: Vec<String>, created: i64, email: Option<String>, on: bool, changed: i64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status { key: String, status: String, last_requested: Option<String> }
#[derive(Deserialize)]
struct Code { key: String, files: u64, repos: Vec<String> }
#[derive(Deserialize)]
struct Exception { key: String, until: String }
#[derive(Deserialize)]
struct Person { email: String, github: String }
#[derive(Deserialize)]
struct Declined { key: String, at: String }

struct Removal<'a> { flag: &'a Flag, age: i64, status: &'a str, code: &'a Code }
enum Verdict<'a> { Keep(&'static str), Remove(Removal<'a>), Archive(Value), Investigate(String) }

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn project(k: &Kit) -> String { k.setting("LD_PROJECT", "default") }
fn environment(k: &Kit) -> String { k.setting("LD_ENVIRONMENT", "production") }
fn channel(k: &Kit) -> String { k.setting("SLACK_CHANNEL", "#engineering") }
fn issues_url(k: &Kit) -> String { format!("https://api.github.com/repos/{}/issues", k.setting("GITHUB_REPO", "acme/shop")) }
fn get<'a>(query: &'a [(&'a str, &'a str)], auth: &'a str) -> Req<'a> { Req { query, auth: Some(auth), ..Default::default() } }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let env = environment(k);
    let project = project(k);
    let query = [("env", env.as_str()), ("summary", "1"), ("sort", "creationDate"), ("limit", "100")];
    let listed = k.fetch("List flags", "GET", &format!("{API}/flags/{project}"), get(&query, LD))?;
    let flags: Vec<Value> = list(&listed["items"]).iter().map(|f| {
        let live = &f["environments"][env.as_str()];
        json!({ "key": f["key"], "temporary": f["temporary"] == true, "tags": list(&f["tags"]), "created": f["creationDate"], "email": f["_maintainer"]["email"],
            "on": live["on"] == true, "changed": if live["lastModified"].is_null() { &f["creationDate"] } else { &live["lastModified"] } })
    }).collect();
    let answer = k.fetch("Read flag statuses", "GET", &format!("{API}/flag-statuses/{project}/{env}"), get(&[], LD))?;
    let statuses: Vec<Value> = list(&answer["items"]).iter()
        .map(|x| json!({ "key": text(&x["_links"]["parent"]["href"]).rsplit('/').next(), "status": x["name"], "lastRequested": x["lastRequested"] })).collect();
    let stats = k.fetch("Read code references", "GET", &format!("{API}/code-refs/statistics/{project}"), get(&[], LD))?;
    let refs: Vec<Value> = stats["flags"].as_object().map(|flags| flags.iter().map(|(key, repos)| {
        let files: u64 = list(repos).iter().filter_map(|r| r["fileCount"].as_u64()).sum();
        let names: Vec<&Value> = list(repos).iter().filter(|r| r["fileCount"].as_u64().is_some_and(|n| n > 0)).map(|r| &r["name"]).collect();
        json!({ "key": key, "files": files, "repos": names })
    }).collect()).unwrap_or_default();
    let url = issues_url(k);
    let found = k.fetch("Find cleanup issues", "GET", &url, get(&[("labels", "flag-cleanup"), ("state", "all"), ("per_page", "100")], GH))?;
    let tracked: Vec<&str> = list(&found).iter().filter_map(|x| text(&x["title"]).strip_prefix(PREFIX)).collect();
    let id = sheet(k);
    let agreed = k.sheet_rows("Read exceptions", &id, "Exceptions")?;
    let exceptions: Vec<Value> = list(&agreed).iter().filter(|e| !text(&e["key"]).is_empty()).map(|e| json!({ "key": e["key"], "until": text(&e["until"]) })).collect();
    let known = k.sheet_rows("Read people", &id, "People")?;
    let people: Vec<Value> = list(&known).iter().filter(|p| !text(&p["email"]).is_empty() && !text(&p["github"]).is_empty()).map(|p| json!({ "email": p["email"], "github": p["github"] })).collect();
    let earlier = k.sheet_rows("Read earlier decisions", &id, "Decisions")?;
    let declined: Vec<Value> = list(&earlier).iter().filter(|d| d["decision"] == "declined").map(|d| json!({ "key": d["key"], "at": d["at"] })).collect();
    let settings = json!({
        "minAgeDays": k.setting_json("MIN_AGE_DAYS", json!(30))?, "quietDays": k.setting_json("QUIET_DAYS", json!(30))?, "longLivedDays": k.setting_json("LONG_LIVED_DAYS", json!(180))?,
        "askAgainDays": k.setting_json("ASK_AGAIN_DAYS", json!(90))?, "maxIssues": k.setting_json("MAX_ISSUES", json!(5))?, "maxArchive": k.setting_json("MAX_ARCHIVE", json!(5))?,
        "keepTags": k.setting_json("KEEP_TAGS", json!(["permanent", "kill-switch"]))?,
    });
    let total = listed["totalCount"].as_u64().unwrap_or(flags.len() as u64);
    Ok(json!({ "now": k.now(), "settings": settings, "flags": flags, "statuses": statuses, "scanned": !refs.is_empty(), "refs": refs, "tracked": tracked,
        "exceptions": exceptions, "people": people, "declined": declined, "total": total }))
}

// Decide

fn millis(at: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(at)?.timestamp_millis()) }

/// Where one flag goes.
fn judge<'a>(flag: &'a Flag, data: &'a Input, now: i64, state: Option<&'a Status>, code: Option<&'a Code>, excused: bool, refused: bool) -> Result<Verdict<'a>> {
    let settings = &data.settings;
    let days = |then: i64| (now - then).div_euclid(DAY);
    let age = days(flag.created);
    let seen = match state.and_then(|s| s.last_requested.as_deref()) { Some(at) => Some(days(millis(at)?)), None => None };
    let status = state.map_or("", |s| s.status.as_str());
    if excused { return Ok(Verdict::Keep("excepted")); }
    if !flag.temporary || flag.tags.iter().any(|t| settings.keep_tags.contains(t)) { return Ok(Verdict::Keep("permanent")); }
    if age < settings.min_age_days { return Ok(Verdict::Keep("young")); }
    if status != "inactive" && status != "launched" {
        if status == "active" && age >= settings.long_lived_days { return Ok(Verdict::Investigate(format!("temporary flag still in active use after {age} days"))); }
        return Ok(Verdict::Keep("inUse"));
    }
    if let Some(code) = code.filter(|c| c.files > 0) {
        if data.tracked.contains(&flag.key) { return Ok(Verdict::Keep("tracked")); }
        return Ok(Verdict::Remove(Removal { flag, age, status, code }));
    }
    if !data.scanned { return Ok(Verdict::Investigate("no code reference data, so nothing proves the flag is unused".into())); }
    if status == "launched" { return Ok(Verdict::Investigate("still requested, but no scanned repository mentions it".into())); }
    if let Some(seen) = seen.filter(|s| *s < settings.quiet_days) { return Ok(Verdict::Investigate(format!("no references, yet requested {seen} day(s) ago"))); }
    if days(flag.changed) < settings.quiet_days { return Ok(Verdict::Keep("waiting")); }
    if refused { return Ok(Verdict::Keep("declined")); }
    Ok(Verdict::Archive(json!({ "key": flag.key, "age": age, "seen": seen })))
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let now = millis(&data.now)?;
    let today = &data.now[..10];
    let status: BTreeMap<&str, &Status> = data.statuses.iter().map(|s| (s.key.as_str(), s)).collect();
    let used: BTreeMap<&str, &Code> = data.refs.iter().map(|r| (r.key.as_str(), r)).collect();
    let logins: BTreeMap<&str, &str> = data.people.iter().map(|p| (p.email.as_str(), p.github.as_str())).collect();
    let excused: BTreeSet<&str> = data.exceptions.iter().filter(|e| e.until.as_str() >= today).map(|e| e.key.as_str()).collect();
    let mut refused: BTreeSet<&str> = BTreeSet::new();
    for d in &data.declined {
        if (now - millis(&d.at)?).div_euclid(DAY) < data.settings.ask_again_days { refused.insert(&d.key); }
    }
    let mut kept: BTreeMap<&str, u64> = ["excepted", "permanent", "young", "inUse", "waiting", "declined", "tracked"].into_iter().map(|k| (k, 0)).collect();
    let (mut remove, mut archive, mut investigate) = (vec![], Vec::<Value>::new(), Vec::<Value>::new());
    // Oldest first, so the caps take the longest-standing debt.
    let mut flags: Vec<&Flag> = data.flags.iter().collect();
    flags.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.key.cmp(&b.key)));
    for flag in flags {
        let key = flag.key.as_str();
        match judge(flag, &data, now, status.get(key).copied(), used.get(key).copied(), excused.contains(key), refused.contains(key))? {
            Verdict::Remove(f) => remove.push(f),
            Verdict::Archive(f) => archive.push(f),
            Verdict::Investigate(why) => investigate.push(json!({ "key": key, "why": why })),
            Verdict::Keep(bucket) => *kept.entry(bucket).or_default() += 1,
        }
    }
    let issues: Vec<Value> = remove.iter().take(data.settings.max_issues).map(|f| {
        let body = format!("The flag `{}` is {} in production (targeting {}), {} days after it was created. It is referenced in {} file(s) in {}.\n\nKeep the branch production serves, delete the other one and the flag check. Archive the flag once the change is deployed.",
            f.flag.key, f.status, if f.flag.on { "on" } else { "off" }, f.age, f.code.files, f.code.repos.join(", "));
        let assignees: Vec<&str> = f.flag.email.as_deref().and_then(|e| logins.get(e)).into_iter().copied().collect();
        json!({ "key": f.flag.key, "title": format!("{PREFIX}{}", f.flag.key), "body": body, "assignees": assignees })
    }).collect();
    let truncated = data.total > data.flags.len();
    let mut lines = vec![format!("Feature flag review: {} to remove from code, {} ready to archive, {} to look into.", remove.len(), archive.len(), investigate.len())];
    if !remove.is_empty() {
        lines.extend([String::new(), "Remove from code:".into()]);
        lines.extend(remove.iter().map(|f| format!("- {}: {}, {} file(s), {} days old", f.flag.key, f.status, f.code.files, f.age)));
    }
    if !archive.is_empty() {
        lines.extend([String::new(), "Ready to archive:".into()]);
        lines.extend(archive.iter().map(|f| format!("- {}: {}", text(&f["key"]), f["seen"].as_i64().map_or("never requested".into(), |s| format!("last requested {s} days ago")))));
    }
    if !investigate.is_empty() {
        lines.extend([String::new(), "Look into:".into()]);
        lines.extend(investigate.iter().map(|f| format!("- {}: {}", text(&f["key"]), text(&f["why"]))));
    }
    if truncated { lines.extend([String::new(), format!("Only the oldest {} of {} flags were read.", data.flags.len(), data.total)]); }
    let status = if remove.is_empty() && archive.is_empty() && investigate.is_empty() && !truncated { "clean" } else { "action" };
    let removed: Vec<&str> = remove.iter().map(|f| f.flag.key.as_str()).collect();
    archive.truncate(data.settings.max_archive);
    Ok(json!({ "status": status, "remove": removed, "issues": issues, "archive": archive, "investigate": investigate, "kept": kept, "truncated": truncated, "report": lines.join("\n") }))
}

// Act

fn decisions(k: &mut Kit, data: &Value, step: &str, keys: &[&str], decision: &str) -> Result<()> {
    if keys.is_empty() { return Ok(()); }
    let rows: Vec<Value> = keys.iter().map(|key| json!({ "at": data["now"], "key": key, "decision": decision })).collect();
    let id = sheet(k);
    k.sheet_append(step, &id, "Decisions", &DECISIONS, &rows)?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let id = sheet(k);
    let slack = channel(k);
    k.sheet_append("Log run", &id, "Runs", &["at", "remove", "archive", "investigate"],
        &[json!({ "at": data["now"], "remove": list(&out["remove"]).len(), "archive": list(&out["archive"]).len(), "investigate": list(&out["investigate"]).len() })])?;
    if out["status"] == "action" { k.slack("Post report", &slack, text(&out["report"]))?; }
    let url = issues_url(k);
    for issue in list(&out["issues"]) {
        let body = json!({ "title": issue["title"], "body": issue["body"], "labels": ["flag-cleanup"], "assignees": issue["assignees"] });
        k.send("Open cleanup issue", "POST", &url, Req { body: Some(body), auth: Some(GH), ..Default::default() })?;
    }
    let opened: Vec<&str> = list(&out["issues"]).iter().map(|i| text(&i["key"])).collect();
    decisions(k, data, "Log opened issues", &opened, "issue")?;
    let keys: Vec<&str> = list(&out["archive"]).iter().map(|f| text(&f["key"])).collect();
    if keys.is_empty() { return Ok(()); }
    let question = format!("Archive these flags? No scanned code mentions them and nothing has requested them recently: {}", keys.join(", "));
    if !k.approval("Approve archiving", &slack, &question)? { return decisions(k, data, "Log declined", &keys, "declined"); }
    let (project, env) = (project(k), environment(k));
    let (mut archived, mut left) = (vec![], vec![]);
    for (i, &key) in keys.iter().enumerate() {
        let answer = k.fetch("Recheck status", "GET", &format!("{API}/flag-statuses/{project}/{env}/{key}"), Req { auth: Some(LD), item: Some(i), soft: true, ..Default::default() })?;
        if answer["name"] == "inactive" { archived.push(key); } else { left.push(key); }
    }
    let headers = [("content-type", "application/json; domain-model=launchdarkly.semanticpatch")];
    for key in &archived {
        let body = json!({ "instructions": [{ "kind": "archiveFlag" }] });
        k.send("Archive flag", "PATCH", &format!("{API}/flags/{project}/{key}"), Req { body: Some(body), headers: &headers, auth: Some(LD), ..Default::default() })?;
    }
    decisions(k, data, "Log archived", &archived, "archived")?;
    if !left.is_empty() { k.slack("Report flags left alone", &slack, &format!("Not archived, because the status is no longer inactive or could not be read: {}", left.join(", ")))?; }
    Ok(())
}

adesk::automation!(build_input, run, act);
