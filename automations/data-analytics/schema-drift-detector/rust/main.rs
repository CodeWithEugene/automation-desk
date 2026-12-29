//! Database schema drift detector with consumer impact. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

const LIVE: &str = "SELECT table_schema || '.' || table_name AS table_name, column_name, ordinal_position::int AS position, udt_name, is_nullable, character_maximum_length::int AS length, numeric_precision::int AS precision, numeric_scale::int AS scale, column_default IS NOT NULL AS has_default FROM information_schema.columns WHERE table_schema = ANY(string_to_array($1, ',')) ORDER BY 1, 3";
const BASELINE: &str = "SELECT table_name, columns FROM schema_baseline";
const DRIFT: &str = "SELECT fingerprint, table_name, issue_number, status, to_char(last_notified_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_notified_at FROM schema_drift WHERE status IN ('open', 'kept')";
const SAVE: &str = "INSERT INTO schema_baseline (table_name, columns, accepted_at) VALUES ($1, $2::jsonb, $3) ON CONFLICT (table_name) DO UPDATE SET columns = EXCLUDED.columns, accepted_at = EXCLUDED.accepted_at RETURNING table_name";
const RECORD: &str = "INSERT INTO schema_drift (fingerprint, table_name, issue_number, status, last_notified_at) VALUES ($1, $2, $3, 'open', $4) ON CONFLICT (fingerprint) DO UPDATE SET issue_number = EXCLUDED.issue_number, status = 'open', last_notified_at = EXCLUDED.last_notified_at RETURNING fingerprint";
const TOUCH: &str = "UPDATE schema_drift SET last_notified_at = $2 WHERE fingerprint = $1 RETURNING fingerprint";
const STATUS: &str = "UPDATE schema_drift SET status = $2 WHERE fingerprint = $1 RETURNING fingerprint";
const LOG: &str = "INSERT INTO schema_checks (checked_at, status, summary) VALUES ($1, $2, $3) RETURNING checked_at";
const INTS: [&str; 3] = ["int2", "int4", "int8"];

fn text(v: &Value) -> String { v.as_str().map_or_else(|| v.to_string(), str::to_string) }
fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }

fn type_of(c: &Value) -> String {
    let udt = s(&c["udt_name"]);
    if (udt == "varchar" || udt == "bpchar") && !c["length"].is_null() { return format!("{udt}({})", c["length"]); }
    if udt == "numeric" && !c["precision"].is_null() { return format!("numeric({},{})", c["precision"], c["scale"]); }
    udt.into()
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let schemas = k.setting("SCHEMAS", "public");
    let rows = k.sql_rows("Read live columns", LIVE, &[json!(schemas)])?;
    let baseline = k.sql_rows("Read baseline", BASELINE, &[])?;
    let drift = k.sql_rows("Read open findings", DRIFT, &[])?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let consumers = k.sheet_rows("Read consumers", &sheet, "Consumers")?;
    let mut order: Vec<&str> = vec![];
    let mut tables: HashMap<&str, Vec<Value>> = HashMap::new();
    for c in list(&rows).iter().filter(|c| !s(&c["table_name"]).is_empty()) {
        let name = s(&c["table_name"]);
        if !tables.contains_key(name) { order.push(name); }
        tables.entry(name).or_default().push(json!({ "name": c["column_name"], "type": type_of(c), "nullable": c["is_nullable"] == "YES", "position": c["position"], "hasDefault": c["has_default"] }));
    }
    let live: Vec<Value> = order.iter().map(|t| json!({ "table": t, "columns": tables[t] })).collect();
    let baseline: Vec<Value> = list(&baseline).iter().filter(|b| !b["table_name"].is_null()).map(|b| json!({ "table": b["table_name"], "columns": b["columns"] })).collect();
    let drift: Vec<Value> = list(&drift).iter().filter(|d| !d["fingerprint"].is_null()).map(|d| json!({ "fingerprint": d["fingerprint"], "table": d["table_name"], "issueNumber": d["issue_number"], "status": d["status"], "lastNotifiedAt": d["last_notified_at"] })).collect();
    let consumers: Vec<Value> = list(&consumers).iter().map(|c| json!({ "table": c["table"], "column": c["column"], "consumer": c["consumer"], "owner": c["owner"] })).collect();
    Ok(json!({ "now": now, "live": live, "baseline": baseline, "drift": drift, "consumers": consumers,
        "settings": { "remindHours": k.setting_json("REMIND_HOURS", json!(24))?, "maxMissingPct": k.setting_json("MAX_MISSING_PCT", json!(30))? } }))
}

