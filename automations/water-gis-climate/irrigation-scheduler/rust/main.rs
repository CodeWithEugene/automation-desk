//! Daily irrigation plan from a soil water balance. See ../README.md.
use adesk::chrono::{DateTime, Days, Duration, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};

const M3_PER_MM_HA: f64 = 10.0; // 1 mm of water on 1 hectare
const BLOCKS: &str = r#"SELECT b.id, b.name, b.crop, b.area_ha::float8 AS "areaHa", b.field_capacity::float8 AS "fieldCapacity", b.wilting_point::float8 AS "wiltingPoint", b.root_depth_m::float8 AS "rootDepthM", b.depletion_fraction::float8 AS "depletionFraction",
  b.sown_on::text AS "sownOn", b.kc_ini::float8 AS "kcIni", b.kc_mid::float8 AS "kcMid", b.kc_end::float8 AS "kcEnd", b.days_ini AS "daysIni", b.days_dev AS "daysDev", b.days_mid AS "daysMid", b.days_late AS "daysLate",
  b.rate_mm_h::float8 AS "rateMmPerHour", b.efficiency::float8 AS "efficiency", b.critical, b.script, b.meter_entity AS "meterEntity", b.moisture_entity AS "moistureEntity",
  l.day::text AS "ledgerDay", l.depletion_mm::float8 AS "depletionMm", l.meter_m3::float8 AS "lastMeterM3", coalesce(o.volume_m3, 0)::float8 AS "orderedM3"
FROM irrigation_blocks b
LEFT JOIN LATERAL (SELECT * FROM irrigation_ledger WHERE block_id = b.id ORDER BY day DESC LIMIT 1) l ON true
LEFT JOIN LATERAL (SELECT sum(volume_m3) AS volume_m3 FROM irrigation_orders WHERE block_id = b.id AND day > l.day AND day < $1::date) o ON true
WHERE b.active ORDER BY b.id"#;
const GAUGE: &str = r#"SELECT day::text AS day, avg(rain_mm)::float8 AS "rainMm" FROM rain_gauge WHERE day > $1::date - 9 GROUP BY day ORDER BY day"#;
const USED: &str = r#"SELECT coalesce(sum(delivered_m3), 0)::float8 AS "usedM3" FROM irrigation_ledger WHERE day >= date_trunc('month', $1::date)"#;
const SAVE_ORDERS: &str = r#"INSERT INTO irrigation_orders (block_id, day, minutes, volume_m3)
SELECT "blockId", day, minutes, "volumeM3" FROM jsonb_to_recordset($1::jsonb) AS r("blockId" text, day date, minutes int, "volumeM3" numeric)
ON CONFLICT (block_id, day) DO NOTHING RETURNING block_id AS "blockId""#;
const SAVE_BALANCE: &str = r#"INSERT INTO irrigation_ledger (block_id, day, depletion_mm, delivered_m3, meter_m3)
SELECT "blockId", day, "depletionMm", "deliveredM3", "meterM3" FROM jsonb_to_recordset($1::jsonb) AS r("blockId" text, day date, "depletionMm" numeric, "deliveredM3" numeric, "meterM3" numeric)
ON CONFLICT (block_id, day) DO NOTHING RETURNING block_id"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { today: String, blocks: Vec<Block>, weather: Vec<Weather>, gauge: Vec<Gauge>, used_m3: f64, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    id: String, name: String, crop: String, area_ha: f64, field_capacity: f64, wilting_point: f64, root_depth_m: f64, depletion_fraction: f64,
    sown_on: String, kc_ini: f64, kc_mid: f64, kc_end: f64, days_ini: f64, days_dev: f64, days_mid: f64, days_late: f64, rate_mm_per_hour: f64, efficiency: f64,
    critical: bool, script: String, meter_entity: String, ledger_day: Option<String>, depletion_mm: Option<f64>,
    #[serde(rename = "lastMeterM3")] last_meter: Option<f64>,
    #[serde(rename = "orderedM3")] ordered: f64,
    #[serde(rename = "meterM3")] meter: Option<f64>,
    moisture_pct: Option<f64>,
}

