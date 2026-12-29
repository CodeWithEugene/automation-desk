//! Mean groundwater recharge from climate and soil layers. See ../README.md.
use adesk::chrono::{Datelike, Days, Months, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeMap;

const RUN_COLUMNS: [&str; 7] = ["period", "status", "meanAnnualRechargeMm", "lowMm", "highMm", "reasons", "loggedAt"];
const ZONE_COLUMNS: [&str; 8] = ["period", "zone", "areaKm2", "rainfallMm", "capacityMm", "soilSource", "annualRechargeMm", "basinMeanMm"];

#[derive(Deserialize)]
struct Input { period: String, previous: Option<Previous>, zones: Vec<Zone>, climate: Vec<Month>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Previous { period: String, mean_annual_recharge_mm: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Zone { id: String, area_km2: f64, root_depth_m: f64, field_capacity: Option<f64>, wilting_point: Option<f64>, soil: Option<Texture> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Texture { clay_pct: f64, sand_pct: f64, organic_carbon_pct: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Month { zone_id: String, month: String, precip_mm: Option<f64>, pet_mm: Option<f64>, nasa_precip_mm: Option<f64> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { initial_storage_fraction: f64, max_source_gap_pct: f64, max_change_pct: f64 }

struct Soil { field: f64, wilt: f64, source: &'static str }
struct ZoneResult<'a> { zone: &'a Zone, source: &'static str, capacity: f64, rain: f64, main: f64, low: f64, high: f64 }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

// Collect

/// Thickness-weighted mean over the top metre. SoilGrids stores clay and sand in g/kg and organic carbon in dg/kg.
fn texture(soil: &Value) -> Option<Value> {
    let mean = |name: &str| -> Option<f64> {
        let layer = soil["properties"]["layers"].as_array()?.iter().find(|l| l["name"] == name)?;
        let (mut total, mut depth) = (0.0, 0.0);
        for d in layer["depths"].as_array()?.iter().filter(|d| d["range"]["bottom_depth"].as_f64() <= Some(100.0)) {
            let thick = d["range"]["bottom_depth"].as_f64()? - d["range"]["top_depth"].as_f64()?;
            total += d["values"]["mean"].as_f64()? * thick;
            depth += thick;
        }
        (depth > 0.0).then_some(total / depth)
    };
    Some(json!({ "clayPct": round(mean("clay")? / 10.0, 1), "sandPct": round(mean("sand")? / 10.0, 1), "organicCarbonPct": round(mean("soc")? / 100.0, 2) }))
}

fn monthly(zone: &Value, daily: &Value, nasa: &Value) -> Result<Vec<Value>> {
    let mut months: BTreeMap<&str, (f64, f64, f64)> = BTreeMap::new();
    for (i, day) in list(&daily["time"], "daily time")?.iter().enumerate() {
        let total = months.entry(&day.as_str().ok_or("bad day")?[..7]).or_default();
        total.0 += daily["precipitation_sum"][i].as_f64().unwrap_or(f64::NAN);
        total.1 += daily["et0_fao_evapotranspiration"][i].as_f64().unwrap_or(f64::NAN);
        total.2 += 1.0;
    }
    let rate = &nasa["properties"]["parameter"]["PRECTOTCORR"]; // mm per day; -999 means no data
    Ok(months.iter().map(|(month, (rain, pet, days))| {
        let nasa_mm = rate[month.replace('-', "")].as_f64().filter(|r| *r >= 0.0).map(|r| round(r * days, 1));
        json!({ "zoneId": zone["id"], "month": month, "precipMm": round(*rain, 1), "petMm": round(*pet, 1), "nasaPrecipMm": nasa_mm }) // NaN becomes null
    }).collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let id = sheet(k);
    let zones = k.sheet_rows("Read zones", &id, "Zones")?;
    let zones = list(&zones, "Zones")?;
    let now = k.now();
    let first = NaiveDate::parse_from_str(now.get(..10).ok_or("no date")?, "%Y-%m-%d")?.with_day(1).ok_or("bad date")?;
    let (start, end) = ((first - Months::new(12)).to_string(), (first - Days::new(1)).to_string());
    let period = format!("{} to {}", &start[..7], &end[..7]);

    let runs = k.sheet_rows("Read earlier runs", &id, "Runs")?;
    let mut published: Vec<&Value> = list(&runs, "Runs")?.iter().filter(|r| r["status"] == "published").collect();
    published.sort_by_key(|r| r["period"].as_str());
    if published.iter().any(|r| r["period"] == *period) {
        k.sheet_append("Log skipped run", &id, "Runs", &RUN_COLUMNS, &[json!({ "period": period, "status": "skipped", "reasons": "Already published", "loggedAt": now })])?;
        k.stop(&format!("{period} is already published"));
    }
    let previous = published.iter().rfind(|r| r["period"].as_str() < Some(&period)).map(|r| json!({ "period": r["period"], "meanAnnualRechargeMm": r["meanAnnualRechargeMm"] }));

    let join = |field: &str| zones.iter().map(|z| z[field].to_string()).collect::<Vec<_>>().join(",");
    let query = [("latitude", &*join("latitude")), ("longitude", &*join("longitude")), ("start_date", &*start), ("end_date", &*end),
        ("daily", "precipitation_sum,et0_fao_evapotranspiration"), ("timezone", "UTC")];
    let daily = k.fetch("Fetch daily climate", "GET", "https://archive-api.open-meteo.com/v1/archive", Req { query: &query, ..Default::default() })?;
    let daily = if daily.is_array() { daily } else { json!([daily]) }; // a single zone comes back as an object

    let (mut out, mut climate) = (vec![], vec![]);
    for (i, zone) in zones.iter().enumerate() {
        let (lat, lon) = (zone["latitude"].to_string(), zone["longitude"].to_string());
        let query = [("parameters", "PRECTOTCORR"), ("community", "AG"), ("latitude", &*lat), ("longitude", &*lon), ("start", &start[..4]), ("end", &end[..4]), ("format", "JSON")];
        let nasa = k.fetch("Fetch NASA rainfall", "GET", "https://power.larc.nasa.gov/api/temporal/monthly/point", Req { query: &query, item: Some(i), ..Default::default() })?;
        let query = [("lat", &*lat), ("lon", &*lon), ("property", "clay"), ("property", "sand"), ("property", "soc"), ("value", "mean")];
        let soil = k.fetch("Fetch soil texture", "GET", "https://rest.isric.org/soilgrids/v2.0/properties/query", Req { query: &query, item: Some(i), ..Default::default() })?;
        climate.extend(monthly(zone, &daily[i]["daily"], &nasa)?);
        out.push(json!({ "id": zone["id"], "areaKm2": zone["areaKm2"], "rootDepthM": zone["rootDepthM"], "fieldCapacity": zone["fieldCapacity"].as_f64(),
            "wiltingPoint": zone["wiltingPoint"].as_f64(), "soil": texture(&soil) }));
    }
    Ok(json!({ "now": now, "period": period, "previous": previous, "zones": out, "climate": climate, "settings": {
        "initialStorageFraction": k.setting_json("INITIAL_STORAGE_FRACTION", json!(1))?, "maxSourceGapPct": k.setting_json("MAX_SOURCE_GAP_PCT", json!(25))?, "maxChangePct": k.setting_json("MAX_CHANGE_PCT", json!(30))? } }))
}

// Decide

/// The zone table wins; SoilGrids texture fills gaps through Saxton and Rawls (2006).
fn soil_of(zone: &Zone) -> Option<Soil> {
    if let (Some(field), Some(wilt)) = (zone.field_capacity, zone.wilting_point) { return Some(Soil { field, wilt, source: "zone table" }); }
    let t = zone.soil.as_ref()?;
    let (s, c, om) = (t.sand_pct / 100.0, t.clay_pct / 100.0, t.organic_carbon_pct * 1.724);
    let w = -0.024 * s + 0.487 * c + 0.006 * om + 0.005 * s * om - 0.013 * c * om + 0.068 * s * c + 0.031;
    let f = -0.251 * s + 0.195 * c + 0.011 * om + 0.006 * s * om - 0.027 * c * om + 0.452 * s * c + 0.299;
    Some(Soil { field: f + 1.283 * f * f - 0.374 * f - 0.015, wilt: w + 0.14 * w - 0.02, source: "SoilGrids" })
}

fn month_index(m: &str) -> i32 { m[..4].parse::<i32>().unwrap_or(0) * 12 + m[5..7].parse::<i32>().unwrap_or(0) }

fn check_zone(zone: &Zone, soil: Option<&Soil>, rows: &[&Month]) -> Vec<String> {
    let mut issues = vec![];
    if zone.area_km2 <= 0.0 { issues.push("area must be above 0".into()); }
    if zone.root_depth_m <= 0.0 { issues.push("root depth must be above 0".into()); }
    match soil {
        None => issues.push("no soil values in the zone table or SoilGrids".into()),
        Some(s) if s.field <= s.wilt => issues.push("field capacity must exceed wilting point".into()),
        _ => {}
    }
    if rows.len() < 12 { issues.push(format!("only {} months of climate data, need 12", rows.len())); }
    for (i, r) in rows.iter().enumerate() {
        if i > 0 && month_index(&r.month) != month_index(&rows[i - 1].month) + 1 { issues.push(format!("gap or duplicate before {}", r.month)); }
        if r.precip_mm.is_none_or(|p| p < 0.0) { issues.push(format!("invalid rainfall in {}", r.month)); }
        if r.pet_mm.is_none_or(|e| !(0.0..=500.0).contains(&e)) { issues.push(format!("evapotranspiration outside 0-500 mm in {}", r.month)); }
    }
    issues
}

/// Thornthwaite-Mather monthly soil water balance. Returns recharge in mm per year.
fn recharge(capacity: f64, rows: &[&Month], start: f64, pet_factor: f64) -> f64 {
    let (mut storage, mut total) = (capacity * start, 0.0);
    for r in rows {
        let surplus = r.precip_mm.unwrap_or(0.0) - r.pet_mm.unwrap_or(0.0) * pet_factor;
        if surplus >= 0.0 {
            total += (storage + surplus - capacity).max(0.0);
            storage = capacity.min(storage + surplus);
        } else {
            storage *= (surplus / capacity).exp();
        }
    }
    total / rows.len() as f64 * 12.0
}

fn run(data: Value) -> Result<Value> {
    let Input { period, previous, zones, climate, settings } = serde_json::from_value(data)?;
    let mut issues: Vec<(Option<&str>, String)> = vec![];
    let mut parts = vec![];
    for zone in &zones {
        let mut rows: Vec<&Month> = climate.iter().filter(|r| r.zone_id == zone.id).collect();
        rows.sort_by(|a, b| a.month.cmp(&b.month));
        let soil = soil_of(zone);
        issues.extend(check_zone(zone, soil.as_ref(), &rows).into_iter().map(|p| (Some(zone.id.as_str()), p)));
        if let Some(soil) = soil { parts.push((zone, soil, rows)); }
    }
    if zones.is_empty() { issues.push((None, "no zones supplied".into())); }
    if !issues.is_empty() {
        let text = issues.iter().map(|(id, p)| format!("{}: {p}", id.unwrap_or("input"))).collect::<Vec<_>>().join("; ");
        let issues: Vec<Value> = issues.iter().map(|(id, p)| json!({ "zoneId": id, "problem": p })).collect();
        return Ok(json!({ "status": "blocked", "period": period, "meanAnnualRechargeMm": null, "lowMm": null, "highMm": null, "rows": [], "reasons": [], "issues": issues,
            "message": format!("Recharge run for {period} is blocked. {text}") }));
    }

    let (mut reasons, mut results) = (vec![], vec![]);
    for (zone, soil, rows) in &parts {
        let capacity = (soil.field - soil.wilt) * zone.root_depth_m * 1000.0;
        let rain: f64 = rows.iter().filter_map(|r| r.precip_mm).sum();
        match rows.iter().map(|r| r.nasa_precip_mm).sum::<Option<f64>>() {
            None => reasons.push(format!("{}: NASA rainfall is incomplete, so rainfall has no cross-check", zone.id)),
            Some(nasa) if rain > 0.0 => {
                let gap = round((nasa / rain - 1.0) * 100.0, 0);
                if gap.abs() > settings.max_source_gap_pct { reasons.push(format!("{}: NASA rainfall differs from Open-Meteo by {gap}% (limit {}%)", zone.id, settings.max_source_gap_pct)); }
            }
            _ => {}
        }
        let balance = |pet_factor| recharge(capacity, rows, settings.initial_storage_fraction, pet_factor);
        results.push(ZoneResult { zone, source: soil.source, capacity, rain, main: balance(1.0), low: balance(1.1), high: balance(0.9) });
    }
    let area: f64 = zones.iter().map(|z| z.area_km2).sum();
    let mean = |pick: fn(&ZoneResult) -> f64| round(results.iter().map(|r| pick(r) * r.zone.area_km2).sum::<f64>() / area, 1);
    let (main, low, high) = (mean(|r| r.main), mean(|r| r.low), mean(|r| r.high));

    if let Some(p) = previous.filter(|p| p.mean_annual_recharge_mm > 0.0) {
        let change = round((main / p.mean_annual_recharge_mm - 1.0) * 100.0, 0);
        if change.abs() > settings.max_change_pct { reasons.push(format!("The mean moved {change}% since {} (limit {}%)", p.period, settings.max_change_pct)); }
    }
    let rows: Vec<Value> = results.iter().map(|r| json!({ "period": period, "zone": r.zone.id, "areaKm2": r.zone.area_km2, "rainfallMm": round(r.rain, 1),
        "capacityMm": round(r.capacity, 1), "soilSource": r.source, "annualRechargeMm": round(r.main, 1), "basinMeanMm": main })).collect();
    Ok(json!({ "status": if reasons.is_empty() { "ok" } else { "review" }, "period": period, "meanAnnualRechargeMm": main, "lowMm": low, "highMm": high,
        "rows": rows, "reasons": reasons, "issues": [],
        "message": format!("Mean annual recharge for {period} is {main} mm ({low} to {high} mm if evapotranspiration is off by 10%), over {} km2 in {} zone(s).", round(area, 1), results.len()) }))
}

// Act

fn open_issue(k: &mut Kit, step: &str, summary: &str, text: &str) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": text } });
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn log_run(k: &mut Kit, step: &str, status: &str, reasons: &str, input: &Value, out: &Value) -> Result<()> {
    let mut row = json!({ "period": out["period"], "status": status, "reasons": reasons, "loggedAt": input["now"] });
    if status == "published" {
        for key in ["meanAnnualRechargeMm", "lowMm", "highMm"] { row[key] = out[key].clone(); }
    }
    let id = sheet(k);
    k.sheet_append(step, &id, "Runs", &RUN_COLUMNS, &[row])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#water-data");
    let text = |key: &str| out[key].as_str().unwrap_or_default();
    let (message, period) = (text("message"), text("period"));
    let reasons: Vec<&str> = list(&out["reasons"], "reasons")?.iter().filter_map(Value::as_str).collect();
    if out["status"] == "blocked" {
        k.slack("Alert data owner", &channel, &format!(":warning: {message}"))?;
        open_issue(k, "Open data issue", &format!("Recharge run blocked for {period}"), message)?;
        return log_run(k, "Log blocked run", "blocked", message, input, out);
    }
    if out["status"] == "review" {
        let listed = reasons.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n");
        if !k.approval("Ask hydrologist", &channel, &format!("{message}\n\nWhy this needs a look:\n{listed}\n\nPublish it?"))? {
            open_issue(k, "Open review task", &format!("Recharge figure rejected for {period}"), &reasons.join("\n"))?;
            return log_run(k, "Log rejected run", "rejected", &reasons.join("; "), input, out);
        }
    }

    let id = sheet(k);
    let rows = list(&out["rows"], "rows")?;
    k.sheet_append("Append zone results", &id, "Recharge", &ZONE_COLUMNS, rows)?;
    k.slack("Post the figure", &channel, message)?;
    let mut lines = vec![message.to_string(), String::new()];
    lines.extend(rows.iter().map(|z| format!("{}: {} mm on {} km2 (capacity {} mm, soil from {})", z["zone"].as_str().unwrap_or(""), z["annualRechargeMm"].as_f64().unwrap_or(0.0),
        z["areaKm2"].as_f64().unwrap_or(0.0), z["capacityMm"].as_f64().unwrap_or(0.0), z["soilSource"].as_str().unwrap_or(""))));
    lines.push(String::new());
    lines.push(if reasons.is_empty() { "No checks were raised." } else { "Reviewed and approved despite:" }.into());
    lines.extend(reasons.iter().map(|r| r.to_string()));
    let to = k.setting("REPORT_TO", "water-team@example.com");
    k.gmail("Email the report", &to, &format!("Groundwater recharge, {period}"), &lines.join("\n"))?;
    log_run(k, "Log published run", "published", &reasons.join("; "), input, out) // last, so a failed run is retried
}

adesk::automation!(build_input, run, act);
