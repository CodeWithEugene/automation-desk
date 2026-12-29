//! Incremental API extract with a checkpoint that only moves after the load. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use std::collections::HashMap;

const STATE_SQL: &str = "SELECT stream, coalesce(cursor, '') AS cursor, coalesce(watermark, '') AS watermark, failures, coalesce(to_char(last_success_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), '') AS \"lastSuccessAt\" FROM extract_state";
const UPSERT_SQL: &str = "INSERT INTO raw_records (stream, id, updated_at, deleted, payload) VALUES ($1, $2::bigint, $3::timestamptz, $4::boolean, $5::jsonb) ON CONFLICT (stream, id) DO UPDATE SET updated_at = excluded.updated_at, deleted = excluded.deleted, payload = excluded.payload WHERE excluded.updated_at >= raw_records.updated_at RETURNING id";
const VERIFY_SQL: &str = "SELECT e->>'stream' AS stream, count(r.id)::int AS present FROM json_array_elements($1::json) e LEFT JOIN raw_records r ON r.stream = e->>'stream' AND r.id = (e->>'id')::bigint AND r.updated_at >= (e->>'updatedAt')::timestamptz GROUP BY 1";
const STATE_WRITE_SQL: &str = "INSERT INTO extract_state (stream, cursor, watermark, failures, status, last_success_at) VALUES ($1, nullif($2, ''), nullif($3, ''), $4::int, $5, CASE WHEN $6::boolean THEN now() END) ON CONFLICT (stream) DO UPDATE SET cursor = excluded.cursor, watermark = excluded.watermark, failures = excluded.failures, status = excluded.status, last_success_at = coalesce(excluded.last_success_at, extract_state.last_success_at) RETURNING stream";

fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn int(v: &Value) -> i64 { v.as_i64().unwrap_or(0) }
fn seconds(stamp: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(stamp)?.timestamp()) }
fn pick(x: &Value, keys: &[&str]) -> Vec<Value> { keys.iter().map(|k| x[*k].clone()).collect() }

/// The first standalone 4xx or 5xx number in an error message.
fn status_of(message: &str) -> i64 {
    message.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| w.len() == 3 && w.starts_with(['4', '5'])).find_map(|w| w.parse().ok()).unwrap_or(0)
}

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let saved = k.sql_rows("Read extract state", STATE_SQL, &[])?;
    let now = k.now();
    let subdomain = k.setting("ZENDESK_SUBDOMAIN", "example");
    let first = int(&k.setting_json("INITIAL_START_TIME", json!(1798761600))?);
    let lookback = int(&k.setting_json("LOOKBACK_MINUTES", json!(10))?);
    let streams = k.setting_json("STREAMS", json!(["tickets", "users"]))?;
    let mut pages = vec![];
    for (i, stream) in list(&streams).iter().map(text).enumerate() {
        let found = list(&saved).iter().find(|r| r["stream"] == stream).cloned().unwrap_or(Value::Null);
        let state = json!({ "cursor": text(&found["cursor"]), "watermark": text(&found["watermark"]), "failures": int(&found["failures"]), "lastSuccessAt": text(&found["lastSuccessAt"]) });
        let (cursor, watermark) = (text(&state["cursor"]), text(&state["watermark"]));
        let since = if watermark.is_empty() { first } else { seconds(watermark)? - lookback * 60 }.to_string();
        let size = k.setting_json("PAGE_SIZE", json!(1000))?.to_string();
        let query = [if cursor.is_empty() { ("start_time", since.as_str()) } else { ("cursor", cursor) }, ("per_page", size.as_str())];
        let url = format!("https://{subdomain}.zendesk.com/api/v2/incremental/{stream}/cursor");
        let reply = k.fetch("Fetch page", "GET", &url, Req { query: &query, item: Some(i), soft: true, auth: Some("basic:ZENDESK_EMAIL_TOKEN:ZENDESK_API_TOKEN"), ..Default::default() })?;
        let failed = !reply["error"].is_null();
        let status = if failed { json!(status_of(&reply["error"].to_string())) } else { Value::Null };
        let items = match reply[stream].as_array() {
            Some(found) if !failed => found.iter().map(|x| json!({ "id": x["id"], "updatedAt": x["updated_at"],
                "deleted": if stream == "tickets" { x["status"] == "deleted" } else { x["active"] == false }, "payload": x })).collect(),
            _ => Value::Null,
        };
        pages.push(json!({ "stream": stream, "state": state, "httpStatus": status, "items": items, "afterCursor": text(&reply["after_cursor"]), "endOfStream": reply["end_of_stream"] == true }));
    }
    let settings = json!({ "maxBadPct": k.setting_json("MAX_BAD_PCT", json!(5))?, "failAlert": k.setting_json("FAIL_ALERT", json!(3))?, "staleHours": k.setting_json("STALE_HOURS", json!(6))? });
    Ok(json!({ "now": now, "settings": settings, "pages": pages }))
}

