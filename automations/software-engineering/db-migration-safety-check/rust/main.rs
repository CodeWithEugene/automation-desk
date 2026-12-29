//! Database migration safety check for pull requests. See ../README.md.
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const GH: &str = "bearer:GITHUB_TOKEN";
const COLUMNS: [&str; 5] = ["at", "pr", "sha", "decision", "rules"];
const TABLE_SQL: &str = "SELECT lower(CASE WHEN n.nspname = 'public' THEN c.relname ELSE n.nspname || '.' || c.relname END) AS name, c.reltuples::bigint AS rows \
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'm') AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast') ORDER BY 1";
const INDEX_SQL: &str = "SELECT lower(CASE WHEN schemaname = 'public' THEN indexname ELSE schemaname || '.' || indexname END) AS index, \
lower(CASE WHEN schemaname = 'public' THEN tablename ELSE schemaname || '.' || tablename END) AS table \
FROM pg_indexes WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1";
const VOLATILE: [&str; 6] = ["random", "clock_timestamp", "gen_random_uuid", "uuid_generate_v4", "nextval", "timeofday"];

/// Kind, reason and safer way for each rule.
fn rule(name: &str) -> (&'static str, &'static str, &'static str) {
    match name {
        "edited-migration" => ("breaking", "a migration that already exists was changed or removed, so databases that ran it will differ", "add a new migration instead"),
        "concurrently-in-transaction" => ("breaking", "CONCURRENTLY cannot run inside a transaction", "run it outside BEGIN and COMMIT"),
        "drop-table" => ("breaking", "dropping a table destroys its data", "stop all reads and writes first and keep a backup"),
        "drop-column" => ("breaking", "dropping a column destroys data and breaks running code that selects it", "remove the code first, drop in a later release"),
        "rename" => ("breaking", "running code still uses the old name", "add the new name, move the code, then remove the old one"),
        "truncate" => ("breaking", "TRUNCATE destroys every row", "delete in batches, or confirm the data is disposable"),
        "write-without-where" => ("lock", "an UPDATE or DELETE without WHERE rewrites the whole table in one transaction", "work in batches with a WHERE clause"),
        "index-not-concurrent" => ("lock", "building an index blocks writes until it finishes", "use CREATE INDEX CONCURRENTLY"),
        "drop-index-not-concurrent" => ("lock", "dropping an index takes an exclusive lock", "use DROP INDEX CONCURRENTLY"),
        "required-column" => ("breaking", "NOT NULL without a default fails when rows exist and breaks old inserts", "add it nullable, backfill, then enforce"),
        "volatile-default" => ("lock", "a volatile default rewrites the table under an exclusive lock", "add the column without a default, then backfill in batches"),
        "type-change" => ("lock", "changing a type usually rewrites the table and its indexes under an exclusive lock", "add a new column and backfill"),
        "set-not-null" => ("lock", "SET NOT NULL scans the table under an exclusive lock", "add CHECK (col IS NOT NULL) NOT VALID, VALIDATE it, then SET NOT NULL"),
        "constraint-without-not-valid" => ("lock", "adding the constraint scans the table while blocking writes", "add it NOT VALID, then VALIDATE CONSTRAINT"),
        "unique-without-index" => ("lock", "the index is built while the table is locked", "CREATE UNIQUE INDEX CONCURRENTLY, then ADD CONSTRAINT USING INDEX"),
        _ => ("lock", "VACUUM FULL, CLUSTER and plain REINDEX lock the table while rewriting it", "use REINDEX CONCURRENTLY or an online repack tool"),
    }
}