// Decide

fn shape(kind: &str) -> (&str, Option<u64>, u64) {
    let Some((base, rest)) = kind.split_once('(') else { return (kind, None, 0) };
    let mut parts = rest.trim_end_matches(')').split(',');
    (base, parts.next().and_then(|p| p.parse().ok()), parts.next().and_then(|p| p.parse().ok()).unwrap_or(0))
}

/// True when every old value still fits, and still means the same, in the new type.
fn widens(old: &str, new: &str) -> bool {
    let ((a, size_a, scale_a), (b, size_b, scale_b)) = (shape(old), shape(new));
    let rank = |t: &str| INTS.iter().position(|i| *i == t);
    if let Some(from) = rank(a) { return rank(b).is_some_and(|to| to > from) || (b == "numeric" && size_b.is_none()); }
    match a {
        "float4" => b == "float8",
        "varchar" | "bpchar" => b == "text" || (b == "varchar" && size_b.is_none_or(|y| size_a.is_some_and(|x| y >= x))),
        "numeric" if b == "numeric" => size_b.is_none_or(|y| size_a.is_some_and(|x| scale_b >= scale_a && y - scale_b >= x - scale_a)),
        _ => false,
    }
}

fn change(kind: &str, column: &str, from: &str, to: &str, severity: &str) -> Value { json!({ "kind": kind, "column": column, "from": from, "to": to, "severity": severity }) }

fn changes_between(before: &[Value], after: &[Value]) -> Vec<Value> {
    let old: HashSet<&str> = before.iter().map(|c| s(&c["name"])).collect();
    let mut added: Vec<&Value> = after.iter().filter(|c| !old.contains(s(&c["name"]))).collect();
    let mut changes = vec![];
    for c in before {
        let name = s(&c["name"]);
        let Some(next) = after.iter().find(|a| a["name"] == c["name"]) else {
            // Same type in the same place under a new name is most likely a rename.
            match added.iter().position(|a| a["type"] == c["type"] && a["position"] == c["position"]) {
                Some(i) => { let twin = added.remove(i); changes.push(change("renamed", name, name, s(&twin["name"]), "breaking")); }
                None => changes.push(change("removed", name, s(&c["type"]), "", "breaking")),
            }
            continue;
        };
        let (a, b) = (s(&c["type"]), s(&next["type"]));
        if a != b { changes.push(change("type", name, a, b, if widens(a, b) { "safe" } else { "breaking" })); }
        if next["nullable"] != c["nullable"] {
            let word = |v: &Value| if v == &json!(true) { "nullable" } else { "required" };
            changes.push(change("nullability", name, word(&c["nullable"]), word(&next["nullable"]), "risky"));
        }
    }
    for c in added {
        let safe = c["nullable"] == true || c["hasDefault"] == true;
        changes.push(change("added", s(&c["name"]), "", s(&c["type"]), if safe { "safe" } else { "risky" }));
    }
    changes
}

fn unique<'a>(values: impl Iterator<Item = &'a str>) -> Vec<&'a str> { values.filter(|v| !v.is_empty()).collect::<BTreeSet<_>>().into_iter().collect() }

fn joined(v: &Value) -> String { list(v).iter().map(text).collect::<Vec<_>>().join(", ") }

fn line(c: &Value) -> String {
    let (column, from, to) = (s(&c["column"]), s(&c["from"]), s(&c["to"]));
    let what = match s(&c["kind"]) {
        "renamed" => format!("{column} looks renamed to {to}"),
        "removed" => format!("{column} ({from}) was removed"),
        "added" => format!("{column} ({to}) was added"),
        "type" => format!("{column} changed from {from} to {to}"),
        "nullability" => format!("{column} went from {from} to {to}"),
        _ => "the whole table is gone".into(),
    };
    let readers = if list(&c["consumers"]).is_empty() { String::new() } else { format!(". Read by {}", joined(&c["consumers"])) };
    format!("[{}] {what}{readers}", s(&c["severity"]))
}

fn rank(severity: &str) -> u8 { match severity { "breaking" => 2, "risky" => 1, _ => 0 } }

fn hours_between(then: &str, now: &str) -> Result<f64> {
    Ok((DateTime::parse_from_rfc3339(now)? - DateTime::parse_from_rfc3339(then)?).num_seconds() as f64 / 3600.0)
}