#[derive(Deserialize)]
struct Weather { day: String, #[serde(rename = "et0Mm")] et0: Option<f64>, #[serde(rename = "rainMm")] rain: Option<f64>, #[serde(rename = "rainChancePct")] chance: Option<f64> }

#[derive(Deserialize)]
struct Gauge { day: String, #[serde(rename = "rainMm")] rain: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { pump_hours: f64, #[serde(rename = "monthlyPermitM3")] permit: f64, #[serde(rename = "autoM3")] auto: f64, min_run_minutes: f64, #[serde(rename = "leakM3")] leak: f64 }

struct Plan<'a> { b: &'a Block, kc: Option<f64>, gap: Option<i64> }
struct Need<'a> { b: &'a Block, minutes: f64, per_hour: f64, facts: String, urgency: f64 }
struct Row { id: String, status: &'static str, dry: Option<f64>, limit: Option<f64> }
#[derive(Clone, Copy, Default)]
struct Sky { et0: Option<f64>, rain: Option<f64>, chance: f64 }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn farm_url(k: &Kit) -> String { k.setting("HOME_ASSISTANT_URL", "https://farm.example.com") }
fn date(s: &str) -> Result<NaiveDate> { Ok(NaiveDate::parse_from_str(s, "%Y-%m-%d")?) }
/// The day `n` days before `day`; a negative `n` looks ahead.
fn back(day: NaiveDate, n: i64) -> String { if n < 0 { day + Days::new(n.unsigned_abs()) } else { day - Days::new(n.unsigned_abs()) }.to_string() }

/// The number in a Home Assistant state, or None for a missing or unavailable entity.
fn reading(state: Option<&str>) -> Option<f64> {
    let s = state?;
    let mut parts = s.strip_prefix('-').unwrap_or(s).splitn(2, '.');
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    (digits(parts.next()?) && parts.next().is_none_or(digits)).then(|| s.parse().ok())?
}

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let offset = k.setting_json("UTC_OFFSET_HOURS", json!(3))?.as_f64().ok_or("UTC_OFFSET_HOURS is not a number")?;
    let today = (DateTime::parse_from_rfc3339(&now)? + Duration::minutes((offset * 60.0) as i64)).date_naive().to_string();
    if !list(&k.sql_rows("Read today's run", "SELECT day::text AS day FROM irrigation_runs WHERE day = $1::date", &[json!(today)])?, "runs")?.is_empty() { k.stop(&format!("{today} is already planned")); }
    let mut blocks = k.sql_rows("Read blocks", BLOCKS, &[json!(today)])?;
    let gauge = k.sql_rows("Read rain gauge", GAUGE, &[json!(today)])?;
    let used = k.sql_rows("Read water used", USED, &[json!(today)])?;
    let url = farm_url(k) + "/api/states";
    let entities = k.fetch("Read meters and sensors", "GET", &url, Req { auth: Some("bearer:HOME_ASSISTANT_TOKEN"), soft: true, ..Default::default() })?;
    let state = |id: &Value| reading(entities.as_array()?.iter().find(|e| e["entity_id"].is_string() && e["entity_id"] == *id)?["state"].as_str());
    for b in blocks.as_array_mut().ok_or("blocks is not a list")? {
        let (meter, moisture) = (state(&b["meterEntity"]), state(&b["moistureEntity"]));
        b["meterM3"] = json!(meter);
        b["moisturePct"] = json!(moisture);
    }
    let (lat, lon, zone) = (k.setting("LATITUDE", "-0.75"), k.setting("LONGITUDE", "36.4"), k.setting("FARM_TIMEZONE", "Africa/Nairobi"));
    let query = [("latitude", &*lat), ("longitude", &*lon), ("daily", "et0_fao_evapotranspiration,precipitation_sum,precipitation_probability_max"), ("past_days", "7"), ("forecast_days", "4"), ("timezone", &*zone)];
    let daily = k.fetch("Fetch weather", "GET", "https://api.open-meteo.com/v1/forecast", Req { query: &query, ..Default::default() })?["daily"].take();
    let weather: Vec<Value> = list(&daily["time"], "weather days")?.iter().enumerate().map(|(i, day)| json!({ "day": day, "et0Mm": daily["et0_fao_evapotranspiration"][i],
        "rainMm": daily["precipitation_sum"][i], "rainChancePct": daily["precipitation_probability_max"][i] })).collect();
    Ok(json!({ "now": now, "today": today, "blocks": blocks, "weather": weather, "gauge": gauge, "usedM3": used[0]["usedM3"], "settings": {
        "pumpHours": k.setting_json("PUMP_HOURS", json!(8))?, "monthlyPermitM3": k.setting_json("MONTHLY_PERMIT_M3", json!(6000))?, "autoM3": k.setting_json("AUTO_M3", json!(500))?,
        "minRunMinutes": k.setting_json("MIN_RUN_MINUTES", json!(30))?, "leakM3": k.setting_json("LEAK_M3", json!(5))? } }))
}