#[derive(Deserialize)]
struct Input { pr: Pr, settings: Settings, files: Vec<File>, tables: Vec<Table>, indexes: Vec<Index>, approved: bool }
#[derive(Deserialize)]
struct Pr { repo: String, number: u64, sha: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { small_rows: i64 }
#[derive(Deserialize)]
struct File { path: String, status: String, sql: Option<String> }
#[derive(Deserialize)]
struct Table { name: String, rows: i64 }
#[derive(Deserialize)]
struct Index { index: String, table: String }

struct Statement { line: usize, tokens: Vec<String> }

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn api(k: &Kit, repo: &str) -> String { format!("{}/repos/{repo}", k.setting("GITHUB_API", "https://api.github.com")) }

// Collect

fn status(k: &mut Kit, step: &str, repo: &str, sha: &str, state: &str, description: &str) -> Result<()> {
    let url = format!("{}/statuses/{sha}", api(k, repo));
    k.send(step, "POST", &url, Req { body: Some(json!({ "state": state, "context": "migration-safety", "description": description })), auth: Some(GH), ..Default::default() })?;
    Ok(())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Pull request webhook")?;
    let pr = &body["pull_request"];
    let action = text(&body["action"]);
    if !["opened", "synchronize", "reopened", "ready_for_review"].contains(&action) || pr["draft"] == true || pr["state"] == "closed" { k.stop("Nothing to check for this event"); }
    let (repo, sha, number) = (text(&body["repository"]["full_name"]), text(&pr["head"]["sha"]), pr["number"].as_u64().ok_or("no pull request number")?);
    let base = api(k, repo);
    let changed = k.fetch("List changed files", "GET", &format!("{base}/pulls/{number}/files"), Req { query: &[("per_page", "100")], auth: Some(GH), ..Default::default() })?;
    let folder = k.setting("MIGRATIONS_PATH", "db/migrations/");
    let wanted: Vec<&Value> = list(&changed).iter().filter(|f| text(&f["filename"]).starts_with(&folder) && text(&f["filename"]).ends_with(".sql")).collect();
    if wanted.is_empty() {
        status(k, "Pass pull requests without migrations", repo, sha, "success", "No migrations changed.")?;
        k.stop("No migrations changed");
    }
    let mut files = vec![];
    for (i, f) in wanted.iter().enumerate() {
        let path = text(&f["filename"]);
        let url = format!("{base}/contents/{}", path.split('/').map(encode).collect::<Vec<_>>().join("/"));
        let headers = [("accept", "application/vnd.github.raw+json")];
        let answer = k.fetch("Fetch migration", "GET", &url, Req { query: &[("ref", sha)], headers: &headers, auth: Some(GH), item: Some(i), soft: true, ..Default::default() })?;
        let sql = answer["data"].as_str();
        // A removed file has nothing to read. Any other unreadable file stops the run.
        if sql.is_none() && f["status"] != "removed" { return Err(format!("Could not read {path}").into()); }
        files.push(json!({ "path": path, "status": f["status"], "sql": sql }));
    }
    let tables = k.sql_rows("Read table sizes", TABLE_SQL, &[])?;
    let indexes = k.sql_rows("Read index owners", INDEX_SQL, &[])?;
    let id = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let earlier = k.sheet_rows("Read earlier decisions", &id, "Checks")?;
    let approved = list(&earlier).iter().any(|r| r["sha"] == sha && r["decision"] == "approved");
    Ok(json!({ "now": k.now(), "pr": { "repo": repo, "number": number, "sha": sha }, "settings": { "smallRows": k.setting_json("SMALL_ROWS", json!(10000))? },
        "files": files, "tables": tables, "indexes": indexes, "approved": approved }))
}

// Decide

/// The length of a `$tag$` opener at the start of `s`, if there is one.
fn dollar_tag(s: &str) -> Option<usize> {
    let rest = s.strip_prefix('$')?;
    let end = rest.find(|c: char| !(c.is_ascii_alphabetic() || c == '_'))?;
    rest[end..].starts_with('$').then_some(end + 2)
}

/// Statements as lower-case tokens. Comments vanish and string bodies become ' so that no text inside them is read as SQL.
fn statements(sql: &str) -> Vec<Statement> {
    let (mut out, mut tokens, mut word, mut line, mut start) = (vec![], Vec::<String>::new(), String::new(), 1, 1);
    let push = |tokens: &mut Vec<String>, token: String, line: usize, start: &mut usize| {
        if tokens.is_empty() { *start = line; }
        tokens.push(token);
    };
    let mut rest = sql;
    while let Some(c) = rest.chars().next() {
        // How far a quoted or commented section runs, its closer included.
        let until = |from: usize, close: &str| rest[from..].find(close).map_or(rest.len(), |i| from + i + close.len());
        let tag = dollar_tag(rest);
        let comment = rest.starts_with("--") || rest.starts_with("/*");
        let length = if rest.starts_with("--") {
            until(2, "\n")
        } else if rest.starts_with("/*") {
            until(2, "*/")
        } else if c == '\'' {
            until(1, "'")
        } else if let Some(n) = tag {
            until(n, &rest[..n])
        } else if c == '"' {
            until(1, "\"")
        } else {
            c.len_utf8()
        };
        let ends_word = comment || c == '\'' || tag.is_some() || ";(),".contains(c) || c.is_whitespace();
        if c == '"' {
            word.push_str(rest[1..length].strip_suffix('"').unwrap_or(&rest[1..length]));
        } else if !ends_word {
            word.push(c);
        } else {
            if !word.is_empty() { push(&mut tokens, word.to_lowercase(), line, &mut start); word.clear(); }
            if c == '\'' || tag.is_some() { push(&mut tokens, "'".into(), line, &mut start); }
            if "(),".contains(c) { push(&mut tokens, c.to_string(), line, &mut start); }
            if c == ';' && !tokens.is_empty() { out.push(Statement { line: start, tokens: std::mem::take(&mut tokens) }); }
        }
        line += rest[..length].matches('\n').count();
        rest = &rest[length..];
    }
    if !word.is_empty() { push(&mut tokens, word.to_lowercase(), line, &mut start); }
    if !tokens.is_empty() { out.push(Statement { line: start, tokens }); }
    out
}

fn has(t: &[&str], seq: &[&str]) -> bool { t.windows(seq.len()).any(|w| w == seq) }
fn table(name: Option<&str>) -> String { let n = name.unwrap_or_default(); n.strip_prefix("public.").unwrap_or(n).to_string() }

/// The first name after the keywords, skipping IF [NOT] EXISTS and ONLY.
fn after(t: &[&str], skip: &str) -> String { table(t.iter().find(|w| !["if", "not", "exists", "only", skip].contains(*w)).copied()) }

/// ALTER TABLE takes several actions separated by commas outside parentheses.
fn actions<'a>(t: &[&'a str]) -> Vec<Vec<&'a str>> {
    let (mut parts, mut depth) = (vec![vec![]], 0);
    for &w in t {
        if w == "(" { depth += 1; }
        if w == ")" { depth -= 1; }
        if w == "," && depth == 0 { parts.push(vec![]); } else if let Some(last) = parts.last_mut() { last.push(w); }
    }
    parts
}

