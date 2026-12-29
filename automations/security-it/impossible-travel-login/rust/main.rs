//! Watch Okta session starts for impossible travel, ask the owner, and end sessions when warranted. See ../README.md.
use adesk::chrono::{DateTime, Duration, SecondsFormat, Utc};
use adesk::{encode, json, Kit, Req, Result, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const AUTH: &str = "header:Authorization:OKTA_AUTH_HEADER";
const SLACK: &str = "bearer:SLACK_BOT_TOKEN";
const READ_LOCATIONS: &str = "SELECT user_id AS \"userId\", lat, lon, country, city, at, devices, countries FROM signin_state WHERE at < $1 ORDER BY user_id";
const READ_CASES: &str = "SELECT case_id AS \"caseId\", user_id AS \"userId\", login, status, opened_at AS \"openedAt\", detail FROM travel_cases WHERE status = 'asked' OR opened_at > $1::timestamptz - interval '7 days' ORDER BY case_id";
const SAVE_CASE: &str = "INSERT INTO travel_cases (case_id, user_id, login, status, opened_at, detail) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (case_id) DO UPDATE SET status = $4 RETURNING case_id";
const SAVE_LOCATION: &str = "INSERT INTO signin_state (user_id, lat, lon, country, city, at, devices, countries) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT (user_id) DO UPDATE SET lat = $2, lon = $3, country = $4, city = $5, at = $6, devices = $7, countries = $8 RETURNING user_id";
const WHERE: [&str; 5] = ["lat", "lon", "country", "city", "at"];

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn lower(v: &Value) -> String { text(v).to_lowercase() }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn parse(t: &str) -> Result<DateTime<Utc>> { Ok(DateTime::parse_from_rfc3339(t)?.with_timezone(&Utc)) }
fn iso(v: &Value) -> Result<String> { Ok(parse(text(v))?.to_rfc3339_opts(SecondsFormat::Millis, true)) }
fn pick(row: &Value, names: &[&str]) -> Value { Value::Object(names.iter().map(|n| (n.to_string(), row[*n].clone())).collect()) }
fn rows_with(v: &Value, field: &str) -> Vec<Value> { list(v).iter().filter(|r| !text(&r[field]).is_empty()).cloned().collect() }
fn okta(k: &Kit) -> String { k.setting("OKTA_URL", "https://example.okta.com") }

// Collect

fn settings(k: &mut Kit) -> Result<Value> {
    Ok(json!({ "minKm": k.setting_json("MIN_KM", json!(500))?, "maxKmh": k.setting_json("MAX_KMH", json!(900))?, "containPoints": k.setting_json("CONTAIN_POINTS", json!(3))?,
        "askMinutes": k.setting_json("ASK_MINUTES", json!(30))?, "quietHours": k.setting_json("QUIET_HOURS", json!(24))?, "maxContain": k.setting_json("MAX_CONTAIN", json!(5))?,
        "corporateAsns": k.setting_json("CORPORATE_ASNS", json!([64500]))?, "privileged": k.setting_json("PRIVILEGED_LOGINS", json!(["root.admin@example.com"]))?,
        "formUrl": k.setting("FORM_URL", "https://forms.example.com/signin-check") }))
}

fn event(e: &Value) -> Result<Value> {
    let geo = &e["client"]["geographicalContext"];
    Ok(json!({ "id": e["uuid"], "userId": e["actor"]["id"], "login": e["actor"]["alternateId"], "at": iso(&e["published"])?, "result": text(&e["outcome"]["result"]),
        "country": text(&geo["country"]), "city": text(&geo["city"]), "lat": geo["geolocation"]["lat"], "lon": geo["geolocation"]["lon"],
        "asn": e["securityContext"]["asNumber"], "proxy": e["securityContext"]["isProxy"] == true, "device": text(&e["debugContext"]["debugData"]["dtHash"]) }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let cfg = settings(k)?;
    let lookback = k.setting_json("LOOKBACK_MINUTES", json!(20))?.as_i64().ok_or("LOOKBACK_MINUTES is not a number")?;
    let since = (parse(&now)? - Duration::minutes(lookback)).format("%Y-%m-%dT%H:%M:%S.000Z").to_string();
    let state = rows_with(&k.sql_rows("Read last locations", READ_LOCATIONS, &[json!(now)])?, "userId");
    let cases = rows_with(&k.sql_rows("Read open cases", READ_CASES, &[json!(now)])?, "caseId");
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let answers = rows_with(&k.sheet_rows("Read answers", &sheet, "Answers")?, "caseId");
    let travel = rows_with(&k.sheet_rows("Read travel notices", &sheet, "Travel")?, "email");
    let query = [("filter", "eventType eq \"user.session.start\""), ("since", since.as_str()), ("sortOrder", "ASCENDING"), ("limit", "1000")];
    let logs = k.fetch("Fetch sign-ins", "GET", &format!("{}/api/v1/logs", okta(k)), Req { query: &query, auth: Some(AUTH), ..Default::default() })?;
    let logs = if logs.is_object() { &logs["body"] } else { &logs };
    let logs = logs.as_array().ok_or("The sign-in log could not be read")?;
    let mut saved = vec![];
    for r in &state {
        let mut row = pick(r, &["userId", "lat", "lon", "country", "city", "devices", "countries"]);
        row["at"] = json!(iso(&r["at"])?);
        saved.push(row);
    }
    let mut open = vec![];
    for c in &cases {
        let mut row = pick(c, &["caseId", "userId", "login", "status", "detail"]);
        row["openedAt"] = json!(iso(&c["openedAt"])?);
        open.push(row);
    }
    Ok(json!({ "now": now, "events": logs.iter().map(event).collect::<Result<Vec<_>>>()?, "state": saved, "cases": open,
        "answers": answers.iter().map(|a| pick(a, &["caseId", "email", "answer"])).collect::<Vec<_>>(),
        "travel": travel.iter().map(|t| pick(t, &["email", "country", "from", "to"])).collect::<Vec<_>>(), "truncated": logs.len() >= 1000, "settings": cfg }))
}

// Decide

fn minutes(start: &Value, end: &str) -> Result<f64> { Ok((parse(end)? - parse(text(start))?).num_milliseconds() as f64 / 60000.0) }

fn place(e: &Value) -> String {
    let or = |v: &Value, other: &str| if text(v).is_empty() { other.to_string() } else { text(v).to_string() };
    format!("{}, {}", or(&e["city"], "unknown city"), or(&e["country"], "unknown country"))
}

/// Great-circle distance in kilometres.
fn distance(a: &Value, b: &Value) -> f64 {
    let get = |v: &Value, key: &str| v[key].as_f64().unwrap_or(0.0);
    let (lat_a, lat_b) = (get(a, "lat"), get(b, "lat"));
    let h = ((lat_b - lat_a).to_radians() / 2.0).sin().powi(2) + lat_a.to_radians().cos() * lat_b.to_radians().cos() * ((get(b, "lon") - get(a, "lon")).to_radians() / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

fn learn(row: &mut Value, e: &Value, moved: bool) {
    if moved { for key in WHERE { row[key] = e[key].clone(); } }
    for (field, key) in [("devices", "device"), ("countries", "country")] {
        let mut values = list(&row[field]).to_vec();
        if !text(&e[key]).is_empty() && !values.contains(&e[key]) {
            values.push(e[key].clone());
            let drop = values.len().saturating_sub(20);
            values.drain(..drop);
            row[field] = json!(values);
        }
    }
}

struct Hit { level: u8, points: u64, event: Value, km: i64, gap: i64, from: String, why: String }

/// Compare each new sign-in with the last trusted place and keep the worst finding per account.
fn assess(data: &Value, rows: &mut BTreeMap<String, Value>, changed: &mut BTreeSet<String>) -> Result<BTreeMap<String, Hit>> {
    let cfg = &data["settings"];
    let number = |key: &str| cfg[key].as_f64().ok_or_else(|| format!("{key} is not a number"));
    let privileged_logins: Vec<String> = list(&cfg["privileged"]).iter().map(lower).collect();
    let mut found: BTreeMap<String, Hit> = BTreeMap::new();
    let mut events: Vec<&Value> = list(&data["events"]).iter().collect();
    events.sort_by_key(|e| (text(&e["userId"]), text(&e["at"]), text(&e["id"])));
    for e in events {
        if e["result"] != "SUCCESS" || e["lat"].is_null() || e["lon"].is_null() { continue; }
        let user = text(&e["userId"]).to_string();
        let Some(prev) = rows.get(&user).cloned() else {
            let mut row = json!({ "userId": user, "devices": [], "countries": [] });
            learn(&mut row, e, true);
            rows.insert(user.clone(), row);
            changed.insert(user);
            continue;
        };
        if text(&e["at"]) <= text(&prev["at"]) { continue; }
        // Office and company VPN exits say nothing about where the person is.
        let office = list(&cfg["corporateAsns"]).contains(&e["asn"]);
        let km = distance(&prev, e);
        let gap = minutes(&prev["at"], text(&e["at"]))?;
        if office || km < number("minKm")? || km <= number("maxKmh")? * gap / 60.0 {
            let mut row = prev;
            learn(&mut row, e, !office);
            rows.insert(user.clone(), row);
            changed.insert(user);
            continue;
        }
        // A flagged sign-in is not learned, so the next one is still compared with the last trusted place.
        let new_device = text(&e["device"]).is_empty() || !list(&prev["devices"]).contains(&e["device"]);
        let new_country = !list(&prev["countries"]).contains(&e["country"]);
        let (proxy, privileged) = (e["proxy"] == true, privileged_logins.contains(&lower(&e["login"])));
        let points = 2 * u64::from(new_device) + u64::from(new_country) + u64::from(proxy) + u64::from(privileged);
        let why: Vec<&str> = [(new_device, "new device"), (new_country, "new country"), (proxy, "proxy or anonymiser"), (privileged, "privileged account")].iter().filter(|f| f.0).map(|f| f.1).collect();
        let day = &text(&e["at"])[..10];
        let notice = list(&data["travel"]).iter().any(|t| lower(&t["email"]) == lower(&e["login"]) && t["country"] == e["country"] && text(&t["from"]) <= day && day <= text(&t["to"]));
        let level = if notice || points == 0 { 0 } else if points as f64 >= number("containPoints")? { 2 } else { 1 };
        let why = if notice { "travel notice on file".to_string() } else if why.is_empty() { "known device in a known country".to_string() } else { why.join(", ") };
        if found.get(&user).is_none_or(|best| (level, points) > (best.level, best.points)) {
            found.insert(user, Hit { level, points, event: e.clone(), km: km.round() as i64, gap: gap.round() as i64, from: place(&prev), why });
        }
    }
    Ok(found)
}

fn action(kind: &str, c: &Value, reason: &str, message: &str) -> Value {
    let mut out = pick(c, &["caseId", "userId", "login", "openedAt", "detail"]);
    out["kind"] = json!(kind);
    out["reason"] = json!(reason);
    out["text"] = json!(message);
    out
}

fn run(data: Value) -> Result<Value> {
    let (now, cfg) = (text(&data["now"]), &data["settings"]);
    let number = |key: &str| cfg[key].as_f64().ok_or_else(|| format!("{key} is not a number"));
    let mut rows: BTreeMap<String, Value> = list(&data["state"]).iter().map(|r| (text(&r["userId"]).to_string(), r.clone())).collect();
    let mut changed = BTreeSet::new();
    let mut actions = vec![];

    // Questions already out: an answer from the account's owner, or silence.
    let mut cases: Vec<&Value> = list(&data["cases"]).iter().collect();
    cases.sort_by_key(|c| text(&c["caseId"]));
    for c in &cases {
        if c["status"] != "asked" { continue; }
        let said: Vec<String> = list(&data["answers"]).iter().filter(|a| a["caseId"] == c["caseId"] && lower(&a["email"]) == lower(&c["login"])).map(|a| lower(&a["answer"]).trim().to_string()).collect();
        if said.iter().any(|a| a == "no") {
            actions.push(action("contain", c, "the owner says it was not them", ""));
        } else if said.iter().any(|a| a == "yes") {
            actions.push(action("clear", c, "the owner confirmed it", ""));
            let user = text(&c["userId"]).to_string();
            if let Some(row) = rows.get_mut(&user).filter(|r| text(&c["detail"]["at"]) > text(&r["at"])) {
                learn(row, &c["detail"], true);
                changed.insert(user);
            }
        } else if minutes(&c["openedAt"], now)? >= number("askMinutes")? {
            actions.push(action("contain", c, &format!("no answer in {} minutes", cfg["askMinutes"]), ""));
        }
    }

    let quiet = number("quietHours")? * 60.0;
    let mut busy = HashSet::new();
    for c in &cases {
        if ["asked", "contained", "held"].contains(&text(&c["status"])) && minutes(&c["openedAt"], now)? < quiet { busy.insert(text(&c["userId"])); }
    }
    for (user, h) in assess(&data, &mut rows, &mut changed)? {
        let e = &h.event;
        if h.level > 0 && busy.contains(user.as_str()) { continue; }
        let case_id = format!("{user}:{}", text(&e["id"]));
        let c = json!({ "caseId": case_id, "userId": user, "login": e["login"], "openedAt": now, "detail": pick(e, &["at", "lat", "lon", "country", "city", "device"]) });
        let reason = format!("{} is {} km from {} after {} minute(s): {}", place(e), h.km, h.from, h.gap, h.why);
        actions.push(match h.level {
            2 => action("contain", &c, &reason, ""),
            1 => action("ask", &c, &reason, &format!("Was this you? A sign-in to your account from {} at {} came {} minute(s) after one from {}. Answer within {} minutes: {}?caseId={}",
                place(e), text(&e["at"]), h.gap, h.from, cfg["askMinutes"], text(&cfg["formUrl"]), encode(&case_id))),
            _ => action("note", &c, &reason, ""),
        });
    }

    // Many containments at once usually means a location database or VPN change, not many takeovers.
    let total = actions.iter().filter(|a| a["kind"] == "contain").count();
    let held = total as f64 > number("maxContain")?;
    for a in actions.iter_mut().filter(|a| a["kind"] == "contain") {
        let message = if held {
            format!(":warning: Sessions NOT ended for {}: {total} accounts in one run is over the limit of {}. {}", text(&a["login"]), cfg["maxContain"], text(&a["reason"]))
        } else {
            format!(":rotating_light: Sessions ended for {}: {}", text(&a["login"]), text(&a["reason"]))
        };
        a["kind"] = json!(if held { "held" } else { "contain" });
        a["text"] = json!(message);
    }

    let count = |kind: &str| actions.iter().filter(|a| a["kind"] == kind).count();
    let summary = format!("{} sign-in(s): {} contained, {} held, {} asked, {} cleared, {} noted.", list(&data["events"]).len(), count("contain"), count("held"), count("ask"), count("clear"), count("note"));
    let alert = if data["truncated"] == true { "The sign-in query returned 1000 events, so some were not checked. Shorten the schedule." } else { "" };
    let state: Vec<&Value> = changed.iter().filter_map(|u| rows.get(u)).collect();
    Ok(json!({ "actions": actions, "state": state, "alert": alert, "summary": summary }))
}

// Act

fn act(k: &mut Kit, _data: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SECURITY_CHANNEL", "#security");
    let mut asked = 0;
    for a in list(&out["actions"]) {
        let (kind, login) = (text(&a["kind"]), text(&a["login"]));
        match kind {
            "contain" => {
                let url = format!("{}/api/v1/users/{}/sessions?oauthTokens=true", okta(k), encode(text(&a["userId"])));
                k.send("End their sessions", "DELETE", &url, Req { auth: Some(AUTH), ..Default::default() })?;
                let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
                let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
                    "summary": format!("Possible account takeover: {login}"), "description": a["reason"] } });
                k.send("Open incident", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
                k.slack("Tell security", &channel, text(&a["text"]))?;
            }
            "ask" => {
                let found = k.fetch("Find them on Slack", "GET", "https://slack.com/api/users.lookupByEmail", Req { query: &[("email", login)], auth: Some(SLACK), item: Some(asked), ..Default::default() })?;
                asked += 1;
                if found["ok"] == true {
                    let body = json!({ "channel": found["user"]["id"], "text": a["text"] });
                    k.send("Ask them", "POST", "https://slack.com/api/chat.postMessage", Req { body: Some(body), auth: Some(SLACK), ..Default::default() })?;
                } else {
                    k.slack("Cannot ask them", &channel, &format!("Could not reach {login} on Slack to confirm a sign-in: {}", text(&a["reason"])))?;
                }
            }
            "held" => { k.slack("Page security", &channel, text(&a["text"]))?; }
            _ => {}
        }
        let (step, status) = match kind {
            "contain" => ("Record containment", "contained"),
            "ask" => ("Record question", "asked"),
            "held" => ("Record held", "held"),
            "clear" => ("Record quietly", "cleared"),
            _ => ("Record quietly", "noted"),
        };
        k.sql_write(step, SAVE_CASE, &[a["caseId"].clone(), a["userId"].clone(), a["login"].clone(), json!(status), a["openedAt"].clone(), json!(a["detail"].to_string())])?;
    }
    let alert = text(&out["alert"]);
    if !list(&out["actions"]).is_empty() || !alert.is_empty() {
        let extra = if alert.is_empty() { String::new() } else { format!("\n{alert}") };
        k.slack("Post the run summary", &channel, &format!("{}{extra}", text(&out["summary"])))?;
    }
    for r in list(&out["state"]) {
        k.sql_write("Save location", SAVE_LOCATION, &[r["userId"].clone(), r["lat"].clone(), r["lon"].clone(), r["country"].clone(), r["city"].clone(), r["at"].clone(),
            json!(r["devices"].to_string()), json!(r["countries"].to_string())])?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
