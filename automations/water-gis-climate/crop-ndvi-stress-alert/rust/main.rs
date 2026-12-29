//! Field NDVI against the same field in earlier seasons. See ../README.md.
use adesk::chrono::{DateTime, Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeSet;

const LOG_COLUMNS: [&str; 9] = ["loggedAt", "fieldId", "sownOn", "event", "level", "ndvi", "usual", "drop", "z"];
const NEAR_DAYS: f64 = 8.0; // images this close in days after sowing describe the same growth stage
const OPENING: [&str; 4] = ["visit", "grouped", "worse", "escalate"];
const LABELS: [(&str, &str); 10] = [("visit", "to visit"), ("grouped", "covered by a sample visit"), ("worse", "getting worse"), ("escalate", "without a visit"), ("open", "waiting for news"),
    ("watch", "low once, watching"), ("muted", "low but checked"), ("cleared", "bare all at once"), ("recovered", "recovered"), ("ok", "normal")];
const EVALSCRIPT: &str = r#"//VERSION=3
function setup() { return { input: ["B04", "B08", "SCL", "dataMask"], output: [{ id: "green", bands: 1 }, { id: "clear", bands: 1 }, { id: "dataMask", bands: 1 }] }; }
function evaluatePixel(s) {
  const clear = [4, 5, 7].includes(s.SCL) && s.B08 + s.B04 > 0 ? 1 : 0;
  return { green: [clear ? (s.B08 - s.B04) / (s.B08 + s.B04) : 0], clear: [clear], dataMask: [s.dataMask] };
}"#;

#[derive(Deserialize)]
struct Input { now: String, fields: Vec<Field>, skipped: Vec<Skipped>, settings: Settings }

#[derive(Deserialize)]
struct Skipped { name: String, reason: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Field {
    id: String, name: String, crop: String, sown_on: String, scout_phone: String, failed: bool,
    current: Vec<Image>, seasons: Vec<Season>, weather: Option<Weather>, events: Vec<Event>, visits: Vec<Visit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image { day: f64, ndvi: f64, clear_pct: f64 }

#[derive(Deserialize)]
struct Season { images: Vec<Image> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Weather { rain_mm: f64, demand_mm: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event { logged_at: String, event: String, level: String, drop: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Visit { visited_on: String, outcome: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    visit_form_url: String, min_clear_pct: f64, min_seasons: usize, stress_z: f64, severe_z: f64, stress_drop: f64, severe_drop: f64,
    sd_floor: f64, answer_days: f64, mute_days: i64,
}

#[derive(Clone, Copy)]
struct Score { ndvi: f64, usual: f64, drop: f64, z: f64, level: &'static str, day: f64 }
struct Judged<'a> { f: &'a Field, status: &'static str, score: Score }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn date(s: &str) -> Result<NaiveDate> { Ok(NaiveDate::parse_from_str(s, "%Y-%m-%d")?) }
fn days_since(day: &str, start: &str) -> Result<i64> { Ok((date(day)? - date(start)?).num_days()) }
fn plus(day: &str, days: i64) -> Result<String> {
    let (d, n) = (date(day)?, Days::new(days.unsigned_abs()));
    Ok(if days < 0 { d - n } else { d + n }.to_string())
}

// Collect

#[derive(Default)]
struct Plan { fields: Vec<Value>, windows: Vec<Value>, skipped: Vec<Value> }

/// The fields that can be judged, one image window per season, and the fields that cannot be judged.
fn plan(table: &[Value], seasons: &[Value], today: &str, min_seasons: usize) -> Result<Plan> {
    let mut p = Plan::default();
    for f in table.iter().filter(|f| !text(f, "id").is_empty() && text(f, "harvestedOn").is_empty()) {
        let (id, crop, sown) = (text(f, "id"), text(f, "crop"), text(f, "sownOn"));
        let mut skip = |reason: String| p.skipped.push(json!({ "name": f["name"], "reason": reason }));
        let geometry: Value = serde_json::from_str(text(f, "polygon")).unwrap_or(Value::Null);
        if geometry["type"] != "Polygon" { skip("the outline is not a GeoJSON polygon".into()); continue; }
        let day = days_since(today, sown)?;
        let (from, to) = (f["judgeFromDay"].as_i64().ok_or("judgeFromDay is not a whole number")?, f["judgeToDay"].as_i64().ok_or("judgeToDay is not a whole number")?);
        if !(from..=to).contains(&day) { skip(format!("day {day}, judged from day {from} to {to}")); continue; }
        // The same crop in the same field, compared at the same number of days after sowing.
        let mut same: Vec<&str> = seasons.iter().filter(|s| s["fieldId"] == *id && s["crop"] == *crop && text(s, "sownOn") < sown).map(|s| text(s, "sownOn")).collect();
        same.sort();
        let same = &same[same.len().saturating_sub(5)..];
        if same.len() < min_seasons { skip(format!("{} earlier {crop} season(s) on record, {min_seasons} needed", same.len())); continue; }
        p.fields.push(json!({ "id": id, "name": f["name"], "crop": crop, "latitude": f["latitude"], "longitude": f["longitude"], "sownOn": sown, "day": day, "scoutPhone": f["scoutPhone"] }));
        p.windows.push(json!({ "fieldId": id, "sownOn": sown, "from": plus(today, -25)?, "to": plus(today, 1)?, "geometry": geometry }));
        for s in same { p.windows.push(json!({ "fieldId": id, "sownOn": s, "from": plus(s, day - 33)?, "to": plus(s, day + 9)?, "geometry": geometry })); }
    }
    Ok(p)
}

fn read_images(window: &Value, reply: &Value) -> Result<Vec<Value>> {
    let mut out = vec![];
    for entry in list(&reply["data"], "data")? {
        let mean = |id: &str| entry["outputs"][id]["bands"]["B0"]["stats"]["mean"].as_f64();
        let Some(clear) = mean("clear").filter(|c| *c > 0.0) else { continue }; // "NaN" when the field was outside the image
        let day = entry["interval"]["from"].as_str().and_then(|d| d.get(..10)).ok_or("bad interval")?;
        let green = mean("green").ok_or("no green value")?;
        out.push(json!({ "date": day, "day": days_since(day, text(window, "sownOn"))?, "ndvi": round(green / clear, 3), "clearPct": round(clear * 100.0, 0) }));
    }
    Ok(out)
}

fn water(reply: &Value) -> Option<Value> {
    let total = |key: &str| reply["daily"][key].as_array()?.iter().map(Value::as_f64).sum::<Option<f64>>().map(|t| round(t, 1));
    Some(json!({ "rainMm": total("precipitation_sum")?, "demandMm": total("et0_fao_evapotranspiration")? }))
}

fn pick(rows: &[Value], keys: &[&str], test: impl Fn(&Value) -> bool) -> Vec<Value> {
    rows.iter().filter(|r| test(r)).map(|r| Value::Object(keys.iter().map(|c| (c.to_string(), r[*c].clone())).collect())).collect()
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let id = sheet(k);
    let table = k.sheet_rows("Read fields", &id, "Fields")?;
    let seasons = k.sheet_rows("Read earlier seasons", &id, "Seasons")?;
    let log = k.sheet_rows("Read alert log", &id, "Alerts")?;
    let visits = k.sheet_rows("Read scout visits", &id, "Visits")?;
    let (log, visits, now) = (list(&log, "Alerts")?, list(&visits, "Visits")?, k.now());
    let min_seasons = k.setting_json("MIN_SEASONS", json!(2))?;
    let p = plan(list(&table, "Fields")?, list(&seasons, "Seasons")?, now.get(..10).ok_or("no date")?, min_seasons.as_u64().ok_or("MIN_SEASONS is not a whole number")? as usize)?;

    let mut images = vec![];
    for (i, w) in p.windows.iter().enumerate() {
        let body = json!({
            "input": { "bounds": { "geometry": w["geometry"] }, "data": [{ "type": "sentinel-2-l2a", "dataFilter": { "mosaickingOrder": "leastCC" } }] },
            "aggregation": { "timeRange": { "from": format!("{}T00:00:00Z", text(w, "from")), "to": format!("{}T00:00:00Z", text(w, "to")) }, "aggregationInterval": { "of": "P1D" }, "resx": 0.00009, "resy": 0.00009, "evalscript": EVALSCRIPT } });
        images.push(k.fetch("Measure greenness", "POST", "https://sh.dataspace.copernicus.eu/statistics/v1", Req { body: Some(body), auth: Some("bearer:CDSE_ACCESS_TOKEN"), item: Some(i), soft: true, ..Default::default() })?);
    }
    let mut weather = json!([]);
    if !p.fields.is_empty() {
        let join = |key: &str| p.fields.iter().map(|f| f[key].to_string()).collect::<Vec<_>>().join(",");
        let (lat, lon) = (join("latitude"), join("longitude"));
        let query = [("latitude", &*lat), ("longitude", &*lon), ("daily", "precipitation_sum,et0_fao_evapotranspiration"), ("past_days", "21"), ("forecast_days", "0"), ("timezone", "UTC")];
        weather = k.fetch("Fetch rain and water demand", "GET", "https://api.open-meteo.com/v1/forecast", Req { query: &query, soft: true, ..Default::default() })?;
        if weather.is_object() { weather = json!([weather]); } // a single field, or an error
    }
    let mut fields = vec![];
    for (i, f) in p.fields.iter().enumerate() {
        let mine: Vec<(&Value, &Value)> = p.windows.iter().zip(&images).filter(|(w, _)| w["fieldId"] == f["id"]).collect();
        let failed = mine.iter().any(|(_, reply)| !reply["error"].is_null());
        let (mut current, mut earlier) = (vec![], vec![]);
        if !failed {
            current = read_images(mine[0].0, mine[0].1)?;
            for (w, reply) in &mine[1..] { earlier.push(json!({ "sownOn": w["sownOn"], "images": read_images(w, reply)? })); }
        }
        fields.push(json!({ "id": f["id"], "name": f["name"], "crop": f["crop"], "sownOn": f["sownOn"], "day": f["day"], "scoutPhone": f["scoutPhone"],
            "failed": failed, "current": current, "seasons": earlier, "weather": water(&weather[i]),
            "events": pick(log, &["loggedAt", "event", "level", "drop"], |e| e["fieldId"] == f["id"] && e["sownOn"] == f["sownOn"]),
            "visits": pick(visits, &["visitedOn", "outcome"], |v| v["fieldId"] == f["id"] && text(v, "visitedOn") >= text(f, "sownOn")) }));
    }
    Ok(json!({ "now": now, "fields": fields, "skipped": p.skipped, "settings": {
        "visitFormUrl": k.setting("VISIT_FORM_URL", "https://forms.example.com/field-visit"), "minClearPct": k.setting_json("MIN_CLEAR_PCT", json!(70))?, "minSeasons": min_seasons,
        "stressZ": k.setting_json("STRESS_Z", json!(-1.5))?, "severeZ": k.setting_json("SEVERE_Z", json!(-2.5))?, "stressDrop": k.setting_json("STRESS_DROP", json!(0.08))?, "severeDrop": k.setting_json("SEVERE_DROP", json!(0.15))?,
        "sdFloor": k.setting_json("SD_FLOOR", json!(0.04))?, "answerDays": k.setting_json("ANSWER_DAYS", json!(4))?, "muteDays": k.setting_json("MUTE_DAYS", json!(21))? } }))
}

// Decide

/// How far one image is below the same field in earlier seasons at the same age.
fn score(image: &Image, seasons: &[Season], s: &Settings) -> Option<Score> {
    let average = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let values: Vec<f64> = seasons.iter().filter_map(|season| {
        let near: Vec<f64> = season.images.iter().filter(|o| o.clear_pct >= s.min_clear_pct && (o.day - image.day).abs() <= NEAR_DAYS).map(|o| o.ndvi).collect();
        (!near.is_empty()).then(|| average(&near))
    }).collect();
    if values.len() < s.min_seasons { return None; }
    let mean = average(&values);
    let sd = (values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (values.len() as f64 - 1.0)).sqrt();
    let (drop, z) = (round(mean - image.ndvi, 3), round((image.ndvi - mean) / sd.max(s.sd_floor), 2));
    let level = if z <= s.severe_z && drop >= s.severe_drop { "severe" } else if z <= s.stress_z && drop >= s.stress_drop { "stress" } else { "ok" };
    Some(Score { ndvi: image.ndvi, usual: round(mean, 2), drop, z, level, day: image.day })
}

/// The status and figures of a field, or the reason why it cannot be judged.
fn judge(f: &Field, now: &str, s: &Settings) -> Result<std::result::Result<(&'static str, Score), &'static str>> {
    if f.failed { return Ok(Err("the image service did not answer")); }
    let mut clear: Vec<&Image> = f.current.iter().filter(|o| o.clear_pct >= s.min_clear_pct).collect();
    clear.sort_by(|a, b| a.day.total_cmp(&b.day));
    let Some((latest, rest)) = clear.split_last() else { return Ok(Err("no clear image in 25 days")) };
    let Some(last) = score(latest, &f.seasons, s) else { return Ok(Err("too few clear images in earlier seasons")) };
    let before = rest.last().and_then(|o| score(o, &f.seasons, s));

    if last.ndvi <= 0.25 && rest.last().is_some_and(|o| round(o.ndvi - last.ndvi, 3) >= 0.3) {
        return Ok(Ok((if f.events.iter().any(|e| e.event == "cleared") { "open" } else { "cleared" }, last)));
    }

    // The log is a list of events. Anything after the last recovery is still open, unless a scout found no problem.
    let mut newest: Option<&Event> = None;
    for e in &f.events {
        if e.event == "recovered" { newest = None; } else if OPENING.contains(&e.event.as_str()) { newest = Some(e); }
    }
    let seen = f.visits.iter().max_by_key(|v| &v.visited_on);
    let answer = newest.and_then(|e| seen.filter(|v| v.visited_on.as_str() >= &e.logged_at[..10]));
    let dismissed = answer.filter(|v| v.outcome == "no problem");
    let open = if dismissed.is_some() { None } else { newest };

    let status = if last.level == "ok" {
        if open.is_some() && last.z > -1.0 && before.is_some_and(|b| b.z > -1.0) { "recovered" } else if open.is_some() { "open" } else { "ok" }
    } else if let Some(e) = open {
        let days = (DateTime::parse_from_rfc3339(now)? - DateTime::parse_from_rfc3339(&e.logged_at)?).num_milliseconds() as f64 / 86_400_000.0;
        if last.level == "severe" && e.level == "stress" && before.is_some_and(|b| b.level != "ok") { "worse" }
        else if ["visit", "worse"].contains(&e.event.as_str()) && answer.is_none() && days >= s.answer_days { "escalate" }
        else { "open" }
    } else if before.is_none_or(|b| b.level == "ok") {
        "watch" // one low image can be haze
    } else if let (Some(v), Some(e)) = (dismissed, newest) {
        if days_since(&now[..10], &v.visited_on)? <= s.mute_days && last.drop < round(e.drop + 0.05, 3) { "muted" } else { "visit" }
    } else { "visit" };
    Ok(Ok((status, last)))
}

fn hint(w: Option<&Weather>) -> String {
    let Some(w) = w else { return "No weather data.".into() };
    let facts = format!("{} mm of rain against {} mm of water demand in 21 days", w.rain_mm, w.demand_mm);
    if w.rain_mm < w.demand_mm * 0.3 { return format!("Dry: {facts}. Check soil moisture and irrigation first."); }
    if w.rain_mm > w.demand_mm * 2.0 { return format!("Very wet: {facts}. Check for standing water first."); }
    format!("Weather does not explain it: {facts}. Check pests, disease and nutrients first.")
}

/// Crops with many low fields. Keeps two visits per crop and marks the others as grouped.
fn shared_causes(known: &mut [Judged]) -> Vec<Value> {
    let mut shared = vec![];
    let crops: BTreeSet<&str> = known.iter().map(|j| j.f.crop.as_str()).collect();
    for crop in crops {
        let group: Vec<usize> = (0..known.len()).filter(|i| known[*i].f.crop == crop).collect();
        let low: Vec<usize> = group.iter().copied().filter(|i| known[*i].score.level != "ok" && known[*i].status != "watch").collect();
        let mut fresh: Vec<usize> = group.iter().copied().filter(|i| known[*i].status == "visit").collect();
        fresh.sort_by(|a, b| known[*a].score.z.total_cmp(&known[*b].score.z).then(known[*a].f.id.cmp(&known[*b].f.id)));
        if group.len() < 4 || low.len() * 2 < group.len() || fresh.len() < 3 { continue; }
        for i in &fresh[2..] { known[*i].status = "grouped"; }
        let listed = low.iter().map(|i| { let j = &known[*i]; format!("- {}: {} now, {} usual, z {}. {}", j.f.name, j.score.ndvi, j.score.usual, j.score.z, hint(j.f.weather.as_ref())) }).collect::<Vec<_>>().join("\n");
        let subject = format!("{} of {} {crop} fields are below normal", low.len(), group.len());
        let text = format!("{} of {} {crop} fields are less green than in earlier seasons at the same age. A shared cause such as weather, seed or fertiliser is likely.\n\n{listed}\n\nScouts were sent only to the two worst new ones: {} and {}.",
            low.len(), group.len(), known[fresh[0]].f.name, known[fresh[1]].f.name);
        shared.push(json!({ "crop": crop, "subject": subject, "text": text }));
    }
    shared
}

/// Text for the team and a short one for the scout.
fn messages(j: &Judged, s: &Settings) -> (String, String) {
    let (f, c) = (j.f, j.score);
    let (name, who) = (&f.name, format!("{} ({})", f.name, f.crop));
    let (numbers, form, hint) = (format!("NDVI {} on day {}, usually {}", c.ndvi, c.day, c.usual), format!("Report: {}", s.visit_form_url), hint(f.weather.as_ref()));
    match j.status {
        "visit" => (format!("{who} needs a visit. {numbers} ({}). {hint}", c.level), format!("Please visit {name}. {numbers}. {hint} {form}")),
        "worse" => (format!("{who} went from stress to severe. {numbers}. {hint}"), format!("{name} is getting worse. {numbers}. Please go today. {form}")),
        "escalate" => (format!("Nobody has reported a visit to {who}, which was asked for more than {} days ago. {numbers} ({}). Scout: {}. {hint}", s.answer_days, c.level, f.scout_phone), String::new()),
        "recovered" => (format!("{who} is back to normal. {numbers}."), String::new()),
        _ => (format!("{who} turned bare between two images. {numbers}."), format!("{name} looks bare since the last image. Was it harvested or cut? If not, please go and look. {form}")),
    }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, fields, skipped, settings } = serde_json::from_value(data)?;
    let mut missed: Vec<String> = skipped.iter().map(|m| format!("- {}: {}", m.name, m.reason)).collect();
    let mut known = vec![];
    for f in &fields {
        match judge(f, &now, &settings)? {
            Ok((status, score)) => known.push(Judged { f, status, score }),
            Err(reason) => missed.push(format!("- {}: {reason}", f.name)),
        }
    }
    let shared = shared_causes(&mut known);
    let (mut actions, mut rows) = (vec![], vec![]);
    for j in known.iter().filter(|j| !["open", "watch", "muted", "ok"].contains(&j.status)) {
        let (f, c) = (j.f, j.score);
        rows.push(json!({ "fieldId": f.id, "sownOn": f.sown_on, "event": j.status, "level": c.level, "ndvi": c.ndvi, "usual": c.usual, "drop": c.drop, "z": c.z }));
        if j.status == "grouped" { continue; }
        let (text, sms) = messages(j, &settings);
        actions.push(json!({ "action": j.status, "fieldId": f.id, "name": f.name, "phone": f.scout_phone, "text": text, "sms": sms }));
    }
    let counts: Vec<String> = LABELS.iter().map(|(key, label)| (known.iter().filter(|j| j.status == *key).count(), label)).filter(|c| c.0 > 0).map(|(n, label)| format!("{n} {label}")).collect();
    let counts = if counts.is_empty() { "no field could be judged".into() } else { counts.join(", ") };
    let table: Vec<Value> = fields.iter().map(|f| match known.iter().find(|j| j.f.id == f.id) {
        Some(j) => json!({ "id": f.id, "status": j.status, "level": j.score.level, "usual": j.score.usual, "drop": j.score.drop, "z": j.score.z }),
        None => json!({ "id": f.id, "status": "not judged", "level": null, "usual": null, "drop": null, "z": null }),
    }).collect();
    let tail = if missed.is_empty() { String::new() } else { format!("\nNot judged:\n{}", missed.join("\n")) };
    Ok(json!({ "fields": table, "actions": actions, "shared": shared, "rows": rows, "summary": format!("Field check {}: {counts}.{tail}", &now[..10]) }))
}

// Act

fn text_message(k: &mut Kit, step: &str, a: &Value) -> Result<()> {
    let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID"));
    let body = json!({ "From": k.setting("SMS_FROM", "+15005550006"), "To": a["phone"], "Body": a["sms"] });
    k.send(step, "POST", &url, Req { headers: &[("content-type", "application/x-www-form-urlencoded")], body: Some(body), auth: Some("basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (channel, agronomist) = (k.setting("SLACK_CHANNEL", "#agronomy"), k.setting("AGRONOMIST_EMAIL", "agronomist@example.com"));
    for a in list(&out["actions"], "actions")? {
        let (name, message) = (text(a, "name"), text(a, "text"));
        match text(a, "action") {
            "visit" => {
                text_message(k, "Text the scout", a)?;
                k.slack("Post new visit", &channel, &format!(":seedling: {message}"))?;
            }
            "worse" => {
                text_message(k, "Text the scout again", a)?;
                k.gmail("Email agronomist", &agronomist, &format!("Getting worse: {name}"), message)?;
            }
            "escalate" => {
                let manager = k.setting("MANAGER_EMAIL", "farm-manager@example.com");
                k.gmail("Email farm manager", &manager, &format!("No visit yet: {name}"), message)?;
            }
            "recovered" => { k.slack("Post recovery", &channel, &format!(":white_check_mark: {message}"))?; }
            _ => text_message(k, "Ask if it was harvested", a)?,
        }
    }
    for c in list(&out["shared"], "shared")? { k.gmail("Email shared cause", &agronomist, text(c, "subject"), text(c, "text"))?; }
    k.slack("Post summary", &channel, text(out, "summary"))?;
    let mut rows = list(&out["rows"], "rows")?.clone();
    for r in &mut rows { r["loggedAt"] = input["now"].clone(); }
    let id = sheet(k);
    k.sheet_append("Append alert log", &id, "Alerts", &LOG_COLUMNS, &rows)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
