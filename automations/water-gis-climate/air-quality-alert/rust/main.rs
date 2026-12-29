//! Air quality alerts per site from monitors and a model, with persistence. See ../README.md.
use adesk::chrono::{DateTime, Duration, SecondsFormat, Timelike, Utc};
use adesk::{json, Kit, Req, Result, Value};

const STATE_COLUMNS: [&str; 7] = ["siteId", "alerted", "below", "sentAt", "headsUpAt", "dataDown", "updatedAt"];
/// Upper PM2.5 limits (ug/m3) and AQI bounds of the six US AQI categories, 2024 table.
const BANDS: [(f64, f64, f64, f64); 6] = [(0.0, 9.0, 0.0, 50.0), (9.1, 35.4, 51.0, 100.0), (35.5, 55.4, 101.0, 150.0), (55.5, 125.4, 151.0, 200.0), (125.5, 225.4, 201.0, 300.0), (225.5, 325.4, 301.0, 500.0)];
const NAMES: [&str; 6] = ["Good", "Moderate", "Unhealthy for sensitive groups", "Unhealthy", "Very unhealthy", "Hazardous"];
const ADVICE: [&str; 6] = ["", "", "Keep sensitive people to light, short outdoor activity.", "Move outdoor activity indoors where you can. Sensitive people stay in.",
    "Cancel outdoor activity. Close windows and run filtration.", "Everyone stays indoors. Stop outdoor work that can wait."];

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn f(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
fn text(v: &Value) -> String { v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, String::from) }
fn yes(v: &Value) -> bool { *v == true || s(v).eq_ignore_ascii_case("true") }
fn whole(v: &Value) -> i64 { v.as_f64().or_else(|| s(v).parse().ok()).unwrap_or(0.0) as i64 }
fn or_null(v: &Value) -> Value { if s(v).is_empty() { Value::Null } else { v.clone() } }
fn when(t: &str) -> Result<DateTime<Utc>> { Ok(DateTime::parse_from_rfc3339(t)?.with_timezone(&Utc)) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn ops(k: &Kit) -> String { k.setting("OPS_CHANNEL", "#air-ops") }

// Collect

type Series = (Vec<Value>, Vec<Value>, Vec<Value>);

/// Slot 0 of each list is the newest complete hour.
fn series(hour: DateTime<Utc>, rows: &[Value], model: &Value) -> Result<Series> {
    let (mut monitor, mut past, mut forecast) = (vec![Value::Null; 12], vec![Value::Null; 12], vec![Value::Null; 6]);
    let number = |v: &Value| if v.is_number() { v.clone() } else { Value::Null };
    for r in rows {
        let seconds = (hour - when(s(&r["period"]["datetimeFrom"]["utc"]))?).num_seconds() - 3600;
        if (0..12 * 3600).contains(&seconds) && seconds % 3600 == 0 { monitor[(seconds / 3600) as usize] = number(&r["value"]); }
    }
    for (i, stamp) in list(&model["time"]).iter().enumerate() {
        let ago = (hour - when(&format!("{}:00Z", s(stamp)))?).num_hours();
        if (0..12).contains(&ago) { past[ago as usize] = number(&model["pm2_5"][i]); }
        if (-6..0).contains(&ago) { forecast[(-ago - 1) as usize] = number(&model["pm2_5"][i]); }
    }
    Ok((monitor, past, forecast))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let id = sheet(k);
    let sites = list(&k.sheet_rows("Read sites", &id, "Sites")?);
    let now = k.now();
    let at = when(&now)?;
    let hour = at.with_minute(0).and_then(|t| t.with_second(0)).and_then(|t| t.with_nanosecond(0)).ok_or("bad time")?;
    let state = list(&k.sheet_rows("Read site state", &id, "State")?);
    let join = |field: &str| sites.iter().map(|x| text(&x[field])).collect::<Vec<_>>().join(",");
    let (lat, lon) = (join("latitude"), join("longitude"));
    let query = [("latitude", &*lat), ("longitude", &*lon), ("hourly", "pm2_5"), ("past_hours", "12"), ("forecast_hours", "7")];
    let models = k.fetch("Fetch model forecast", "GET", "https://air-quality-api.open-meteo.com/v1/air-quality", Req { query: &query, ..Default::default() })?;
    let models = if models.is_array() { list(&models) } else { vec![models] };
    let from = (hour - Duration::hours(12)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut out = vec![];
    for (i, site) in sites.iter().enumerate() {
        let sensor = Some(text(&site["sensorId"])).filter(|x| !x.is_empty()).unwrap_or_else(|| "0".into());
        let query = [("datetime_from", &*from), ("limit", "24")];
        let answer = k.fetch("Read monitor", "GET", &format!("https://api.openaq.org/v3/sensors/{sensor}/hours"), Req { query: &query, item: Some(i), soft: true, auth: Some("header:X-API-Key:OPENAQ_API_KEY"), ..Default::default() })?;
        let model = models.get(i).ok_or("the model answered for too few sites")?;
        let (monitor, past, forecast) = series(hour, &list(&answer["results"]), &model["hourly"])?;
        let previous = state.iter().rfind(|r| r["siteId"] == site["siteId"]).map(|p| json!({ "alerted": whole(&p["alerted"]), "below": whole(&p["below"]),
            "sentAt": or_null(&p["sentAt"]), "headsUpAt": or_null(&p["headsUpAt"]), "dataDown": yes(&p["dataDown"]) }));
        out.push(json!({ "id": site["siteId"], "name": site["name"], "sensitive": yes(&site["sensitive"]), "channel": site["channel"], "email": site["email"],
            "phone": text(&site["phone"]), "monitor": monitor, "model": past, "forecast": forecast, "previous": previous }));
    }
    let settings = json!({ "reminderHours": k.setting_json("REMINDER_HOURS", json!(6))?, "clearHours": k.setting_json("CLEAR_HOURS", json!(3))?,
        "headsUpHours": k.setting_json("HEADS_UP_HOURS", json!(12))?, "stuckHours": k.setting_json("STUCK_HOURS", json!(6))? });
    Ok(json!({ "now": now, "settings": settings, "sites": out }))
}

// Decide

fn truncate(v: f64) -> f64 { (v * 10.0 + 1e-9).floor() / 10.0 }
fn level_of(v: f64) -> usize { BANDS.iter().position(|b| v <= b.1).unwrap_or(5) }
fn aqi_of(v: f64) -> i64 {
    let (lo, hi, a, b) = BANDS[level_of(v)];
    ((b - a) / (hi - lo) * (v - lo) + a + 0.5).floor() as i64
}

/// US EPA NowCast over hourly values; hours[0] is the newest complete hour.
fn nowcast(hours: &[Option<f64>]) -> Option<f64> {
    if hours.iter().take(3).flatten().count() < 2 { return None; }
    let high = hours.iter().flatten().copied().fold(f64::MIN, f64::max);
    let low = hours.iter().flatten().copied().fold(f64::MAX, f64::min);
    let weight = if high > 0.0 { (low / high).max(0.5) } else { 1.0 };
    let (mut factor, mut top, mut bottom) = (1.0, 0.0, 0.0);
    for v in hours {
        if let Some(v) = v { top += v * factor; bottom += factor; }
        factor *= weight;
    }
    Some(truncate(top / bottom))
}

/// A sensor that repeats one figure for hours, or reports the impossible, is not evidence.
fn clean(hours: &Value, stuck_hours: usize) -> (Vec<Option<f64>>, bool) {
    let values: Vec<Option<f64>> = list(hours).iter().map(|v| v.as_f64().filter(|v| (0.0..=1000.0).contains(v))).collect();
    let recent = &values[..stuck_hours.min(values.len())];
    let stuck = recent.len() == stuck_hours && recent.first().copied().flatten().is_some_and(|a| a > 0.0 && recent.iter().all(|v| *v == Some(a)));
    (if stuck { vec![None; values.len()] } else { values }, stuck)
}

struct Out { messages: Vec<Value>, sms: Vec<Value> }

impl Out {
    fn say(&mut self, site: &Value, route: u32, kind: &str, text: String) {
        self.messages.push(json!({ "route": route, "kind": kind, "siteId": site["id"], "site": site["name"], "channel": site["channel"], "email": site["email"], "text": text }));
    }
}

/// One site's reading and new state.
fn assess(site: &Value, now: &str, cfg: &Value, out: &mut Out) -> Result<(Value, Value)> {
    let prev = if site["previous"].is_null() { json!({ "alerted": 0, "below": 0, "sentAt": null, "headsUpAt": null, "dataDown": false }) } else { site["previous"].clone() };
    let mut state = json!({ "siteId": site["id"], "alerted": prev["alerted"], "below": prev["below"], "sentAt": prev["sentAt"], "headsUpAt": prev["headsUpAt"], "dataDown": false, "updatedAt": now });
    let at = when(now)?;
    let since = |t: &Value| -> Result<f64> { Ok(match t.as_str() { Some(t) => (at - when(t)?).num_seconds() as f64 / 3600.0, None => f64::INFINITY }) };
    let (values, stuck) = clean(&site["monitor"], f(&cfg["stuckHours"]) as usize);
    let measured = nowcast(&values);
    let modelled = nowcast(&list(&site["model"]).iter().map(Value::as_f64).collect::<Vec<_>>());
    let name = s(&site["name"]);
    let trigger = if site["sensitive"] == true { 2 } else { 3 };
    let Some(value) = measured.or(modelled) else {
        state["dataDown"] = json!(true);
        if prev["dataDown"] != true { out.say(site, 3, "nodata", format!("{name}: no usable air data from the monitor or the model. Judge conditions on site.")); }
        return Ok((json!({ "siteId": site["id"], "value": null, "level": null, "source": null }), state));
    };
    let source = if measured.is_some() { "monitor" } else { "model" };
    let level = level_of(value);
    let note = if source == "model" { Some(if stuck { "monitor stuck, model estimate".to_string() } else { "model estimate, no recent monitor data".to_string() }) }
        else { modelled.filter(|m| level_of(*m).abs_diff(level) >= 2).map(|m| format!("model disagrees: {}", NAMES[level_of(m)])) };
    let reading = format!("PM2.5 NowCast {value} µg/m³, AQI {}, {}{}", aqi_of(value), NAMES[level], note.map_or(String::new(), |n| format!(" ({n})")));
    let alerted = whole(&prev["alerted"]);
    if level >= trigger {
        state["below"] = json!(0);
        let worse = level as i64 > alerted;
        if worse || since(&prev["sentAt"])? >= f(&cfg["reminderHours"]) {
            state["alerted"] = json!(alerted.max(level as i64));
            state["sentAt"] = json!(now);
            let route = if level >= 4 && worse { 1 } else { 0 };
            out.say(site, route, if worse { "alert" } else { "reminder" }, format!("{}{name}: {reading}. {}", if worse { "" } else { "Still: " }, ADVICE[level]));
            if route == 1 && !s(&site["phone"]).is_empty() {
                out.sms.push(json!({ "phone": site["phone"], "text": format!("{name}: air is {} (AQI {}). {}", NAMES[level].to_lowercase(), aqi_of(value), ADVICE[level]) }));
            }
        }
    } else if alerted > 0 {
        // Several calm hours in a row before standing down, so the message does not flap.
        let below = whole(&prev["below"]) + 1;
        state["below"] = json!(below);
        if below as f64 >= f(&cfg["clearHours"]) {
            state["alerted"] = json!(0);
            state["below"] = json!(0);
            out.say(site, 2, "clear", format!("{name}: air has stayed below the action level for {} checks. {reading}. Normal activity can resume.", cfg["clearHours"]));
        }
    } else {
        let ahead = list(&site["forecast"]).iter().enumerate().find_map(|(i, v)| v.as_f64().map(|v| level_of(truncate(v))).filter(|l| *l >= trigger).map(|l| (i, l)));
        if let Some((i, expected)) = ahead {
            if since(&prev["headsUpAt"])? >= f(&cfg["headsUpHours"]) {
                state["headsUpAt"] = json!(now);
                out.say(site, 0, "headsup", format!("{name}: now {}. The model expects {} in about {} hour(s). Plan an indoor option.", NAMES[level], NAMES[expected], i + 1));
            }
        }
    }
    let shown = if value.fract() == 0.0 { json!(value as i64) } else { json!(value) };
    Ok((json!({ "siteId": site["id"], "value": shown, "level": level, "source": source }), state))
}

fn run(data: Value) -> Result<Value> {
    let (mut results, mut states, mut out) = (vec![], vec![], Out { messages: vec![], sms: vec![] });
    for site in list(&data["sites"]) {
        let (result, state) = assess(&site, s(&data["now"]), &data["settings"], &mut out)?;
        results.push(result);
        states.push(state);
    }
    out.messages.sort_by_key(|m| m["route"].as_u64());
    Ok(json!({ "results": results, "messages": out.messages, "states": states, "sms": out.sms }))
}

// Act

fn act(k: &mut Kit, _input: &Value, out: &Value) -> Result<()> {
    let ops = ops(k);
    for m in list(&out["messages"]) {
        let (channel, body) = (s(&m["channel"]), s(&m["text"]));
        match m["route"].as_u64() {
            Some(0) => { k.slack("Post advice", channel, body)?; }
            Some(1) => {
                k.slack("Post severe warning", channel, &format!(":rotating_light: {body}"))?;
                k.gmail("Email site manager", s(&m["email"]), &format!("Severe air quality at {}", s(&m["site"])), body)?;
            }
            Some(2) => { k.slack("Post all clear", channel, body)?; }
            _ => { k.slack("Report missing data", &ops, body)?; }
        }
    }
    let sms = list(&out["sms"]);
    if !sms.is_empty() {
        let listed = sms.iter().map(|m| format!("{}: {}", s(&m["phone"]), s(&m["text"]))).collect::<Vec<_>>().join("\n");
        if k.approval("Ask duty manager", &ops, &format!("Send these text messages?\n{listed}"))? {
            let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", k.setting("TWILIO_ACCOUNT_SID", "YOUR_ACCOUNT_SID"));
            let from = k.setting("SMS_FROM", "+15550100000");
            for m in &sms {
                let body = json!({ "From": from, "To": m["phone"], "Body": m["text"] });
                k.send("Send text", "POST", &url, Req { headers: &[("content-type", "application/x-www-form-urlencoded")], body: Some(body), auth: Some("basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN"), ..Default::default() })?;
            }
        } else {
            k.slack("Note texts not sent", &ops, "Text messages were not approved. Site channels and emails were still sent.")?;
        }
    }
    let id = sheet(k);
    k.sheet_append("Save site state", &id, "State", &STATE_COLUMNS, &list(&out["states"]))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