/// Rules broken by one action of ALTER TABLE.
fn alter_rules(a: &[&str]) -> Vec<&'static str> {
    let first = a.first().copied().unwrap_or_default();
    let second = a.get(1).copied().unwrap_or_default();
    let holds = |w: &str| a.contains(&w);
    if first == "rename" { return vec!["rename"]; }
    let mut found = vec![];
    if first == "add" && ["constraint", "foreign", "check", "unique", "primary"].contains(&second) {
        if (holds("references") || holds("check")) && !has(a, &["not", "valid"]) { found.push("constraint-without-not-valid"); }
        if (holds("unique") || holds("primary")) && !has(a, &["using", "index"]) { found.push("unique-without-index"); }
    } else if first == "add" {
        if has(a, &["not", "null"]) && !holds("default") && !holds("generated") { found.push("required-column"); }
        let value = a.iter().position(|w| *w == "default").map_or(&[][..], |i| &a[i + 1..]);
        if value.iter().any(|w| VOLATILE.contains(w)) || holds("serial") || holds("bigserial") { found.push("volatile-default"); }
        if holds("unique") || holds("primary") { found.push("unique-without-index"); }
    } else if first == "drop" && !["constraint", "default", "not"].contains(&second) {
        found.push("drop-column");
    } else if first == "alter" {
        if has(a, &["set", "not", "null"]) { found.push("set-not-null"); } else if holds("type") { found.push("type-change"); }
    }
    found
}