// Decide

impl Block {
    fn total(&self) -> f64 { round((self.field_capacity - self.wilting_point) * self.root_depth_m * 1000.0, 6) }

    /// Crop coefficient from the four growth stages of FAO-56. None before sowing and after harvest.
    fn crop_factor(&self, day: &str) -> Result<Option<f64>> {
        let age = (date(day)? - date(&self.sown_on)?).num_days() as f64;
        let (dev, mid) = (self.days_ini, self.days_ini + self.days_dev);
        let late = mid + self.days_mid;
        Ok(if age < 0.0 || age > late + self.days_late { None }
            else if age < dev { Some(self.kc_ini) }
            else if age < mid { Some(self.kc_ini + (age - dev) / self.days_dev * (self.kc_mid - self.kc_ini)) }
            else if age < late { Some(self.kc_mid) }
            else { Some(self.kc_mid + (age - late) / self.days_late * (self.kc_end - self.kc_mid)) })
    }

    /// How far the root zone may dry out before the crop suffers. Less on days with high demand.
    fn allowed(&self, demand: f64) -> f64 { (self.depletion_fraction + 0.04 * (5.0 - demand)).clamp(0.1, 0.8) * self.total() }

    /// (delivered m3, fault, urgent): what the meter says happened since the last run, compared with the order.
    fn check_delivery(&self, leak: f64) -> (f64, Option<String>, bool) {
        let ordered = self.ordered;
        let flow = self.meter.zip(self.last_meter).map(|(now, last)| round(now - last, 1)).filter(|f| *f >= 0.0);
        let Some(flow) = flow else { return (ordered, Some(format!("gave no usable meter reading. The ordered {ordered} m3 are assumed")), false) };
        if ordered == 0.0 {
            return if flow > leak { (flow, Some(format!("used {flow} m3 without an order. A valve may be stuck open or a pipe broken")), true) } else { (flow, None, false) };
        }
        if flow > ordered * 1.25 { return (flow, Some(format!("used {flow} m3 although {ordered} m3 were ordered. The valve may not close")), true); }
        if flow < ordered * 0.8 { return (flow, Some(format!("got {flow} m3 of the {ordered} m3 ordered. Check the pump, filter and valve")), false); }
        (flow, None, false)
    }

    /// Root zone depletion at the end of yesterday, day by day since the last ledger row.
    fn balance(&self, gap: i64, today: NaiveDate, sky: &HashMap<String, Sky>, delivered: f64) -> Result<f64> {
        let (total, mut dry) = (self.total(), self.depletion_mm.ok_or("ledger row without depletion")?);
        for i in (1..=gap).rev() {
            let day = back(today, i);
            let w = sky.get(&day).copied().unwrap_or_default();
            let (et0, rain) = (w.et0.unwrap_or(0.0), w.rain.unwrap_or(0.0));
            let demand = self.crop_factor(&day)?.unwrap_or(self.kc_ini) * et0;
            let limit = self.allowed(demand);
            let stress = if dry > limit { (total - dry) / (total - limit) } else { 1.0 };
            let rain = if rain < 0.2 * et0 { 0.0 } else { rain }; // a light shower evaporates
            let irrigation = if i == gap { delivered / (self.area_ha * M3_PER_MM_HA) * self.efficiency } else { 0.0 };
            dry = (dry + stress * demand - rain - irrigation).max(0.0).min(total);
        }
        Ok(round(dry, 1))
    }
}

