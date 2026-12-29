//! Daily quality checks for a KoboToolbox field survey. See ../README.md.
use adesk::chrono::{DateTime, FixedOffset};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};

const LOG: [&str; 7] = ["submissionId", "uuid", "enumerator", "household", "status", "reasons", "loggedAt"];
const BACKCHECKS: [&str; 7] = ["submissionId", "uuid", "enumerator", "household", "cluster", "drawnAt", "result"];
const RUNS: [&str; 7] = ["runAt", "submissions", "checked", "onHold", "queries", "backchecks", "readyToApprove"];

#[derive(Deserialize)]
struct Input { now: String, submissions: Vec<Submission>, clusters: Vec<Cluster>, enumerators: Vec<Enumerator>, log: Vec<Entry>, backchecks: Vec<Backcheck>, more: bool, settings: Settings }

#[derive(Deserialize)]
struct Submission { id: i64, uuid: String, enumerator: String, household: String, cluster: String, start: Option<String>, end: Option<String>, gps: Option<Gps>, numbers: HashMap<String, Option<f64>>, answers: Vec<String>, status: String }

#[derive(Deserialize)]
struct Gps { lat: f64, lon: f64, accuracy: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cluster { id: String, lat: f64, lon: f64, radius_m: f64, target: f64 }

#[derive(Deserialize)]
struct Enumerator { code: String, name: String, email: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry { submission_id: i64, uuid: String, enumerator: String, status: String, logged_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backcheck { submission_id: i64, uuid: String, result: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    max_accuracy_m: f64, same_spot_m: f64, same_spot_others: usize, max_same_answers: f64, min_minutes: f64, short_share: f64, day_start: u32, day_end: u32, max_z: f64, min_values: usize,
    backcheck_share: f64, answer_days: i64, pattern_min: usize, pattern_share: f64, numbers: Vec<Range>,
}

#[derive(Deserialize)]
struct Range { field: String, min: f64, max: f64 }

/// What is usual in this survey, as (median, median distance from it). None when there are too few values.
struct Usual { duration: Option<(f64, f64)>, numbers: HashMap<String, Option<(f64, f64)>> }

struct Finding { serious: bool, text: String }

// Collect

fn text(v: &Value) -> String {
    match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), _ => v.to_string() }
}

fn number(s: &str) -> Option<f64> { s.parse::<f64>().ok().filter(|n| n.is_finite()) }

/// KoboToolbox stores a point as "latitude longitude altitude accuracy".
fn point(v: &Value) -> Value {
    match text(v).split(' ').map(number).collect::<Option<Vec<f64>>>() { Some(p) if p.len() == 4 => json!({ "lat": p[0], "lon": p[1], "accuracy": p[3] }), _ => Value::Null }
}

fn data_url(k: &Kit) -> String { format!("{}/api/v2/assets/{}/data/", k.setting("KOBO_URL", "https://kf.kobotoolbox.org"), k.setting("KOBO_ASSET_UID", "YOUR_ASSET_UID")) }

fn rows(k: &mut Kit, step: &str, tab: &str, key: &str) -> Result<Vec<Value>> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    Ok(k.sheet_rows(step, &sheet, tab)?.as_array().into_iter().flatten().filter(|r| !text(&r[key]).is_empty()).cloned().collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let fields = k.setting_json("FIELDS", json!({ "enumerator": "enumerator", "household": "household_id", "cluster": "cluster", "gps": "location",
        "answers": ["members", "water_source", "water_minutes", "litres_day", "treats_water", "toilet", "shared_toilet", "handwashing", "floor", "income"] }))?;
    let rules = k.setting_json("RULES", json!({ "maxAccuracyM": 25, "sameSpotM": 15, "sameSpotOthers": 2, "maxSameAnswers": 0.9, "minMinutes": 10, "shortShare": 0.5, "dayStart": 6, "dayEnd": 20, "maxZ": 3.5, "minValues": 20,
        "backcheckShare": 0.1, "answerDays": 3, "patternMin": 5, "patternShare": 0.4,
        "numbers": [{ "field": "members", "min": 1, "max": 30 }, { "field": "water_minutes", "min": 0, "max": 480 }, { "field": "litres_day", "min": 1, "max": 2000 }] }))?;
    let url = data_url(k);
    // KOBO_AUTH holds "Token " followed by the API token.
    let page = k.fetch("Fetch submissions", "GET", &url, Req { query: &[("format", "json"), ("limit", "1000"), ("sort", r#"{"_id":-1}"#)], auth: Some("header:authorization:KOBO_AUTH"), ..Default::default() })?;
    let get = |s: &Value, name: &Value| text(&s[name.as_str().unwrap_or("")]);
    let mut submissions: Vec<Value> = page["results"].as_array().into_iter().flatten().map(|s| {
        let numbers: HashMap<String, Option<f64>> = rules["numbers"].as_array().into_iter().flatten().map(|n| (text(&n["field"]), number(&get(s, &n["field"])))).collect();
        json!({ "id": s["_id"], "uuid": s["_uuid"], "enumerator": get(s, &fields["enumerator"]), "household": get(s, &fields["household"]).to_uppercase(), "cluster": get(s, &fields["cluster"]),
            "start": s["start"], "end": s["end"], "gps": point(&s[fields["gps"].as_str().unwrap_or("")]), "numbers": numbers,
            "answers": fields["answers"].as_array().into_iter().flatten().map(|f| get(s, f)).collect::<Vec<_>>(), "status": text(&s["_validation_status"]["uid"]).replace("validation_status_", "") })
    }).collect();
    submissions.sort_by_key(|s| s["id"].as_i64());
    let id = |v: &Value| text(v).parse::<i64>().ok();
    let clusters: Vec<Value> = rows(k, "Read clusters", "Clusters", "id")?.iter().map(|c| json!({ "id": text(&c["id"]), "lat": c["latitude"], "lon": c["longitude"], "radiusM": c["radiusM"], "target": c["target"] })).collect();
    let enumerators: Vec<Value> = rows(k, "Read enumerators", "Enumerators", "code")?.iter().map(|e| json!({ "code": text(&e["code"]), "name": e["name"], "email": e["email"] })).collect();
    let log: Vec<Value> = rows(k, "Read check log", "Checks", "submissionId")?.iter()
        .map(|r| json!({ "submissionId": id(&r["submissionId"]), "uuid": r["uuid"], "enumerator": text(&r["enumerator"]), "status": r["status"], "loggedAt": r["loggedAt"] })).collect();
    let backchecks: Vec<Value> = rows(k, "Read back-check results", "Backchecks", "submissionId")?.iter().map(|b| json!({ "submissionId": id(&b["submissionId"]), "uuid": b["uuid"], "result": text(&b["result"]).to_lowercase() })).collect();
    Ok(json!({ "now": k.now(), "submissions": submissions, "clusters": clusters, "enumerators": enumerators, "log": log, "backchecks": backchecks, "more": page["next"].is_string(), "settings": rules }))
}

// Decide

type Span = (DateTime<FixedOffset>, DateTime<FixedOffset>);

fn span(s: &Submission) -> Option<Span> { Some((DateTime::parse_from_rfc3339(s.start.as_deref()?).ok()?, DateTime::parse_from_rfc3339(s.end.as_deref()?).ok()?)) }
fn minutes(s: &Submission) -> Option<f64> { span(s).map(|(a, b)| (b - a).num_milliseconds() as f64 / 60000.0) }

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 }
}

fn spread(values: Vec<f64>, at_least: usize) -> Option<(f64, f64)> {
    if values.len() < at_least { return None; }
    let mid = median(values.clone());
    Some((mid, median(values.iter().map(|v| (v - mid).abs()).collect())))
}

fn metres(a: (f64, f64), b: (f64, f64)) -> f64 {
    let rad = std::f64::consts::PI / 180.0;
    let h = ((b.0 - a.0) * rad / 2.0).sin().powi(2) + (a.0 * rad).cos() * (b.0 * rad).cos() * ((b.1 - a.1) * rad / 2.0).sin().powi(2);
    12742000.0 * h.sqrt().asin()
}

/// FNV-1a. Gives every submission a fixed lot number, so the back-check sample cannot be influenced and a rerun draws the same one.
fn lot(s: &str) -> u32 { s.bytes().fold(2166136261, |h, b| (h ^ u32::from(b)).wrapping_mul(16777619)) }

fn or_empty(s: &str) -> &str { if s.is_empty() { "(empty)" } else { s } }

fn join<T: ToString>(items: impl IntoIterator<Item = T>) -> String { items.into_iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ") }

fn check_place(s: &Submission, mine: &[&Submission], clusters: &[Cluster], cfg: &Settings, add: &mut impl FnMut(bool, String)) {
    let cluster = clusters.iter().find(|c| c.id == s.cluster);
    if cluster.is_none() { add(true, format!("cluster {} is not in the plan", or_empty(&s.cluster))); }
    let Some(gps) = &s.gps else { return add(false, "there is no GPS point".into()) };
    if gps.lat == 0.0 && gps.lon == 0.0 { return add(true, "the GPS point is 0, 0".into()); }
    if gps.accuracy > cfg.max_accuracy_m { add(false, format!("GPS accuracy is {} m (limit {} m)", round(gps.accuracy, 0), cfg.max_accuracy_m)); }
    let here = (gps.lat, gps.lon);
    if let Some(c) = cluster {
        // The point may be off by its own accuracy, so only a clear miss counts.
        let away = metres((c.lat, c.lon), here) - gps.accuracy;
        if away > c.radius_m { add(true, format!("the GPS point is {} km or more from the centre of cluster {} (radius {} km)", round(away / 1000.0, 1), c.id, round(c.radius_m / 1000.0, 1))); }
    }
    let close = mine.iter().filter(|o| o.household != s.household && o.gps.as_ref().is_some_and(|g| metres((g.lat, g.lon), here) <= cfg.same_spot_m)).count();
    if close >= cfg.same_spot_others { add(false, format!("{close} other households were interviewed within {} m of this point", cfg.same_spot_m)); }
}

fn check_time(s: &Submission, mine: &[&Submission], usual: &Usual, cfg: &Settings, add: &mut impl FnMut(bool, String)) {
    let (Some(took), Some((from, to)), Some(start)) = (minutes(s).filter(|m| *m > 0.0), span(s), &s.start) else { return add(false, "start and end time do not make sense".into()) };
    let shortest = usual.duration.map_or(cfg.min_minutes, |(mid, _)| cfg.min_minutes.max(mid * cfg.short_share));
    if took < shortest { add(false, format!("it took {} minutes (expected at least {})", round(took, 0), round(shortest, 0))); }
    let hour: u32 = start[11..13].parse().unwrap_or(0);
    if hour < cfg.day_start || hour >= cfg.day_end { add(false, format!("it started at {}", &start[11..16])); }
    if let Some(o) = mine.iter().find(|o| span(o).is_some_and(|(a, b)| a < to && from < b)) { add(false, format!("it overlaps in time with {}", o.id)); }
}

fn inspect(s: &Submission, all: &[Submission], clusters: &[Cluster], usual: &Usual, cfg: &Settings) -> Vec<Finding> {
    let mut found = vec![];
    let mut add = |serious, text| found.push(Finding { serious, text });
    let others: Vec<&Submission> = all.iter().filter(|o| o.id != s.id && o.status != "not_approved").collect();
    let mine: Vec<&Submission> = others.iter().copied().filter(|o| o.enumerator == s.enumerator).collect();
    let twins: Vec<i64> = others.iter().filter(|o| o.household == s.household).map(|o| o.id).collect();
    if s.household.is_empty() { add(true, "the household ID is empty".into()); }
    else if !twins.is_empty() { add(true, format!("household {} was also submitted as {}", s.household, join(twins))); }
    let same = |o: &Submission| s.answers.iter().zip(&o.answers).filter(|(a, b)| a == b).count();
    let total = s.answers.len();
    if let Some(o) = mine.iter().find(|o| o.household != s.household && total > 0 && same(o) as f64 / total as f64 >= cfg.max_same_answers) { add(true, format!("{} of {total} answers are the same as in {}", same(o), o.id)); }

    check_place(s, &mine, clusters, cfg, &mut add);
    check_time(s, &mine, usual, cfg, &mut add);
    for n in &cfg.numbers {
        let Some(v) = s.numbers[&n.field] else { add(false, format!("{} is empty", n.field)); continue };
        if v < n.min || v > n.max { add(false, format!("{} is {v} (possible: {} to {})", n.field, n.min, n.max)); continue; }
        if let Some((mid, mad)) = usual.numbers[&n.field] { if mad > 0.0 && (0.6745 * (v - mid) / mad).abs() > cfg.max_z { add(false, format!("{} is {v}, while {mid} is usual", n.field)); } }
    }
    found
}

fn run(data: Value) -> Result<Value> {
    let input: Input = serde_json::from_value(data)?;
    let Input { now, submissions, clusters, enumerators, log, backchecks, more, settings: cfg } = &input;
    let clock = DateTime::parse_from_rfc3339(now)?;
    let (mut rows, mut approve, mut hold, mut waiting, mut fresh) = (vec![], vec![], vec![], vec![], vec![]);
    let row = |s: &Submission, status: &str, reasons: &str| json!({ "submissionId": s.id, "uuid": s.uuid, "enumerator": s.enumerator, "household": s.household, "status": status, "reasons": reasons, "loggedAt": now });
    for s in submissions.iter().filter(|s| s.status != "approved" && s.status != "not_approved") {
        // An edit in KoboToolbox gives a submission a new uuid, so it is checked again.
        let Some(last) = log.iter().rev().find(|l| l.submission_id == s.id && l.uuid == s.uuid) else { fresh.push(s); continue };
        let result = backchecks.iter().rev().find(|b| b.submission_id == s.id && b.uuid == s.uuid).map_or("", |b| b.result.as_str());
        match (last.status.as_str(), result) {
            ("clean", _) | ("backcheck", "ok") => approve.push(s.id),
            ("backcheck", "mismatch") => { hold.push(s.id); rows.push(row(s, "hold", "the back-check did not match")); }
            _ => waiting.push((s, last)),
        }
    }

    let usual = Usual { duration: spread(submissions.iter().filter_map(minutes).filter(|m| *m > 0.0).collect(), cfg.min_values),
        numbers: cfg.numbers.iter().map(|n| (n.field.clone(), spread(submissions.iter().filter_map(|s| s.numbers[&n.field]).collect(), cfg.min_values))).collect() };
    let (mut clean, mut asked, mut queries): (Vec<&Submission>, Vec<(&Submission, String)>, u32) = (vec![], vec![], 0);
    for s in &fresh {
        let found = inspect(s, submissions, clusters, &usual, cfg);
        if found.is_empty() { clean.push(s); continue; }
        // Serious findings put a submission on hold. Two minor ones do the same, and one asks the enumerator.
        let status = if found.len() > 1 || found[0].serious { hold.push(s.id); "hold" } else { queries += 1; "query" };
        let reasons = found.into_iter().map(|f| f.text).collect::<Vec<_>>().join("; ");
        rows.push(row(s, status, &reasons));
        asked.push((s, reasons));
    }

    // A tenth of each enumerator's clean interviews, and at least one, are repeated by a supervisor.
    let people: BTreeSet<&str> = fresh.iter().map(|s| s.enumerator.as_str()).collect();
    let mut sample = vec![];
    for code in &people {
        let mut mine: Vec<&Submission> = clean.iter().copied().filter(|s| s.enumerator == *code).collect();
        mine.sort_by_key(|s| lot(&s.uuid));
        let count = |status: &str| log.iter().filter(|l| l.enumerator == *code && l.status == status).count();
        let drawn = count("backcheck");
        let need = (((count("clean") + drawn + mine.len()) as f64 * cfg.backcheck_share).ceil() as usize).saturating_sub(drawn);
        for (i, s) in mine.into_iter().enumerate() {
            if i < need {
                rows.push(row(s, "backcheck", "drawn for a back-check"));
                sample.push(json!({ "submissionId": s.id, "uuid": s.uuid, "enumerator": s.enumerator, "household": s.household, "cluster": s.cluster, "drawnAt": now, "result": "" }));
            } else { approve.push(s.id); rows.push(row(s, "clean", "")); }
        }
    }

    let person = |code: &str| enumerators.iter().find(|e| e.code == code);
    let name = |code: &str| person(code).map_or(code.to_string(), |e| e.name.clone());
    let (mut messages, mut patterns, mut strangers) = (vec![], vec![], vec![]);
    for code in &people {
        let mine: Vec<_> = asked.iter().filter(|(s, _)| s.enumerator == *code).collect();
        let total = fresh.iter().filter(|s| s.enumerator == *code).count();
        match person(code) {
            None => strangers.push(or_empty(code)),
            Some(_) if mine.is_empty() => {}
            Some(e) => {
                let list: Vec<String> = mine.iter().map(|(s, reasons)| format!("- {}, household {}: {reasons}", s.id, or_empty(&s.household))).collect();
                messages.push(json!({ "to": e.email, "subject": format!("{} interview(s) need your attention", mine.len()), "text": format!("Hello {},\n\nPlease look at these interviews. Correct the form in KoboToolbox if something is wrong, or reply with an explanation if it is right.\n\n{}", e.name, list.join("\n")) }));
            }
        }
        if total >= cfg.pattern_min && mine.len() as f64 / total as f64 >= cfg.pattern_share { patterns.push(format!("- {}: {} of {total} interviews flagged today", name(code), mine.len())); }
    }

    let mut summary = vec![format!("Survey check: {} new, {} on hold, {queries} with a question, {} for back-check, {} ready to approve.", fresh.len(), hold.len(), sample.len(), approve.len())];
    summary.extend(clusters.iter().map(|c| format!("- Cluster {}: {} of {} approved", c.id, submissions.iter().filter(|s| s.cluster == c.id && s.status == "approved").count(), c.target)));
    if !strangers.is_empty() { summary.push(format!("Unknown enumerator code: {}. Add it to the Enumerators tab.", join(strangers))); }
    if *more { summary.push(format!("Only the latest {} submissions were compared. Older ones were not checked for duplicates.", submissions.len())); }

    let mut manager = vec![];
    if !patterns.is_empty() { manager.push("Many flags for one person. Talk to them before you draw a conclusion, because terrain, phones and training also cause flags.".to_string()); }
    manager.append(&mut patterns);
    let mut late = vec![];
    for (s, last) in waiting {
        let days = (clock - DateTime::parse_from_rfc3339(&last.logged_at)?).num_days();
        if days >= cfg.answer_days { late.push(format!("- {}, {}, {}: {days} days", s.id, name(&s.enumerator), if last.status == "backcheck" { "back-check" } else { &last.status })); }
    }
    if !late.is_empty() { manager.push(format!("Without an answer for {} days or more:", cfg.answer_days)); }
    manager.append(&mut late);

    Ok(json!({
        "rows": rows, "holdIds": hold, "approveIds": approve, "messages": messages, "backchecks": sample, "summary": summary.join("\n"), "managerText": manager.join("\n"),
        "question": if approve.is_empty() { String::new() } else { format!("{} interview(s) passed every check. Approve them in KoboToolbox?\n{}", approve.len(), join(&approve)) },
        "run": { "runAt": now, "submissions": submissions.len(), "checked": fresh.len(), "onHold": hold.len(), "queries": queries, "backchecks": sample.len(), "readyToApprove": approve.len() },
    }))
}

// Act

/// Never call this with an empty list: the KoboToolbox back end treats a missing selection as every submission.
fn set_status(k: &mut Kit, step: &str, ids: &Value, status: &str) -> Result<()> {
    let url = data_url(k) + "validation_statuses/";
    let body = json!({ "payload": { "submission_ids": ids, "validation_status.uid": format!("validation_status_{status}") } });
    k.send(step, "PATCH", &url, Req { body: Some(body), auth: Some("header:authorization:KOBO_AUTH"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, _data: &Value, out: &Value) -> Result<()> {
    let (sheet, channel) = (k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("TEAM_CHANNEL", "#field-team"));
    let list = |key: &str| out[key].as_array().cloned().unwrap_or_default();
    let words = |v: &Value| v.as_str().unwrap_or("").to_string();
    if !list("holdIds").is_empty() { set_status(k, "Set on hold", &out["holdIds"], "on_hold")?; }
    k.sheet_append("Append to check log", &sheet, "Checks", &LOG, &list("rows"))?; // after the hold, so a failed call is repeated tomorrow
    for m in list("messages") { k.gmail("Email the enumerator", &words(&m["to"]), &words(&m["subject"]), &words(&m["text"]))?; }
    k.sheet_append("Queue the back-check", &sheet, "Backchecks", &BACKCHECKS, &list("backchecks"))?;
    k.slack("Post the summary", &channel, &words(&out["summary"]))?;
    let manager = words(&out["managerText"]);
    if !manager.is_empty() { k.gmail("Email the survey manager", &k.setting("SURVEY_MANAGER", "survey-manager@example.com"), "Survey quality needs your attention", &manager)?; }
    k.sheet_append("Log the run", &sheet, "Runs", &RUNS, &[out["run"].clone()])?;
    let count = list("approveIds").len();
    if count == 0 { return Ok(()); }
    if k.approval("Ask the supervisor", &channel, &words(&out["question"]))? {
        set_status(k, "Approve in KoboToolbox", &out["approveIds"], "approved")?;
        k.slack("Say it is approved", &channel, &format!("{count} interview(s) are approved in KoboToolbox."))?;
    } else {
        k.slack("Say nothing was approved", &channel, &format!("{count} interview(s) stay unapproved. They are proposed again tomorrow unless you set a status in KoboToolbox."))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