/// Rules that apply to one statement, with the table if there is one.
fn inspect(t: &[&str], in_transaction: bool, indexes: &BTreeMap<&str, &str>) -> Vec<(&'static str, Option<String>)> {
    let mut found = vec![];
    let first = t[0];
    let head = format!("{first} {}", t.get(1).copied().unwrap_or_default());
    let concurrent = t.contains(&"concurrently");
    let from = |i: usize| t.get(i..).unwrap_or_default();
    if concurrent && in_transaction { found.push(("concurrently-in-transaction", None)); }
    if head == "create index" || (head == "create unique" && t.get(2) == Some(&"index")) {
        if !concurrent { found.push(("index-not-concurrent", Some(after(from(t.iter().position(|w| *w == "on").map_or(0, |i| i + 1)), "")))); }
    } else if head == "drop index" {
        if !concurrent {
            let name = after(from(2), "");
            found.push(("drop-index-not-concurrent", Some(indexes.get(name.as_str()).map_or(name.clone(), |t| t.to_string()))));
        }
    } else if head == "drop table" {
        found.push(("drop-table", Some(after(from(2), ""))));
    } else if first == "truncate" {
        found.push(("truncate", Some(after(from(1), "table"))));
    } else if (first == "update" || head == "delete from") && !t.contains(&"where") {
        found.push(("write-without-where", Some(after(from(if first == "update" { 1 } else { 2 }), ""))));
    } else if (first == "vacuum" && t.contains(&"full")) || first == "cluster" || (first == "reindex" && !concurrent) {
        found.push(("full-rewrite", (t.len() > 1).then(|| table(t.last().copied()))));
    } else if head == "alter table" {
        let mut i = 2;
        while t.get(i).is_some_and(|w| ["if", "exists", "only"].contains(w)) { i += 1; }
        let name = table(t.get(i).copied());
        for action in actions(from(i + 1)) {
            found.extend(alter_rules(&action).into_iter().map(|r| (r, Some(name.clone()))));
        }
    }
    found
}

fn lint(file: &File, list: &[Statement], rows: &BTreeMap<&str, i64>, created: &BTreeSet<String>, indexes: &BTreeMap<&str, &str>, small: i64) -> Vec<Value> {
    let mut findings = vec![];
    let size_of = |name: &str| rows.get(name).copied().filter(|r| *r >= 0);
    let report = |findings: &mut Vec<Value>, name_of: &str, name: Option<&str>, line: usize| {
        let (kind, why, fix) = rule(name_of);
        // A table made in this pull request has no rows and no readers yet.
        if name.is_some_and(|n| !n.is_empty() && created.contains(n)) { return; }
        let size = name.filter(|n| !n.is_empty()).and_then(size_of);
        // Locks on a small table are over in moments. Lost data and broken code do not depend on size.
        let level = if kind == "lock" && size.is_some_and(|s| s < small) { "warning" } else { "blocking" };
        findings.push(json!({ "file": file.path, "line": line, "rule": name_of, "table": name, "rows": size, "level": level, "why": why, "fix": fix }));
    };
    if file.status != "added" { report(&mut findings, "edited-migration", None, 1); }
    let (mut in_transaction, mut timeout) = (false, false);
    for s in list {
        let t: Vec<&str> = s.tokens.iter().map(String::as_str).collect();
        if t[0] == "begin" || has(&t, &["start", "transaction"]) { in_transaction = true; }
        if t[0] == "commit" { in_transaction = false; }
        if t[0] == "set" && t.iter().any(|w| *w == "lock_timeout" || w.starts_with("lock_timeout=")) { timeout = true; }
        let found = inspect(&t, in_transaction, indexes);
        for (name_of, name) in &found { report(&mut findings, name_of, name.as_deref(), s.line); }
        if t.starts_with(&["alter", "table"]) {
            let locked = found.first().and_then(|f| f.1.clone()).unwrap_or_else(|| table(t.get(2).copied()));
            let size = size_of(&locked);
            if !locked.is_empty() && !timeout && !created.contains(&locked) && !size.is_some_and(|s| s < small) {
                findings.push(json!({ "file": file.path, "line": s.line, "rule": "no-lock-timeout", "table": locked, "rows": size, "level": "warning",
                    "why": "waiting for the lock makes every later query on the table queue behind it", "fix": "start with SET lock_timeout = '5s'" }));
            }
        }
    }
    findings
}