fn run(data: Value) -> Result<Value> {
    let (now, live, consumers, cfg) = (s(&data["now"]), list(&data["live"]), list(&data["consumers"]), &data["settings"]);
    let current: HashMap<&str, &Value> = live.iter().map(|t| (s(&t["table"]), &t["columns"])).collect();
    let known: Vec<&Value> = list(&data["baseline"]).iter().filter(|t| !list(&t["columns"]).is_empty()).collect();
    let missing = known.iter().filter(|t| !current.contains_key(s(&t["table"]))).count();
    let done = |status: &str, reason: &str, accept: Vec<Value>, summary: String| Ok(json!({ "status": status, "reason": reason, "autoAccept": accept, "findings": [], "reminders": [], "resolved": [], "blocking": [], "safeNotes": [], "summary": summary }));
    // A lost permission or a wrong database looks exactly like a mass drop.
    let max_missing = cfg["maxMissingPct"].as_f64().unwrap_or(0.0);
    if live.is_empty() || (missing >= 2 && missing as f64 / known.len() as f64 * 100.0 > max_missing) {
        let reason = if live.is_empty() { "no columns are visible at all".to_string() } else { format!("{missing} of {} known tables are not visible", known.len()) };
        let summary = format!("Schema check skipped: {reason}. Check the connection and its privileges. The baseline was left alone.");
        return done("blind", &reason, vec![], summary);
    }
    if known.is_empty() { return done("first-run", "", live.to_vec(), format!("First schema check: saved {} table(s) as the baseline.", live.len())); }

    let (mut accept, mut notes, mut findings, mut reminders, mut resolved, mut blocking) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    let seen: HashSet<&str> = known.iter().map(|t| s(&t["table"])).collect();
    for t in live.iter().filter(|t| !seen.contains(s(&t["table"]))) {
        accept.push(t.clone());
        notes.push(format!("New table {} with {} column(s)", s(&t["table"]), list(&t["columns"]).len()));
    }
    let drift = list(&data["drift"]);
    let (mut present, mut changed) = (HashSet::new(), HashSet::new());
    for entry in &known {
        let table = s(&entry["table"]);
        let after = current.get(table).copied();
        let raw = after.map_or_else(|| vec![change("dropped", "*", "", "", "breaking")], |a| changes_between(list(&entry["columns"]), list(a)));
        if raw.is_empty() { continue; }
        changed.insert(table);
        let listed: Vec<&Value> = consumers.iter().filter(|c| c["table"] == *table).collect();
        let changes: Vec<Value> = raw.into_iter().map(|mut c| {
            if after.is_some() {
                let users: Vec<&&Value> = listed.iter().filter(|u| u["column"] == "*" || u["column"] == c["column"]).collect();
                if c["severity"] == "breaking" && !listed.is_empty() && users.is_empty() { c["severity"] = json!("risky"); }
                c["consumers"] = users.iter().map(|u| u["consumer"].clone()).collect();
                c["owners"] = users.iter().map(|u| u["owner"].clone()).collect();
            } else {
                c["consumers"] = json!(unique(listed.iter().map(|u| s(&u["consumer"]))));
                c["owners"] = listed.iter().map(|u| u["owner"].clone()).collect();
            }
            c
        }).collect();
        let worst = changes.iter().map(|c| s(&c["severity"])).max_by_key(|x| rank(x)).unwrap_or("safe");
        if worst == "safe" {
            accept.push(json!({ "table": table, "columns": after }));
            notes.extend(changes.iter().map(|c| format!("{table}: {}", line(c))));
            continue;
        }
        let mut prints: Vec<String> = changes.iter().map(|c| format!("{}:{}:{}>{}", s(&c["kind"]), s(&c["column"]), s(&c["from"]), s(&c["to"]))).collect();
        prints.sort();
        let fingerprint = format!("{table}|{}", prints.join(";"));
        present.insert(fingerprint.clone());
        if let Some(record) = drift.iter().find(|d| d["fingerprint"] == *fingerprint) {
            if record["status"] == "open" && hours_between(s(&record["lastNotifiedAt"]), now)? >= cfg["remindHours"].as_f64().unwrap_or(0.0) {
                reminders.push(json!({ "table": table, "fingerprint": fingerprint, "issueNumber": record["issueNumber"],
                    "text": format!("Still open: {table} ({worst}), issue #{}. Nobody has accepted or reverted it.", record["issueNumber"]) }));
            }
            continue;
        }
        let owners = unique(changes.iter().flat_map(|c| list(&c["owners"])).map(s)).join(", ");
        let mut body: Vec<String> = changes.iter().map(|c| format!("- {}", line(c))).collect();
        body.extend([String::new(), format!("Owners to tell: {}", if owners.is_empty() { "none listed" } else { &owners }), format!("Seen at {now}.")]);
        findings.push(json!({ "table": table, "fingerprint": fingerprint, "severity": worst, "title": format!("Schema drift ({worst}): {table}"), "body": body.join("\n"), "owners": owners }));
        blocking.push(json!({ "table": table, "fingerprint": fingerprint, "columns": after.cloned().unwrap_or_else(|| json!([])) }));
    }
    for d in drift.iter().filter(|d| !present.contains(s(&d["fingerprint"]))) {
        let why = if changed.contains(s(&d["table"])) { "replaced by a newer change" } else { "the table matches the baseline again" };
        resolved.push(json!({ "table": d["table"], "fingerprint": d["fingerprint"], "issueNumber": d["issueNumber"], "text": format!("Closed by the schema check: {why}.") }));
    }
    let status = if findings.is_empty() && reminders.is_empty() && resolved.is_empty() && accept.is_empty() { "unchanged" } else { "drift" };
    let summary = format!("Schema check: {} new finding(s), {} reminder(s), {} resolved, {} table(s) accepted automatically.", findings.len(), reminders.len(), resolved.len(), accept.len());
    Ok(json!({ "status": status, "reason": "", "autoAccept": accept, "findings": findings, "reminders": reminders, "resolved": resolved, "blocking": blocking, "safeNotes": notes, "summary": summary }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#data-platform");
    let now = data["now"].clone();
    let api = k.setting("GITHUB_API", "https://api.github.com") + "/repos/" + &k.setting("GITHUB_REPO", "example-org/warehouse") + "/issues";
    let auth = Some("bearer:GITHUB_TOKEN");
    if out["status"] == "blind" {
        k.slack("Alert cannot see database", &channel, &format!(":warning: {}", s(&out["summary"])))?;
    } else {
        for t in list(&out["autoAccept"]) { k.sql_write("Save safe baseline", SAVE, &[t["table"].clone(), t["columns"].clone(), now.clone()])?; }
        if !list(&out["safeNotes"]).is_empty() {
            let notes = list(&out["safeNotes"]).iter().map(text).collect::<Vec<_>>().join("\n");
            k.slack("Note safe changes", &channel, &format!("Accepted safe schema changes:\n{notes}"))?;
        }
        for f in list(&out["findings"]) {
            let issue = k.send("Open issue", "POST", &api, Req { auth, body: Some(json!({ "title": f["title"], "body": f["body"], "labels": ["schema-drift"] })), ..Default::default() })?;
            k.sql_write("Record finding", RECORD, &[f["fingerprint"].clone(), f["table"].clone(), issue["number"].clone(), now.clone()])?;
            k.slack("Tell owners", &channel, &format!("{}\n{}\nIssue: {}", s(&f["title"]), s(&f["body"]), s(&issue["html_url"])))?;
        }
        for r in list(&out["reminders"]) {
            k.slack("Remind owners", &channel, s(&r["text"]))?;
            k.sql_write("Note reminder", TOUCH, &[r["fingerprint"].clone(), now.clone()])?;
        }
        for r in list(&out["resolved"]) {
            k.send("Comment on resolved issue", "POST", &format!("{api}/{}/comments", r["issueNumber"]), Req { auth, body: Some(json!({ "body": r["text"] })), ..Default::default() })?;
            k.sql_write("Close finding", STATUS, &[r["fingerprint"].clone(), json!("resolved")])?;
        }
        let blocking = list(&out["blocking"]);
        if !blocking.is_empty() {
            let tables = blocking.iter().map(|t| s(&t["table"])).collect::<Vec<_>>().join(", ");
            if k.approval("Ask to accept", &channel, &format!("Accept the new shape of {tables} as the baseline? Do this only when its readers are ready."))? {
                for t in blocking {
                    k.sql_write("Save accepted baseline", SAVE, &[t["table"].clone(), t["columns"].clone(), now.clone()])?;
                    k.sql_write("Mark accepted", STATUS, &[t["fingerprint"].clone(), json!("accepted")])?;
                }
            } else {
                for t in blocking { k.sql_write("Mark kept", STATUS, &[t["fingerprint"].clone(), json!("kept")])?; }
            }
        }
    }
    k.sql_write("Log check", LOG, &[now, out["status"].clone(), out["summary"].clone()])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