/// One pump, one permit. Blocks in a sensitive stage come first, then the driest.
fn allocate(mut needs: Vec<Need>, table: &mut [Row], lines: &mut Vec<String>, today: &str, cfg: &Settings, mut permit: f64) -> (Vec<Value>, Vec<String>, f64) {
    needs.sort_by(|x, y| y.b.critical.cmp(&x.b.critical).then(y.urgency.total_cmp(&x.urgency)).then(x.b.id.cmp(&y.b.id)));
    let (mut orders, mut shortages, mut volume, mut pump, mut start) = (vec![], vec![], 0.0, cfg.pump_hours * 60.0, 0.0);
    for Need { b, minutes, per_hour, facts, .. } in needs {
        let possible = minutes.min(pump).min((permit / per_hour * 60.0).floor().max(0.0));
        let given = if possible == minutes || possible >= cfg.min_run_minutes { possible } else { 0.0 };
        let m3 = round(given / 60.0 * per_hour, 1);
        if given < minutes {
            for r in table.iter_mut().filter(|r| r.id == b.id) { r.status = if given > 0.0 { "partial" } else { "postponed" }; }
            let why = if pump <= permit / per_hour * 60.0 { "pump has no time left" } else { "monthly permit is nearly used" };
            shortages.push(format!("{} gets {given} of {minutes} minutes, because the {why}", b.name));
        }
        lines.push(format!("- {} ({}): {facts}. {}", b.name, b.crop, if given > 0.0 { format!("Water for {given} minutes, {m3} m3.") } else { "Postponed.".into() }));
        if given <= 0.0 { continue; }
        orders.push(json!({ "blockId": b.id, "day": today, "name": b.name, "script": b.script, "meterEntity": b.meter_entity, "meterM3": b.meter, "minutes": given as i64, "startAfter": start as i64, "volumeM3": m3, "expectedM3": round(per_hour / 4.0, 1) }));
        pump -= given;
        permit -= m3;
        start += given;
        volume += m3;
    }
    (orders, shortages, round(volume, 1))
}