fn run(data: Value) -> Result<Value> {
    let Input { pr, settings, files, tables, indexes, approved } = serde_json::from_value(data)?;
    let rows: BTreeMap<&str, i64> = tables.iter().map(|t| (t.name.as_str(), t.rows)).collect();
    let indexes: BTreeMap<&str, &str> = indexes.iter().map(|i| (i.index.as_str(), i.table.as_str())).collect();
    let parsed: Vec<(&File, Vec<Statement>)> = files.iter().map(|f| (f, f.sql.as_deref().map(statements).unwrap_or_default())).collect();
    let mut created = BTreeSet::new();
    for s in parsed.iter().flat_map(|p| &p.1) {
        let t: Vec<&str> = s.tokens.iter().map(String::as_str).collect();
        if has(&t, &["create", "table"]) {
            if let Some(i) = t.iter().position(|w| *w == "table") { created.insert(after(&t[i + 1..], "")); }
        }
    }
    let findings: Vec<Value> = parsed.iter().flat_map(|(f, list)| lint(f, list, &rows, &created, &indexes, settings.small_rows)).collect();
    let blocking = findings.iter().filter(|f| f["level"] == "blocking").count();
    let warnings = findings.len() - blocking;
    let verdict = if blocking > 0 { if approved { "approved" } else { "blocked" } } else if warnings > 0 { "warn" } else { "clean" };
    let description = if verdict == "approved" {
        format!("Approved by a database reviewer despite {blocking} blocking finding(s).")
    } else if blocking > 0 {
        format!("{blocking} blocking and {warnings} other finding(s). A database reviewer must approve.")
    } else if warnings > 0 {
        format!("{warnings} warning(s), nothing blocking.")
    } else {
        format!("{} migration(s), no risky statements found.", files.len())
    };
    let size = |f: &Value| match f["table"].as_str() {
        None => String::new(),
        Some(t) => format!(" on `{t}` ({})", f["rows"].as_i64().map_or("size unknown".into(), |r| format!("about {r} rows"))),
    };
    let listed: Vec<String> = findings.iter().map(|f| format!("- {} `{}` line {}, {}{}: {}. Instead: {}.", if f["level"] == "blocking" { "**Blocking**" } else { "Warning" },
        text(&f["file"]), f["line"], text(&f["rule"]), size(f), text(&f["why"]), text(&f["fix"]))).collect();
    let comment = if findings.is_empty() { String::new() } else { format!("**Migration check:** {description}\n{}", listed.join("\n")) };
    Ok(json!({ "repo": pr.repo, "number": pr.number, "sha": pr.sha, "verdict": verdict, "state": if verdict == "blocked" { "failure" } else { "success" },
        "description": description, "findings": findings, "blocking": blocking, "warnings": warnings, "comment": comment }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (repo, sha) = (text(&out["repo"]), text(&out["sha"]));
    let id = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let comments = format!("{}/issues/{}/comments", api(k, repo), out["number"]);
    let write = |body: &str| Req { body: Some(json!({ "body": body })), auth: Some(GH), ..Default::default() };
    let name = format!("{repo}#{}", out["number"]);
    status(k, "Set commit status", repo, sha, text(&out["state"]), text(&out["description"]))?;
    let comment = text(&out["comment"]);
    if !comment.is_empty() { k.send("Comment findings", "POST", &comments, write(comment))?; }
    let rules = list(&out["findings"]).iter().map(|f| text(&f["rule"])).collect::<Vec<_>>().join(", ");
    k.sheet_append("Log check", &id, "Checks", &COLUMNS, &[json!({ "at": data["now"], "pr": name, "sha": sha, "decision": out["verdict"], "rules": rules })])?;
    if out["verdict"] != "blocked" { return Ok(()); }
    let channel = k.setting("DBA_CHANNEL", "#database");
    if k.approval("Ask a database reviewer", &channel, &format!("{name}\n{comment}\n\nAllow this migration to merge?"))? {
        status(k, "Mark approved", repo, sha, "success", "Approved by a database reviewer.")?;
        k.sheet_append("Remember the approval", &id, "Checks", &COLUMNS, &[json!({ "at": data["now"], "pr": name, "sha": sha, "decision": "approved" })])?;
    } else {
        k.send("Tell the author", "POST", &comments, write("The database review did not approve this migration. Please change it as described above and push again."))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