// Decide

fn valid(item: &Value) -> bool {
    let stamp = text(&item["updatedAt"]);
    let shape = stamp.len() >= 20 && stamp.ends_with('Z') && stamp.bytes().take(19).zip("0000-00-00T00:00:00".bytes()).all(|(c, p)| if p == b'0' { c.is_ascii_digit() } else { c == p });
    let tail = stamp.get(19..stamp.len().saturating_sub(1)).unwrap_or("x");
    let fraction = tail.is_empty() || tail.strip_prefix('.').is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()));
    item["id"].is_i64() && shape && fraction
}

#[derive(Default)]
struct Part { rows: Vec<Value>, rejects: Vec<Value>, alerts: Vec<String>, ticket: Option<Value>, next: Value }

fn assess(page: &Value, now: &str, cfg: &Value) -> Result<Part> {
    let (stream, state) = (text(&page["stream"]), &page["state"]);
    let (old_cursor, failures) = (text(&state["cursor"]), int(&state["failures"]));
    let status = page["httpStatus"].as_i64();
    let mut out = Part::default();
    let (mut cursor, mut watermark, mut count, mut succeeded) = (old_cursor.to_string(), text(&state["watermark"]).to_string(), failures, false);
    let name;
    let ticket = |why: String| Some(json!({ "stream": stream, "summary": format!("Extract of {stream} needs attention"), "detail": why }));
    let mut fail = |alerts: &mut Vec<String>, why: String| { count = failures + 1; alerts.push(format!("{stream}: {why}")); };
    let mut give_ticket = false;
    match (status, page["items"].as_array()) {
        (Some(429), _) => name = "throttled",
        (Some(code @ (400 | 422)), _) if !old_cursor.is_empty() => {
            name = "rewind";
            fail(&mut out.alerts, format!("the saved cursor was refused (HTTP {code}). The next run restarts from the watermark"));
            cursor.clear();
        }
        (Some(code @ (401 | 403)), _) => {
            name = "auth";
            fail(&mut out.alerts, format!("access refused (HTTP {code}). Check the API token and its permissions"));
            give_ticket = failures == 0;
        }
        (Some(code), _) => { name = "failed"; fail(&mut out.alerts, format!("the request failed (HTTP {code})")); }
        (None, None) => { name = "failed"; fail(&mut out.alerts, "the response has no record list".into()); }
        (None, Some(items)) => {
            let mut latest: Vec<&Value> = vec![];
            let mut at: HashMap<i64, usize> = HashMap::new();
            let mut bad = vec![];
            for item in items {
                if !valid(item) { bad.push(item); continue; }
                match at.get(&int(&item["id"])) {
                    Some(&i) => if text(&item["updatedAt"]) >= text(&latest[i]["updatedAt"]) { latest[i] = item; },
                    None => { at.insert(int(&item["id"]), latest.len()); latest.push(item); }
                }
            }
            if bad.len() as f64 * 100.0 > items.len() as f64 * cfg["maxBadPct"].as_f64().unwrap_or(0.0) {
                name = "held";
                fail(&mut out.alerts, format!("{} of {} records lack a whole-number id or a UTC updated_at. Nothing was loaded and the cursor stays", bad.len(), items.len()));
                give_ticket = failures == 0;
            } else {
                out.rows = latest.iter().map(|r| json!({ "stream": stream, "id": r["id"], "updatedAt": r["updatedAt"], "deleted": r["deleted"], "payload": r["payload"] })).collect();
                out.rejects = bad.iter().map(|r| json!({ "stream": stream, "why": "missing id or updated_at", "payload": r["payload"] })).collect();
                if !bad.is_empty() { out.alerts.push(format!("{stream}: {} record(s) quarantined", bad.len())); }
                for r in &out.rows { if text(&r["updatedAt"]) > watermark.as_str() { watermark = text(&r["updatedAt"]).into(); } }
                let after = text(&page["afterCursor"]);
                let end = page["endOfStream"] == true;
                if !end && (after.is_empty() || after == old_cursor) {
                    name = "stalled";
                    fail(&mut out.alerts, "more data is reported but the cursor did not move".into());
                } else {
                    if !after.is_empty() { cursor = after.into(); }
                    count = 0;
                    succeeded = true;
                    name = if !end { "catching_up" } else if out.rows.is_empty() { "idle" } else { "loaded" };
                }
            }
        }
    }
    if give_ticket { out.ticket = ticket(out.alerts.last().cloned().unwrap_or_default()); }
    let limit = int(&cfg["failAlert"]);
    if out.ticket.is_none() && count == limit && failures < limit { out.ticket = ticket(format!("{stream} has failed {count} runs in a row")); }
    let last = text(&state["lastSuccessAt"]);
    if !succeeded && !last.is_empty() {
        let hours = (DateTime::parse_from_rfc3339(now)? - DateTime::parse_from_rfc3339(last)?).num_seconds().div_euclid(3600);
        if hours >= int(&cfg["staleHours"]) { out.alerts.push(format!("{stream}: no successful extract for {hours} hours")); }
    }
    out.next = json!({ "stream": stream, "cursor": cursor, "watermark": watermark, "failures": count, "succeeded": succeeded, "status": name });
    Ok(out)
}