fn run(data: Value) -> Result<Value> {
    let Input { today, blocks, weather, gauge, used_m3: mut used, settings: cfg } = serde_json::from_value(data)?;
    let day0 = date(&today)?;
    let yesterday = back(day0, 1);
    let sky: HashMap<String, Sky> = weather.into_iter().map(|w| {
        let rain = gauge.iter().find(|g| g.day == w.day).map(|g| g.rain).or(w.rain);
        (w.day, Sky { et0: w.et0, rain, chance: w.chance.unwrap_or(0.0) })
    }).collect();
    let mut plans = vec![];
    let mut missing = BTreeSet::new();
    for b in &blocks {
        let gap = match &b.ledger_day { Some(d) => Some((date(&yesterday)? - date(d)?).num_days()), None => None };
        let kc = b.crop_factor(&today)?;
        if let (Some(_), Some(gap)) = (kc, gap.filter(|g| *g <= 7)) {
            missing.extend((0..=gap).map(|i| back(day0, i)).filter(|d| sky.get(d).is_none_or(|w| w.et0.is_none() || w.rain.is_none())));
        }
        plans.push(Plan { b, kc, gap });
    }
    if !missing.is_empty() {
        let days = missing.into_iter().collect::<Vec<_>>().join(", ");
        return Ok(json!({ "problem": format!("No irrigation plan for {today}. Weather is missing for {days}."), "mode": "none", "orders": [], "faults": [], "ledger": [], "soilCheckText": "", "question": "", "report": "", "blocks": [] }));
    }

    let (et0, rain_today, chance) = sky.get(&today).map_or((0.0, 0.0, 0.0), |w| (w.et0.unwrap_or(0.0), w.rain.unwrap_or(0.0), w.chance));
    let wet_ahead = (0..4).any(|i| sky.get(&back(day0, -i)).is_some_and(|w| w.chance >= 50.0));
    let (mut faults, mut ledger, mut soil_checks, mut needs, mut lines, mut table) = (vec![], vec![], vec![], vec![], vec![], Vec::<Row>::new());
    for Plan { b, kc, gap } in plans {
        let who = format!("- {} ({})", b.name, b.crop);
        let Some(kc) = kc else {
            lines.push(format!("{who}: no crop in the ground."));
            table.push(Row { id: b.id.clone(), status: "idle", dry: None, limit: None });
            continue;
        };
        let Some(gap) = gap.filter(|g| *g <= 7) else {
            soil_checks.push(match gap { None => format!("{}: no soil balance yet", b.name), Some(g) => format!("{}: the last soil balance is {g} days old", b.name) });
            lines.push(format!("{who}: needs a soil check first."));
            table.push(Row { id: b.id.clone(), status: "measure", dry: None, limit: None });
            continue;
        };
        let (delivered, fault, urgent) = if gap > 0 { b.check_delivery(cfg.leak) } else { (0.0, None, false) };
        if yesterday[..7] == today[..7] { used += delivered; } // the permit counts per month
        if let Some(f) = fault { faults.push(json!({ "blockId": b.id, "urgent": urgent, "title": format!("Irrigation fault in {}", b.name), "text": format!("{} {f}.", b.name) })); }

        let (total, dry) = (b.total(), b.balance(gap, day0, &sky, delivered)?);
        if gap > 0 { ledger.push(json!({ "blockId": b.id, "day": yesterday, "depletionMm": dry, "deliveredM3": delivered, "meterM3": b.meter.or(b.last_meter) })); }
        let demand = kc * et0;
        let limit = round(b.allowed(demand), 1);
        let facts = format!("{dry} mm below full, limit {limit} mm");
        let sensed = b.moisture_pct.map(|m| round(((b.field_capacity - m / 100.0) * b.root_depth_m * 1000.0).max(0.0).min(total), 1));
        let rain = if chance >= 70.0 && rain_today >= 0.2 * et0 { rain_today * 0.5 } else { 0.0 }; // half, because forecasts overshoot
        let net = dry - if wet_ahead { total * 0.1 } else { 0.0 }; // room for rain
        let (status, verdict) = if let Some(s) = sensed.filter(|s| (s - dry).abs() > total * 0.25) {
            soil_checks.push(format!("{}: the balance says {dry} mm below full, the sensor says {s} mm", b.name));
            ("measure", "The soil sensor disagrees, so it is not watered.")
        } else if urgent { ("hold", "On hold until the valve is checked.") }
        else if dry + demand <= limit { ("ok", "Enough water.") }
        else if rain > 0.0 && dry + demand - rain <= limit && dry <= limit * 1.1 { ("wait", "Rain is likely today, so it waits a day.") }
        else if net <= 0.0 { ("ok", "Too little room for water.") }
        else { ("water", "") };
        table.push(Row { id: b.id.clone(), status, dry: Some(dry), limit: Some(limit) });
        if status != "water" { lines.push(format!("{who}: {facts}. {verdict}")); continue; }
        let minutes = round(net / b.efficiency / b.rate_mm_per_hour * 60.0, 6).ceil();
        needs.push(Need { b, minutes, per_hour: b.rate_mm_per_hour * b.area_ha * M3_PER_MM_HA, facts, urgency: dry / limit });
    }

    let (orders, shortages, volume) = allocate(needs, &mut table, &mut lines, &today, &cfg, cfg.permit - used);
    let mode = if orders.is_empty() { "none" } else if !shortages.is_empty() || volume > cfg.auto { "ask" } else { "auto" };
    let mut report = vec![format!("Irrigation {today}. Water demand {et0} mm, rain chance {chance}%.")];
    report.extend(lines);
    report.push(format!("Permit: {} of {} m3 used this month before today.", round(used, 1), cfg.permit));
    report.extend(shortages.iter().map(|t| format!("Short: {t}.")));
    let report = report.join("\n");
    let blocks: Vec<Value> = table.iter().map(|r| json!({ "id": r.id, "status": r.status, "depletionMm": r.dry, "limitMm": r.limit })).collect();
    let checks = soil_checks.iter().map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n");
    Ok(json!({ "problem": "", "mode": mode, "faults": faults, "ledger": ledger, "blocks": blocks,
        "soilCheckText": if checks.is_empty() { checks } else { format!(":test_tube: Please measure soil moisture and enter it in the ledger.\n{checks}") },
        "question": if mode == "ask" { format!("{report}\n\nStart {} block(s) with {volume} m3 in total?", orders.len()) } else { String::new() },
        "report": report, "orders": orders }))
}

// Act

