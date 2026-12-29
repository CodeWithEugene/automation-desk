//! Satellite fire alerts for a list of sites. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::HashMap;

const FILES: &str = "https://firms.modaps.eosdis.nasa.gov/data/active_fire";
const FEEDS: [(&str, &str); 4] = [("Suomi NPP", "suomi-npp-viirs-c2/csv/SUOMI_VIIRS_C2"), ("NOAA-20", "noaa-20-viirs-c2/csv/J1_VIIRS_C2"), ("NOAA-21", "noaa-21-viirs-c2/csv/J2_VIIRS_C2"), ("MODIS", "modis-c6.1/csv/MODIS_C6_1")];
const COLUMNS: [&str; 7] = ["siteId", "at", "action", "level", "distanceKm", "latitude", "longitude"];

#[derive(Deserialize)]
struct Input { now: String, sites: Vec<Site>, rejected: Vec<String>, feeds: Vec<Feed>, detections: Vec<Detection>, wind: HashMap<String, Vec<Wind>>, #[serde(rename = "heatSources")] heat: Vec<Heat>, open: Vec<Open>, settings: Settings }
#[derive(Deserialize)]
struct Site { id: String, name: String, latitude: f64, longitude: f64, #[serde(rename = "radiusKm")] radius: f64, #[serde(rename = "alertKm")] alert: f64, email: String, phone: String }
#[derive(Deserialize)]
struct Feed { name: String, #[serde(rename = "newestAt")] newest: Option<String> }
#[derive(Deserialize)]
struct Detection { satellite: String, latitude: f64, longitude: f64, at: String, confidence: String, #[serde(rename = "frpMw")] frp: f64 }
#[derive(Deserialize)]
struct Wind { at: String, #[serde(rename = "speedKmh")] speed: Option<f64>, #[serde(rename = "directionDeg")] direction: Option<f64> }
#[derive(Deserialize)]
struct Heat { latitude: f64, longitude: f64, #[serde(rename = "radiusKm")] radius: f64, #[serde(rename = "maxFrpMw")] max_frp: f64 }
#[derive(Deserialize)]
struct Open { #[serde(rename = "siteId")] id: String, level: Level, #[serde(rename = "distanceKm")] km: Option<f64>, latitude: Option<f64>, longitude: Option<f64> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { watch_km: f64, cluster_km: f64, critical_hours: f64, warning_hours: f64, duty_email: String, duty_phone: String }

#[derive(Deserialize, Clone, Copy, PartialEq, PartialOrd)]
#[serde(rename_all = "lowercase")]
enum Level { Clear, Watch, Warning, Critical }
impl Level {
    fn name(self) -> &'static str { ["clear", "watch", "warning", "critical"][self as usize] }
    fn icon(self) -> &'static str { ["", ":eyes:", ":fire:", ":rotating_light:"][self as usize] }
    fn route(self) -> &'static str { ["", "post", "email", "page"][self as usize] }
}

type Point = (f64, f64);
struct Threat { level: Level, km: f64, hours: Option<f64>, sure: bool, satellites: Vec<String>, newest: String, count: usize, frp: f64, at: Point }

fn hours_at(iso: &str) -> Result<f64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis() as f64 / 3_600_000.0) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
/// A sheet cell as text, whether it holds text or a number.
fn cell(v: &Value) -> String { v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, String::from) }

// Collect

fn check_sites(rows: &Value, email: &str, phone: &str) -> (Vec<Value>, Vec<String>) {
    let (mut sites, mut rejected) = (Vec::<Value>::new(), vec![]);
    for s in list(rows) {
        let id = cell(&s["id"]);
        let inside = |key: &str, low: f64, high: f64| s[key].as_f64().is_some_and(|v| (low..=high).contains(&v));
        let problem = if !inside("latitude", -90.0, 90.0) || !inside("longitude", -180.0, 180.0) { "latitude or longitude is not valid" }
            else if !inside("radiusKm", 0.0, 100.0) || !inside("alertKm", 0.0, 100.0) { "radiusKm and alertKm must be numbers from 0 to 100" }
            else if sites.iter().any(|o| o["id"] == id) { "the id is used twice" } else { "" };
        if !problem.is_empty() { rejected.push(format!("{id}: {problem}")); continue; }
        let or = |v: String, other: &str| if v.is_empty() { other.to_string() } else { v };
        sites.push(json!({ "id": id, "name": s["name"], "latitude": s["latitude"], "longitude": s["longitude"], "radiusKm": s["radiusKm"], "alertKm": s["alertKm"],
            "email": or(cell(&s["email"]), email), "phone": or(cell(&s["phone"]), phone) }));
    }
    (sites, rejected)
}

fn grade(c: &str) -> &str {
    match c.parse::<u32>() { Ok(n) if n < 30 => "low", Ok(n) if n < 80 => "nominal", Ok(_) => "high", Err(_) => c } // MODIS gives 0 to 100
}

/// Newest detection time and the detections near a site.
fn read_feed(name: &str, csv: &str, sites: &[Value]) -> (Option<String>, Vec<Value>) {
    let mut lines = csv.trim().lines().map(|l| l.split(',').collect::<Vec<_>>());
    let head = lines.next().unwrap_or_default();
    let columns: Option<Vec<usize>> = ["latitude", "longitude", "acq_date", "acq_time", "confidence", "frp"].iter().map(|c| head.iter().position(|h| h == c)).collect();
    let (mut newest, mut near) = (None::<String>, vec![]);
    let Some(columns) = columns else { return (None, near) };
    let shape = |s: &str, pattern: &str| s.len() == pattern.len() && s.bytes().zip(pattern.bytes()).all(|(a, p)| if p == b'0' { a.is_ascii_digit() } else { a == p });
    for line in lines {
        let get = |i: usize| line.get(columns[i]).copied().unwrap_or_default();
        let (day, time) = (get(2), format!("{:0>4}", get(3)));
        let (Ok(lat), Ok(lon)) = (get(0).trim().parse::<f64>(), get(1).trim().parse::<f64>()) else { continue };
        if !shape(day, "0000-00-00") || !shape(&time, "0000") { continue; }
        let at = format!("{day}T{}:{}:00Z", &time[..2], &time[2..]);
        if newest.as_ref().is_none_or(|n| at > *n) { newest = Some(at.clone()); }
        // Half a degree is about 55 km north to south, more than any watch distance.
        let close = |p: &Value| (p["latitude"].as_f64().unwrap_or(0.0) - lat).abs() <= 0.5 && (p["longitude"].as_f64().unwrap_or(0.0) - lon).abs() <= 1.0;
        if sites.iter().any(close) { near.push(json!({ "satellite": name, "latitude": lat, "longitude": lon, "at": at, "confidence": grade(get(4)), "frpMw": get(5).trim().parse::<f64>().unwrap_or(0.0) })); }
    }
    (newest, near)
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (sheet, region) = (k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("FIRMS_REGION", "Southern_Africa"));
    let (email, phone) = (k.setting("DUTY_EMAIL", "duty@example.com"), k.setting("DUTY_PHONE", "+15005550021"));
    let (sites, rejected) = check_sites(&k.sheet_rows("Read sites", &sheet, "Sites")?, &email, &phone);
    if sites.is_empty() {
        let why = if rejected.is_empty() { "The Sites tab is empty.".into() } else { rejected.join("; ") };
        k.slack("Report empty site table", &k.setting("SLACK_CHANNEL", "#fire-watch"), &format!(":warning: No site is being watched for fire. {why}"))?;
        k.stop("no valid site");
    }
    let (mut feeds, mut detections) = (vec![], vec![]);
    for (name, path) in FEEDS {
        let answer = k.fetch(&format!("Fetch {name} fires"), "GET", &format!("{FILES}/{path}_{region}_24h.csv"), Req { soft: true, ..Default::default() })?;
        let (newest, near) = read_feed(name, text(&answer, "data"), &sites);
        feeds.push(json!({ "name": name, "newestAt": newest }));
        detections.extend(near);
    }
    let join = |key: &str| sites.iter().map(|s| s[key].to_string()).collect::<Vec<_>>().join(",");
    let (lat, lon) = (join("latitude"), join("longitude"));
    let query = [("latitude", &*lat), ("longitude", &*lon), ("hourly", "wind_speed_10m,wind_direction_10m"), ("past_hours", "24"), ("forecast_hours", "13"), ("timezone", "GMT")];
    let places = k.fetch("Fetch wind at sites", "GET", "https://api.open-meteo.com/v1/forecast", Req { query: &query, soft: true, ..Default::default() })?;
    let places = if places.is_array() { places } else { json!([places]) }; // one site gives an object, several give a list
    let mut wind = json!({});
    for (i, s) in sites.iter().enumerate() {
        let h = &places[i]["hourly"];
        wind[text(s, "id")] = list(&h["time"]).iter().enumerate().map(|(n, t)| json!({ "at": format!("{}:00Z", t.as_str().unwrap_or_default()), "speedKmh": h["wind_speed_10m"][n], "directionDeg": h["wind_direction_10m"][n] })).collect();
    }
    let sources = k.sheet_rows("Read known heat sources", &sheet, "HeatSources")?;
    let heat: Vec<Value> = list(&sources).iter().map(|h| json!({ "name": h["name"], "latitude": h["latitude"], "longitude": h["longitude"], "radiusKm": h["radiusKm"], "maxFrpMw": h["maxFrpMw"] })).collect();
    let mut state: Vec<Value> = vec![];
    for r in list(&k.sheet_rows("Read incident log", &sheet, "Incidents")?) { // the last row wins
        let blank = |key: &str| if r[key] == "" { Value::Null } else { r[key].clone() };
        let row = json!({ "siteId": cell(&r["siteId"]), "level": r["level"], "distanceKm": blank("distanceKm"), "latitude": blank("latitude"), "longitude": blank("longitude") });
        match state.iter_mut().find(|o| o["siteId"] == row["siteId"]) { Some(old) => *old = row, None => state.push(row) }
    }
    state.retain(|r| r["level"] != "clear");
    Ok(json!({ "now": k.now(), "sites": sites, "rejected": rejected, "feeds": feeds, "detections": detections, "wind": wind, "heatSources": heat, "open": state, "settings": {
        "watchKm": k.setting_json("WATCH_KM", json!(20))?, "clusterKm": k.setting_json("CLUSTER_KM", json!(1.5))?, "criticalHours": k.setting_json("CRITICAL_HOURS", json!(3))?, "warningHours": k.setting_json("WARNING_HOURS", json!(12))?,
        "dutyEmail": email, "dutyPhone": phone } }))
}

// Decide

fn distance_km(a: Point, b: Point) -> f64 {
    let h = ((b.0 - a.0).to_radians() / 2.0).sin().powi(2) + a.0.to_radians().cos() * b.0.to_radians().cos() * ((b.1 - a.1).to_radians() / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().asin()
}

/// Compass bearing from a to b in degrees.
fn bearing(a: Point, b: Point) -> f64 {
    let (p, q, d) = (a.0.to_radians(), b.0.to_radians(), (b.1 - a.1).to_radians());
    ((d.sin() * q.cos()).atan2(p.cos() * q.sin() - p.sin() * q.cos() * d.cos()).to_degrees() + 360.0) % 360.0
}
fn compass(deg: f64) -> &'static str { ["north", "north-east", "east", "south-east", "south", "south-west", "west", "north-west"][(deg / 45.0 + 0.5).floor() as usize % 8] }

/// Detections that touch each other within `reach` km are one fire.
fn cluster(mut left: Vec<&Detection>, reach: f64) -> Vec<Vec<&Detection>> {
    let mut fires = vec![];
    while !left.is_empty() {
        let mut fire = vec![left.remove(0)];
        let mut i = 0;
        while i < fire.len() {
            let from = fire[i].point();
            let (touching, rest): (Vec<_>, Vec<_>) = left.into_iter().partition(|o| distance_km(from, o.point()) <= reach);
            fire.extend(touching);
            left = rest;
            i += 1;
        }
        fires.push(fire);
    }
    fires
}

impl Detection { fn point(&self) -> Point { (self.latitude, self.longitude) } }

impl Site {
    fn point(&self) -> Point { (self.latitude, self.longitude) }

    /// Hours from now until the front may arrive: it moves at 10% of the wind speed, only as far as the wind blows towards the site.
    fn arrival(&self, spot: &Detection, km: f64, wind: &[Wind], now: f64) -> Result<Option<f64>> {
        if km == 0.0 { return Ok(Some(0.0)); }
        let (course, start, mut gone) = (bearing(spot.point(), self.point()), hours_at(&spot.at)?.floor(), 0.0);
        for w in wind {
            let (at, Some(speed), Some(direction)) = (hours_at(&w.at)?, w.speed, w.direction) else { continue };
            if at < start { continue; }
            gone += 0.1 * speed * (direction + 180.0 - course).to_radians().cos().max(0.0);
            if gone >= km { return Ok(Some(round(at + 1.0 - now, 1).max(0.0))); }
        }
        Ok(None)
    }

    /// (near the site, threat) for one fire.
    fn assess(&self, fire: &[&Detection], wind: &[Wind], now: f64, cfg: &Settings) -> Result<(bool, Option<Threat>)> {
        let far = |d: &Detection| distance_km(d.point(), self.point());
        let Some(spot) = fire.iter().min_by(|a, b| far(a).total_cmp(&far(b))) else { return Ok((false, None)) };
        let km = round((far(spot) - self.radius).max(0.0), 1);
        if km > cfg.watch_km { return Ok((false, None)); }
        let newest = fire.iter().map(|d| d.at.clone()).max().unwrap_or_default();
        if now - hours_at(&newest)? > 14.0 { return Ok((true, None)); } // later passes did not see it again
        let mut satellites: Vec<String> = vec![];
        for d in fire { if !satellites.contains(&d.satellite) { satellites.push(d.satellite.clone()); } }
        let sure = satellites.len() >= 2 || fire.iter().any(|d| d.confidence == "high") || fire.iter().filter(|d| d.confidence != "low").count() >= 3;
        let hours = self.arrival(spot, km, wind, now)?;
        let within = |limit: f64| hours.is_some_and(|h| h <= limit);
        let level = if km <= 1.0 || (sure && within(cfg.critical_hours)) { Level::Critical } else if km <= self.alert || within(cfg.warning_hours) { Level::Warning } else { Level::Watch };
        let frp = round(fire.iter().map(|d| d.frp).fold(0.0, f64::max), 1);
        Ok((true, Some(Threat { level, km, hours, sure, satellites, newest, count: fire.len(), frp, at: spot.point() })))
    }

    /// (where, details) in words.
    fn describe(&self, t: &Threat, wind: &[Wind], silent: &[&str]) -> (String, String) {
        let place = if t.km == 0.0 { format!("inside {}", self.name) } else { format!("{} km {} of {}", t.km, compass(bearing(self.point(), t.at)), self.name) };
        let blow = match t.hours {
            _ if t.km == 0.0 => String::new(),
            _ if wind.is_empty() => "There is no wind data. ".into(),
            None => "The wind is not expected to bring it there within 12 hours. ".into(),
            Some(h) if h <= 0.0 => "With this wind it may already be there. ".into(),
            Some(h) => format!("With this wind it may arrive in about {h} hours. "),
        };
        let missing = if silent.is_empty() { String::new() } else { format!("No recent data from {}. ", silent.join(", ")) };
        let unsure = if t.sure { "" } else { "Not confirmed by a second satellite. " };
        (place, format!("{} detection(s) by {}, last at {} UTC, up to {} MW. {unsure}{blow}{missing}Map: https://firms.modaps.eosdis.nasa.gov/map/#d:24hrs;@{},{},12.0z",
            t.count, t.satellites.join(", "), t.newest[..16].replace('T', " "), t.frp, t.at.1, t.at.0))
    }
}

/// The alerts to send and the log rows that remember them.
struct Desk { now: String, last: HashMap<String, Open>, events: Vec<Value>, rows: Vec<Value> }
impl Desk {
    fn emit(&mut self, action: &str, (id, email, phone): (&str, &str, &str), level: Level, title: &str, text: &str, spot: Option<&Threat>) {
        let over = action == "over";
        let peak = self.last.get(id).map_or(level, |b| if b.level > level { b.level } else { level });
        self.events.push(json!({ "siteId": id, "action": action, "level": level.name(), "route": if over { "over" } else { level.route() }, "icon": if over { ":white_check_mark:" } else { level.icon() },
            "title": title, "text": text, "email": email, "phone": phone }));
        self.rows.push(json!({ "siteId": id, "at": self.now, "action": action, "level": if over { "clear" } else { peak.name() }, "distanceKm": spot.map(|t| t.km), "latitude": spot.map(|t| t.at.0), "longitude": spot.map(|t| t.at.1) }));
    }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, sites, rejected, feeds, detections, wind, heat, open, settings: cfg } = serde_json::from_value(data)?;
    let time = hours_at(&now)?;
    // Each satellite passes about twice a day and its file follows within 3 hours.
    let mut silent: Vec<&str> = vec![];
    for f in &feeds { if match &f.newest { None => true, Some(at) => time - hours_at(at)? > 18.0 } { silent.push(&f.name); } }
    let mut desk = Desk { now, last: open.into_iter().map(|o| (o.id.clone(), o)).collect(), events: vec![], rows: vec![] };

    // The watch itself can fail. That is an incident like any other.
    let rows_to_fix = format!("Correct these rows in the Sites tab: {}.", rejected.join("; "));
    for (id, broken, level, title, text, fixed) in [
        ("_feeds", silent.len() == feeds.len(), Level::Critical, "Fire watch is blind", "No satellite file has a detection from the last 18 hours. Watch the sites by other means until this is fixed.", "Satellite data is back"),
        ("_sites", !rejected.is_empty(), Level::Warning, "Some sites are not watched for fire", &*rows_to_fix, "All sites are watched again"),
    ] {
        let who = (id, &*cfg.duty_email, &*cfg.duty_phone);
        match desk.last.get(id).map(|o| o.level) {
            None if broken => desk.emit("new", who, level, title, text, None),
            Some(was) if !broken => desk.emit("over", who, was, fixed, "The fire watch is complete again.", None),
            _ => {}
        }
    }

    // A flare or kiln burns every day. It counts only when it is far stronger than usual.
    let glowing = |d: &Detection| heat.iter().any(|h| distance_km(d.point(), (h.latitude, h.longitude)) <= h.radius && d.frp <= h.max_frp);
    let mut fires = cluster(detections.iter().filter(|d| !glowing(d)).collect(), cfg.cluster_km);
    fires.retain(|f| f.iter().any(|d| d.confidence != "low"));
    let mut assessed = vec![];
    for site in &sites {
        let wind = wind.get(&site.id).map_or(&[][..], Vec::as_slice);
        let (mut worst, mut nearby) = (None::<Threat>, false);
        for fire in &fires {
            let (near, threat) = site.assess(fire, wind, time, &cfg)?;
            nearby |= near;
            if let Some(t) = threat { if worst.as_ref().is_none_or(|w| t.level > w.level || (t.level == w.level && t.km < w.km)) { worst = Some(t); } }
        }
        assessed.push(json!({ "siteId": site.id, "level": worst.as_ref().map_or("clear", |t| t.level.name()), "distanceKm": worst.as_ref().map(|t| t.km), "arrivalHours": worst.as_ref().and_then(|t| t.hours), "sure": worst.as_ref().map(|t| t.sure) }));
        let who = (&*site.id, &*site.email, &*site.phone);
        let before = desk.last.get(&site.id);
        let Some(worst) = worst else {
            // Close only when two satellites could have seen a fire and did not.
            if let Some(was) = before.map(|b| b.level).filter(|_| !nearby && feeds.len() - silent.len() >= 2) {
                desk.emit("over", who, was, &format!("Fire near {} is no longer seen", site.name), "No satellite has seen it for 24 hours. It may still smoulder, so check on the ground before you stand down.", None);
            }
            continue;
        };
        let (action, what) = match before {
            None => ("new", "Fire"),
            Some(b) if worst.level > b.level || b.km.is_some_and(|km| worst.km < km / 2.0) => ("worse", "Fire threat has grown"),
            Some(b) if worst.level == b.level && b.latitude.zip(b.longitude).is_some_and(|p| distance_km(worst.at, p) > 10.0) => ("another", "Another fire"),
            _ => continue,
        };
        let (place, details) = site.describe(&worst, wind, &silent);
        desk.emit(action, who, worst.level, &format!("{what} {place}"), &details, Some(&worst));
    }
    Ok(json!({ "events": desk.events, "rows": desk.rows, "assessed": assessed, "silent": silent }))
}

// Act

fn pagerduty(k: &mut Kit, step: &str, mut body: Value) -> Result<()> {
    // As in n8n, the credential adds the key last. The recorded request leaves it out.
    if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
    k.send(step, "POST", "https://events.pagerduty.com/v2/enqueue", Req { body: Some(body), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, _input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#fire-watch");
    for e in list(&out["events"]) {
        let (title, details, level, key) = (text(e, "title"), text(e, "text"), text(e, "level"), format!("fire-{}", text(e, "siteId")));
        k.slack("Post to fire watch", &channel, &format!("{} *{title}*\n{details}", text(e, "icon")))?;
        match text(e, "route") {
            "page" => {
                pagerduty(k, "Page on-call", json!({ "event_action": "trigger", "dedup_key": key, "payload": { "summary": title, "source": e["siteId"], "severity": "critical", "custom_details": { "text": details } } }))?;
                let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID"));
                let body = json!({ "From": k.setting("SMS_FROM", "+15005550006"), "To": e["phone"], "Body": format!("{title}. {details}") });
                k.send("Text site contact", "POST", &url, Req { headers: &[("content-type", "application/x-www-form-urlencoded")], body: Some(body), auth: Some("basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN"), ..Default::default() })?;
            }
            "email" => { k.gmail("Email site contact", text(e, "email"), title, details)?; }
            "over" => {
                if level == "critical" { pagerduty(k, "Close the page", json!({ "event_action": "resolve", "dedup_key": key }))?; }
                if level != "watch" { k.gmail("Email all clear", text(e, "email"), title, details)?; }
            }
            _ => {}
        }
    }
    // Written last, so a failed alert is tried again in the next run.
    k.sheet_append("Append incident log", &k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Incidents", &COLUMNS, list(&out["rows"]))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
