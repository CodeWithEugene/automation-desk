//! Flood gauge early warning. See ../README.md.
use adesk::chrono::{DateTime, NaiveDateTime, Utc};
use adesk::{encode, json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

const LABELS: [&str; 5] = ["No flooding", "Action stage", "Minor flooding", "Moderate flooding", "Major flooding"];
const NOTICE: &str = "Automated notice from provisional gauge data. Follow official National Weather Service warnings.";
const READ_STATE: &str = r#"SELECT gauge_id, level, to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI"Z"') AS opened_at,
    to_char(notified_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI"Z"') AS notified_at, peak_ft::float8 AS peak_ft, page_key,
    to_char(escalated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI"Z"') AS escalated_at, faults,
    to_char(faults_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI"Z"') AS faults_at, stages FROM flood_state"#;
const SAVE_STATE: &str = r#"INSERT INTO flood_state (gauge_id, level, opened_at, notified_at, peak_ft, page_key, escalated_at, faults, faults_at, stages)
    SELECT "gaugeId", level, "openedAt", "notifiedAt", "peakFt", "pageKey", "escalatedAt", faults, "faultsAt", stages
    FROM json_to_recordset($1::json) AS r("gaugeId" text, level int, "openedAt" timestamptz, "notifiedAt" timestamptz, "peakFt" numeric, "pageKey" text, "escalatedAt" timestamptz, faults text, "faultsAt" timestamptz, stages jsonb)
    ON CONFLICT (gauge_id) DO UPDATE SET level = excluded.level, opened_at = excluded.opened_at, notified_at = excluded.notified_at, peak_ft = excluded.peak_ft, page_key = excluded.page_key,
    escalated_at = excluded.escalated_at, faults = excluded.faults, faults_at = excluded.faults_at, stages = coalesce(excluded.stages, flood_state.stages) RETURNING gauge_id"#;
const SAVE_LOG: &str = r#"INSERT INTO flood_log (decided_at, gauge_id, level, basis, action, stage_ft, rate_ft_per_hour, crest_ft, faults)
    SELECT "decidedAt", "gaugeId", level, basis, action, "stageFt", "rateFtPerHour", "crestFt", faults
    FROM json_to_recordset($1::json) AS r("decidedAt" timestamptz, "gaugeId" text, level int, basis text, action text, "stageFt" numeric, "rateFtPerHour" numeric, "crestFt" numeric, faults text)
    ON CONFLICT (decided_at, gauge_id) DO NOTHING RETURNING gauge_id"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, gauges: Vec<Gauge>, open_pages: Vec<OpenPage>, settings: Limits }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gauge { id: String, name: String, contact: String, rise_limit: f64, stages: Vec<Option<f64>>, nws: Option<Reading>, readings: Vec<Reading>, forecast: Option<Forecast>, state: State }

#[derive(Deserialize, Clone)]
struct Reading { time: String, ft: f64 }

#[derive(Deserialize)]
struct Forecast { issued: String, points: Vec<Reading> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenPage { key: String, created_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct State { level: usize, opened_at: Option<String>, notified_at: Option<String>, peak_ft: Option<f64>, page_key: Option<String>, escalated_at: Option<String>, faults: Vec<String>, faults_at: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits { spike_ft: f64, stale_minutes: f64, rate_window_hours: f64, projection_hours: f64, lookahead_hours: f64, forecast_firm_hours: f64, forecast_max_age_hours: f64,
    hysteresis_ft: f64, hold_minutes: f64, update_hours: f64, ack_minutes: f64, datum_tolerance_ft: f64 }

struct Jump { from: f64, to: f64 }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }

// Collect

fn iso(t: &Value) -> Result<String> { Ok(DateTime::parse_from_rfc3339(t.as_str().ok_or("missing time")?)?.with_timezone(&Utc).format("%Y-%m-%dT%H:%MZ").to_string()) }
/// The NWS writes -999 and -9999 for "none".
fn real(v: &Value) -> Option<f64> { v.as_f64().filter(|n| *n > -900.0) }

/// A site can carry several stage sensors, such as pool and tailwater. Use the one that agrees with the NWS.
fn readings_of(usgs_id: &str, features: &[Value], nws: Option<f64>) -> Result<Vec<Value>> {
    let mut series: BTreeMap<&str, BTreeMap<String, f64>> = BTreeMap::new();
    for p in features.iter().map(|f| &f["properties"]) {
        let Some(ft) = p["value"].as_str().and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > -900.0) else { continue };
        if p["monitoring_location_id"] != format!("USGS-{usgs_id}") || p["unit_of_measure"] != "ft" { continue; }
        series.entry(p["time_series_id"].as_str().unwrap_or("")).or_default().insert(iso(&p["time"])?, ft);
    }
    let gap = |s: &BTreeMap<String, f64>| match (nws, s.values().next_back()) { (Some(n), Some(ft)) => (ft - n).abs(), _ => 0.0 };
    let best = series.into_values().min_by(|a, b| gap(a).total_cmp(&gap(b))).unwrap_or_default();
    Ok(best.into_iter().map(|(time, ft)| json!({ "time": time, "ft": ft })).collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = format!("{}Z", k.now().get(..16).ok_or("no date")?);
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let rows = k.sheet_rows("Read gauge list", &sheet, "Gauges")?;
    let mut seen = HashSet::new();
    let gauges: Vec<(&str, String, &Value)> = list(&rows, "Gauges")?.iter().filter_map(|g| {
        let id = g["nwsId"].as_str().filter(|s| !s.is_empty())?;
        let usgs = g["usgsId"].as_str().map(String::from).unwrap_or_else(|| g["usgsId"].to_string());
        seen.insert(id).then(|| (id, format!("{usgs:0>8}"), g)) // a sheet may drop the leading zero
    }).collect();
    if gauges.is_empty() { return Err("The Gauges tab has no rows with an nwsId".into()); }
    let states = k.sql_rows("Read gauge state", READ_STATE, &[])?;
    let ids = gauges.iter().map(|g| format!("USGS-{}", g.1)).collect::<Vec<_>>().join(",");
    let query = [("f", "json"), ("monitoring_location_id", &*ids), ("parameter_code", "00065"), ("time", "PT6H"),
        ("properties", "monitoring_location_id,time_series_id,time,value,unit_of_measure"), ("limit", "10000")];
    let usgs = k.fetch("Fetch USGS stages", "GET", "https://api.waterdata.usgs.gov/ogcapi/v1/collections/continuous/items", Req { query: &query, auth: Some("header:X-Api-Key:USGS_API_KEY"), ..Default::default() })?;
    let service = k.setting("PAGERDUTY_SERVICE", "YOUR_SERVICE_ID");
    let query = [("service_ids[]", &*service), ("statuses[]", "triggered"), ("limit", "100")];
    let pages = k.fetch("Fetch open pages", "GET", "https://api.pagerduty.com/incidents", Req { query: &query, auth: Some("header:Authorization:PAGERDUTY_AUTH"), ..Default::default() })?;
    let default_rise = k.setting_json("DEFAULT_RISE_LIMIT", json!(1))?;

    let mut out = vec![];
    for (i, (id, usgs_id, g)) in gauges.iter().enumerate() {
        let url = format!("https://api.water.noaa.gov/nwps/v1/gauges/{}", encode(id));
        // If the NWS does not answer, the USGS stage and the saved flood stages still work.
        let info = k.fetch("Fetch flood stages", "GET", &url, Req { item: Some(i), ..Default::default() }).unwrap_or_default();
        let f = k.fetch("Fetch river forecast", "GET", &format!("{url}/stageflow/forecast"), Req { item: Some(i), ..Default::default() }).unwrap_or_default();
        let s = list(&states, "state")?.iter().find(|r| r["gauge_id"] == **id).cloned().unwrap_or_default();
        let observed = &info["status"]["observed"];
        let nws = real(&observed["primary"]).filter(|_| observed["primaryUnit"] == "ft");
        let stages: Vec<Option<f64>> = ["action", "minor", "moderate", "major"].iter().enumerate()
            .map(|(n, c)| g[format!("{c}Ft")].as_f64().or(real(&info["flood"]["categories"][c]["stage"])).or(s["stages"][n].as_f64())).collect();
        let mut points = vec![];
        if f["primaryUnits"] == "ft" {
            for p in list(&f["data"], "forecast")? { if let Some(ft) = real(&p["primary"]) { points.push(json!({ "time": iso(&p["validTime"])?, "ft": ft })); } }
        }
        let faults: Vec<&str> = s["faults"].as_str().unwrap_or("").split(',').filter(|c| !c.is_empty()).collect();
        out.push(json!({ "id": id, "name": g["name"], "contact": g["contactEmail"].as_str().unwrap_or(""), "riseLimit": if g["riseFtPerHour"].is_number() { &g["riseFtPerHour"] } else { &default_rise },
            "stages": stages, "nws": match nws { Some(ft) => json!({ "ft": ft, "time": iso(&observed["validTime"])? }), None => Value::Null },
            "readings": readings_of(usgs_id, list(&usgs["features"], "features")?, nws)?,
            "forecast": if points.is_empty() { Value::Null } else { json!({ "issued": iso(&f["issuedTime"])?, "points": points }) },
            "state": { "level": s["level"].as_u64().unwrap_or(0), "openedAt": s["opened_at"], "notifiedAt": s["notified_at"], "peakFt": s["peak_ft"], "pageKey": s["page_key"],
                "escalatedAt": s["escalated_at"], "faults": faults, "faultsAt": s["faults_at"] } }));
    }
    let mut open = vec![];
    for p in list(&pages["incidents"], "incidents")? { open.push(json!({ "key": p["incident_key"], "createdAt": iso(&p["created_at"])? })); }
    let limits = json!({ "spikeFt": 2, "staleMinutes": 120, "rateWindowHours": 2, "projectionHours": 3, "lookaheadHours": 48, "forecastFirmHours": 24, "forecastMaxAgeHours": 30,
        "hysteresisFt": 0.3, "holdMinutes": 180, "updateHours": 6, "ackMinutes": 15, "datumToleranceFt": 0.5 });
    Ok(json!({ "now": now, "gauges": out, "openPages": open, "settings": k.setting_json("LIMITS", limits)? }))
}

// Decide

/// Minutes between two times. NaN when either is missing, so that every comparison with it is false.
fn minutes(from: &str, to: &str) -> f64 {
    let parse = |t| NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%MZ");
    match (parse(from), parse(to)) { (Ok(a), Ok(b)) => (b - a).num_seconds() as f64 / 60.0, _ => f64::NAN }
}
fn utc(t: &str) -> String { format!("{} {} UTC", &t[..10], &t[11..16]) }

/// Drops one-reading spikes. A jump in the newest reading cannot be judged yet, so it is held back and reported.
fn clean(readings: &[Reading], spike_ft: f64) -> (Vec<Reading>, Option<Jump>) {
    let mut kept: Vec<Reading> = readings.iter().enumerate().filter(|(i, r)| {
        if *i == 0 || i + 1 == readings.len() { return true; }
        let (a, b) = (readings[i - 1].ft, readings[i + 1].ft);
        let (up, down) = (r.ft - a, r.ft - b);
        !(up.abs() > spike_ft && down.abs() > spike_ft && up * down > 0.0 && (a - b).abs() <= spike_ft)
    }).map(|(_, r)| r.clone()).collect();
    if let [.., before, last] = &kept[..] {
        if (last.ft - before.ft).abs() > spike_ft && minutes(&before.time, &last.time) <= 30.0 {
            let jump = Jump { from: before.ft, to: last.ft };
            kept.pop();
            return (kept, Some(jump));
        }
    }
    (kept, None)
}

/// Least-squares slope in ft per hour, so that waves and rounding do not look like a rise.
fn rise_rate(readings: &[Reading], window_hours: f64) -> Option<f64> {
    let end = &readings.last()?.time;
    let points: Vec<(f64, f64)> = readings.iter().map(|r| (-minutes(&r.time, end) / 60.0, r.ft)).filter(|p| p.0 >= -window_hours).collect();
    if points.len() < 4 || -points[0].0 < window_hours / 2.0 { return None; }
    let n = points.len() as f64;
    let (mx, my) = (points.iter().fold(0.0, |s, p| s + p.0) / n, points.iter().fold(0.0, |s, p| s + p.1) / n);
    Some(points.iter().fold(0.0, |s, p| s + (p.0 - mx) * (p.1 - my)) / points.iter().fold(0.0, |s, p| s + (p.0 - mx) * (p.0 - mx)))
}

fn category(stages: &[Option<f64>], ft: f64) -> usize { stages.iter().rposition(|s| s.is_some_and(|s| ft >= s)).map_or(0, |i| i + 1) }

struct Found { change: Option<Value>, fault: Option<Value>, escalation: Option<Value>, row: Value, level: usize }

fn assess(g: &Gauge, now: &str, open_pages: &[OpenPage], cfg: &Limits) -> Found {
    let (state, name) = (&g.state, &g.name);
    let known: Vec<f64> = g.stages.iter().flatten().copied().collect();
    let ordered = known.windows(2).all(|w| w[1] > w[0]);
    let stages = if ordered { g.stages.clone() } else { vec![None; 4] };
    let usable = ordered && !known.is_empty();

    let (kept, jump) = clean(&g.readings, cfg.spike_ft);
    let newest = kept.last();
    let stage = newest.filter(|r| minutes(&r.time, now) <= cfg.stale_minutes).map(|r| r.ft);
    let rate = stage.and_then(|_| rise_rate(&kept, cfg.rate_window_hours));

    let mut faults: Vec<(&str, String)> = vec![];
    match newest {
        None => faults.push(("no-data", "no usable reading in the last 6 hours".into())),
        Some(r) if stage.is_none() => faults.push(("stale", format!("the last reading, {} ft, is {} h old", r.ft, round(minutes(&r.time, now) / 60.0, 1)))),
        _ => {}
    }
    if let Some(j) = &jump { faults.push(("jump", format!("jumped from {} to {} ft in one reading, waiting for the next reading to confirm it", j.from, j.to))); }
    if !ordered { faults.push(("order", "flood stages are out of order".into())); }
    else if !usable { faults.push(("stages", "no flood stages in the gauge list or from the National Weather Service".into())); }
    if g.contact.is_empty() { faults.push(("contact", "no contact email in the gauge list".into())); }
    // The two services should show the same water. If not, the stages may belong to another datum or sensor.
    if let Some(nws) = &g.nws {
        let off = |r: &Reading| minutes(&r.time, &nws.time).abs();
        if let Some(near) = kept.iter().min_by(|a, b| off(a).total_cmp(&off(b))) {
            if off(near) <= 30.0 && round(near.ft - nws.ft, 2).abs() > cfg.datum_tolerance_ft {
                faults.push(("datum", format!("USGS reads {} ft where the National Weather Service shows {} ft, so the flood stages may not apply", near.ft, nws.ft)));
            }
        }
    }

    let observed = stage.map_or(0, |s| category(&stages, s));
    let next = (observed + 1..=stages.len()).find_map(|i| stages[i - 1].map(|ft| (i, ft)));
    let (mut projected, mut fast_only) = (0, false);
    if let (Some(s), Some(r)) = (stage, rate.filter(|r| *r >= g.rise_limit)) {
        let ahead = category(&stages, s + r * cfg.projection_hours);
        projected = ahead.min(next.map_or(observed, |n| n.0)).max(1); // a straight line is trusted for one category only
        fast_only = ahead == 0;
    }
    let (mut crest, mut forecast): (Option<&Reading>, usize) = (None, 0);
    if let Some(f) = g.forecast.as_ref().filter(|f| minutes(&f.issued, now) <= cfg.forecast_max_age_hours * 60.0) {
        let points: Vec<&Reading> = f.points.iter().filter(|p| { let m = minutes(now, &p.time); m > 0.0 && m <= cfg.lookahead_hours * 60.0 }).collect();
        for p in &points { if crest.is_none_or(|c| p.ft > c.ft) { crest = Some(p); } }
        forecast = crest.map_or(0, |c| category(&stages, c.ft));
        let crossing = points.iter().find(|p| forecast > 1 && category(&stages, p.ft) >= forecast);
        if crossing.is_some_and(|p| minutes(now, &p.time) > cfg.forecast_firm_hours * 60.0) { forecast = 1; }
    }

    let mut level = observed.max(projected).max(forecast);
    let mut basis = if level == 0 { "none" } else if observed == level { "observed" } else if projected == level { if fast_only { "rise" } else { "projected" } } else { "forecast" };
    let since = |t: &Option<String>| minutes(t.as_deref().unwrap_or(""), now);
    if state.level > level {
        let blind = stage.is_none() || (!usable && state.level >= 2);
        let near = matches!((stage, stages[state.level - 1]), (Some(s), Some(line)) if s > line - cfg.hysteresis_ft);
        if blind || near || since(&state.notified_at) < cfg.hold_minutes { (level, basis) = (state.level, "held"); }
    }
    let kind = if level > state.level { if state.level == 0 { "new" } else { "raise" } }
        else if level < state.level { if level == 0 { "clear" } else { "lower" } }
        else if level >= 2 && since(&state.notified_at) >= cfg.update_hours * 60.0 { "update" } else { "none" };

    let opened = if level == 0 { None } else if state.level == 0 { Some(now.to_string()) } else { state.opened_at.clone() };
    let peak = [state.peak_ft, stage].into_iter().flatten().reduce(f64::max);
    let severe = level >= 3 && (kind == "new" || kind == "raise");
    let page_key = if level == 0 { None } else if severe { Some(format!("flood-{}-{}-{level}", g.id, opened.as_deref().unwrap_or(""))) } else { state.page_key.clone() };
    let worst = level.max(state.level);

    let change = (kind != "none").then(|| {
        let label = LABELS[level];
        let title = match (kind, basis) {
            ("clear", _) => format!("Back below action stage at {name}"),
            ("lower", _) => format!("Down to {} at {name}", label.to_lowercase()),
            ("update", _) => format!("Still {} at {name}", label.to_lowercase()),
            (_, "rise") => format!("Fast rise at {name}"),
            (_, "observed") => format!("{label} reached at {name}"),
            (_, "projected") => format!("{label} expected soon at {name}"),
            _ => format!("{label} forecast at {name}"),
        };
        let mut lines = vec![];
        if let (Some(s), Some(r)) = (stage, newest) {
            let tenth = rate.map(|r| round(r, 1));
            let trend = match tenth { None => "trend unknown".into(), Some(r) if r >= 0.1 => format!("rising {r} ft/h"), Some(r) if r <= -0.1 => format!("falling {} ft/h", r.abs()), _ => "steady".to_string() };
            lines.push(format!("Stage {s} ft at {}, {trend}.", utc(&r.time)));
            if let Some((i, line)) = next.filter(|_| kind != "clear") {
                let hours = rate.filter(|_| tenth >= Some(0.1)).map(|r| round((line - s) / r, 1)).filter(|h| *h <= 24.0);
                lines.push(format!("{} starts at {line} ft{}.", LABELS[i], hours.map(|h| format!(", about {h} h away at this rate")).unwrap_or_default()));
            }
        } else { lines.push("No current reading from this gauge.".into()); }
        if let Some(c) = crest.filter(|c| category(&stages, c.ft) > 0) { lines.push(format!("Forecast crest {} ft ({}) at {}.", c.ft, LABELS[category(&stages, c.ft)].to_lowercase(), utc(&c.time))); }
        if let Some(p) = peak.filter(|_| kind == "clear") { lines.push(format!("The highest stage seen was {p} ft.")); }
        lines.push(NOTICE.into());
        json!({ "gaugeId": g.id, "name": name, "kind": kind, "route": if kind == "clear" { "clear" } else if severe { "severe" } else if worst >= 2 { "flood" } else { "watch" }, "level": level, "previousLevel": state.level,
            "basis": basis, "contact": g.contact, "email": !g.contact.is_empty() && worst >= 2, "pageKey": page_key.as_ref().filter(|_| severe), "title": title, "text": lines.join("\n") })
    });

    let codes: Vec<&str> = faults.iter().map(|f| f.0).collect();
    let tell = codes.iter().any(|c| !state.faults.iter().any(|f| f == c)) || (!codes.is_empty() && since(&state.faults_at) >= 1440.0);
    let blind_in_flood = state.level >= 2 && (codes.contains(&"stale") || codes.contains(&"no-data"));
    let flood_jump = jump.is_some_and(|j| j.to > j.from && category(&stages, j.to) >= 2);
    let fault = tell.then(|| json!({ "gaugeId": g.id, "name": name, "codes": codes.join(","), "page": blind_in_flood || flood_jump, "ticket": codes.iter().any(|c| *c != "jump"),
        "key": format!("gauge-{}-{now}", g.id), "title": format!("Gauge problem at {name}{}", if blind_in_flood { " during high water" } else { "" }),
        "text": faults.iter().map(|f| format!("- {}", f.1)).collect::<Vec<_>>().join("\n") }));

    let page = open_pages.iter().find(|p| Some(&p.key) == state.page_key.as_ref());
    let waited = page.map_or(0.0, |p| minutes(&p.created_at, now).floor());
    let late = page.is_some() && page_key == state.page_key && state.escalated_at.is_none() && waited >= cfg.ack_minutes;
    let escalation = late.then(|| json!({ "gaugeId": g.id, "name": name, "title": format!("Unanswered flood page for {name}"),
        "text": format!("Nobody has acknowledged the page after {waited} minutes. Current level: {}{}. Please call the duty officer.", LABELS[level].to_lowercase(), stage.map_or(", no current reading".into(), |s| format!(", {s} ft"))) }));

    let row = json!({ "decidedAt": now, "gaugeId": g.id, "level": level, "basis": basis, "action": kind, "stageFt": stage, "rateFtPerHour": rate.map(|r| round(r, 2)), "crestFt": crest.map(|c| c.ft), "openedAt": opened,
        "notifiedAt": if kind != "none" { Some(now) } else if level > 0 { state.notified_at.as_deref() } else { None }, "peakFt": peak.filter(|_| level > 0),
        "escalatedAt": if late { Some(now) } else if page_key == state.page_key { state.escalated_at.as_deref() } else { None }, "pageKey": page_key, "faults": codes.join(","),
        "faultsAt": if tell { Some(now) } else if codes.is_empty() { None } else { state.faults_at.as_deref() }, "stages": usable.then_some(&g.stages) });
    Found { change, fault, escalation, row, level }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, gauges, open_pages, settings } = serde_json::from_value(data)?;
    let results: Vec<Found> = gauges.iter().map(|g| assess(g, &now, &open_pages, &settings)).collect();
    let pick = |get: fn(&Found) -> Option<&Value>| results.iter().filter_map(get).cloned().collect::<Vec<Value>>();
    Ok(json!({ "highestLevel": results.iter().map(|r| r.level).max().unwrap_or(0), "changes": pick(|r| r.change.as_ref()), "faults": pick(|r| r.fault.as_ref()),
        "escalations": pick(|r| r.escalation.as_ref()), "rows": pick(|r| Some(&r.row)) }))
}

// Act

fn page(k: &mut Kit, step: &str, title: &str, key: &str, text: &str) -> Result<()> {
    let from = k.setting("PAGERDUTY_FROM", "duty@example.com");
    let body = json!({ "incident": { "type": "incident", "title": title, "service": { "id": k.setting("PAGERDUTY_SERVICE", "YOUR_SERVICE_ID"), "type": "service_reference" },
        "body": { "type": "incident_body", "details": text }, "urgency": "high", "incident_key": key } });
    k.send(step, "POST", "https://api.pagerduty.com/incidents", Req { headers: &[("From", &from)], body: Some(body), auth: Some("header:Authorization:PAGERDUTY_AUTH"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, _input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#flood-watch");
    fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or("") }
    for c in list(&out["changes"], "changes")? {
        let (title, body) = (text(c, "title"), text(c, "text"));
        if c["route"] == "severe" { page(k, "Page duty officer", title, text(c, "pageKey"), body)?; }
        let (step, icon) = match text(c, "route") { "clear" => ("Post all clear", ":white_check_mark:"), "watch" => ("Post watch note", ":eyes:"), _ => ("Post flood alert", ":rotating_light:") };
        k.slack(step, &channel, &format!("{icon} *{title}*\n{body}"))?;
        if c["email"] == true { k.gmail("Email site contact", text(c, "contact"), title, body)?; }
    }
    for f in list(&out["faults"], "faults")? {
        let (title, body) = (text(f, "title"), text(f, "text"));
        if f["page"] == true { page(k, "Page about gauge", title, text(f, "key"), body)?; }
        k.slack("Post gauge problem", &channel, &format!(":wrench: *{title}*\n{body}"))?;
        if f["ticket"] == true {
            let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
            let issue = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": title, "description": body } });
            k.send("Open repair ticket", "POST", &url, Req { body: Some(issue), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
        }
    }
    for e in list(&out["escalations"], "escalations")? {
        let deputy = k.setting("DEPUTY_EMAIL", "deputy@example.com");
        k.gmail("Email the deputy", &deputy, text(e, "title"), text(e, "text"))?;
        k.slack("Post escalation", &channel, &format!("<!channel> *{}*\n{}", text(e, "title"), text(e, "text")))?;
    }
    // After the messages, so a failed run repeats an alert and never loses one.
    k.sql_write("Save gauge state", SAVE_STATE, &[out["rows"].clone()])?;
    k.sql_write("Log decisions", SAVE_LOG, &[out["rows"].clone()])?;
    let url = k.setting("HEARTBEAT_URL", "https://hc-ping.com/YOUR_CHECK_ID");
    k.send("Ping the watchdog", "GET", &url, Req::default())?;
    Ok(())
}

adesk::automation!(build_input, run, act);