fn text_technician(k: &mut Kit, step: &str, message: &str) -> Result<()> {
    let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID"));
    let body = json!({ "From": k.setting("SMS_FROM", "+15005550006"), "To": k.setting("TECHNICIAN_PHONE", "+15005550021"), "Body": message });
    k.send(step, "POST", &url, Req { headers: &[("content-type", "application/x-www-form-urlencoded")], body: Some(body), auth: Some("basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN"), ..Default::default() })?;
    Ok(())
}

/// Start the valves, wait, and say whether water flows in the first block.
fn start_orders(k: &mut Kit, orders: &Value) -> Result<String> {
    // Only a new order comes back, so nothing is started twice.
    let saved = k.sql_write("Save orders", SAVE_ORDERS, std::slice::from_ref(orders))?;
    let saved = list(&saved, "saved orders")?;
    let fresh: Vec<&Value> = list(orders, "orders")?.iter().filter(|o| saved.iter().any(|s| s["blockId"] == o["blockId"])).collect();
    let Some(first) = fresh.first() else { return Ok("These orders were already sent by an earlier run today, so nothing was started again.".into()) };
    let (base, auth) = (farm_url(k), Some("bearer:HOME_ASSISTANT_TOKEN"));
    for o in &fresh {
        let body = json!({ "entity_id": o["script"], "variables": { "minutes": o["minutes"], "start_after": o["startAfter"] } });
        k.send("Start valves", "POST", &format!("{base}/api/services/script/turn_on"), Req { body: Some(body), auth, ..Default::default() })?;
    }
    if k.live { std::thread::sleep(std::time::Duration::from_secs(15 * 60)); }
    let answer = k.fetch("Read first meter", "GET", &format!("{base}/api/states/{}", text(first, "meterEntity")), Req { auth, soft: true, ..Default::default() })?;
    let (name, expected) = (text(first, "name"), first["expectedM3"].as_f64().ok_or("no expected volume")?);
    let line = match reading(answer["state"].as_str()).zip(first["meterM3"].as_f64()).map(|(now, before)| round(now - before, 1)) {
        Some(flowed) if flowed >= expected / 2.0 => return Ok(format!("Water is flowing in {name}: {flowed} m3 in the first 15 minutes.")),
        Some(flowed) => format!("{name} was started, but only {flowed} m3 passed in 15 minutes instead of about {expected} m3. Check the pump, filter and valve."),
        None => format!("{name} was started, but its water meter cannot be read. Check on site that water is flowing."),
    };
    text_technician(k, "Text about no flow", &line)?;
    Ok(line)
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#irrigation");
    if !text(out, "problem").is_empty() { k.slack("Report missing weather", &channel, &format!(":warning: {}", text(out, "problem")))?; return Ok(()); }
    let mode = text(out, "mode");
    // Asked first: a live run stops here until somebody decides, so nothing is sent twice.
    let approved = mode == "ask" && k.approval("Ask the grower", &channel, text(out, "question"))?;
    for f in list(&out["faults"], "faults")? {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": f["title"], "description": f["text"] } });
        k.send("Open repair ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
        if f["urgent"] == true { text_technician(k, "Text technician now", text(f, "text"))?; }
    }
    if !text(out, "soilCheckText").is_empty() { k.slack("Ask for soil checks", &channel, text(out, "soilCheckText"))?; }

    let (answer, line) = match mode {
        "none" => ("nothing to water", "Nothing is watered today.".to_string()),
        "ask" if !approved => ("not approved", "Nobody approved the plan, so nothing was started.".into()),
        _ => (if approved { "approved" } else { "started without asking" }, start_orders(k, &out["orders"])?),
    };
    let report = format!("{}\n{line}", text(out, "report"));
    k.slack("Post daily report", &channel, &report)?;
    // Saved near the end, so a run that fails is repeated with the same figures.
    k.sql_write("Save soil balance", SAVE_BALANCE, std::slice::from_ref(&out["ledger"]))?;
    k.sql_write("Close the day", "INSERT INTO irrigation_runs (day, answer, report) VALUES ($1::date, $2, $3) ON CONFLICT (day) DO NOTHING RETURNING day", &[input["today"].clone(), json!(answer), json!(report)])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