fn run(data: Value) -> Result<Value> {
    let (mut rows, mut rejects, mut alerts, mut states, mut tickets) = (vec![], vec![], vec![], vec![], vec![]);
    for page in list(&data["pages"]) {
        let part = assess(page, text(&data["now"]), &data["settings"])?;
        rows.extend(part.rows);
        rejects.extend(part.rejects);
        alerts.extend(part.alerts);
        tickets.extend(part.ticket);
        states.push(part.next);
    }
    let keys: Vec<Value> = rows.iter().map(|r| json!({ "stream": r["stream"], "id": r["id"], "updatedAt": r["updatedAt"] })).collect();
    let summary = states.iter().map(|s| format!("{} {}", text(&s["stream"]), text(&s["status"]))).collect::<Vec<_>>().join(", ");
    let (loaded, quarantined) = (rows.len(), rejects.len());
    Ok(json!({ "rows": rows, "rejects": rejects, "alerts": alerts, "states": states, "keys": keys, "tickets": tickets, "summary": summary, "loaded": loaded, "quarantined": quarantined }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    for r in list(&out["rejects"]) {
        k.sql_write("Quarantine record", "INSERT INTO extract_quarantine (stream, why, payload) VALUES ($1, $2, $3::jsonb) RETURNING stream", &pick(r, &["stream", "why", "payload"]))?;
    }
    let mut present = Value::Null;
    if !list(&out["rows"]).is_empty() {
        for r in list(&out["rows"]) { k.sql_write("Upsert row", UPSERT_SQL, &pick(r, &["stream", "id", "updatedAt", "deleted", "payload"]))?; }
        present = k.sql_rows("Verify load", VERIFY_SQL, &[json!(out["keys"].to_string())])?;
    }
    let mut alerts: Vec<String> = list(&out["alerts"]).iter().map(|a| text(a).to_string()).collect();
    for s in list(&out["states"]) {
        let expected = list(&out["keys"]).iter().filter(|key| key["stream"] == s["stream"]).count() as i64;
        let found = list(&present).iter().find(|r| r["stream"] == s["stream"]).map_or(0, |r| int(&r["present"]));
        if found < expected {
            alerts.push(format!("{}: only {found} of {expected} rows are in the table. The cursor stays", text(&s["stream"])));
            continue;
        }
        k.sql_write("Save cursor", STATE_WRITE_SQL, &pick(s, &["stream", "cursor", "watermark", "failures", "status", "succeeded"]))?;
    }
    if !alerts.is_empty() {
        let channel = k.setting("SLACK_CHANNEL", "#data-pipelines");
        let body = std::iter::once("Extract needs a look:".to_string()).chain(alerts.iter().map(|a| format!("- {a}"))).collect::<Vec<_>>().join("\n");
        k.slack("Tell the data team", &channel, &body)?;
    }
    for t in list(&out["tickets"]) {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": t["summary"], "description": t["detail"] } });
        k.send("Open ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    k.sql_write("Log run", "INSERT INTO extract_runs (ran_at, loaded, quarantined, summary) VALUES ($1::timestamptz, $2::int, $3::int, $4) RETURNING ran_at",
        &[data["now"].clone(), out["loaded"].clone(), out["quarantined"].clone(), out["summary"].clone()])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
