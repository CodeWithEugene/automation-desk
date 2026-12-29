//! Drought monitor with the standardised precipitation index. See ../README.md.
use adesk::chrono::NaiveDate;
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;

const STAGES: [&str; 4] = ["normal", "watch", "warning", "emergency"];
const READ_STAGES: &str = "SELECT DISTINCT ON (area_id) area_id, to_char(month, 'YYYY-MM') AS month, stage FROM drought_status
    WHERE decision <> 'blocked' ORDER BY area_id, drought_status.month DESC";
const READ_RAIN: &str = "SELECT area_id, source, json_object_agg(to_char(month, 'YYYY-MM'), mm::float8 ORDER BY month) AS months FROM rain_monthly GROUP BY area_id, source";
const SAVE_RAIN: &str = r#"INSERT INTO rain_monthly (area_id, source, month, mm) SELECT "areaId", source, (month || '-01')::date, mm
    FROM json_to_recordset($1::json) AS r("areaId" text, source text, month text, mm numeric)
    ON CONFLICT (area_id, source, month) DO UPDATE SET mm = excluded.mm RETURNING area_id"#;
const SAVE_STATUS: &str = r#"INSERT INTO drought_status (month, area_id, stage, proposed, decision, spi3, spi6, spi12, nasa_spi3, nasa_spi6, nasa_spi12, well, reasons)
    SELECT (month || '-01')::date, "areaId", stage, proposed, decision, spi3, spi6, spi12, "nasaSpi3", "nasaSpi6", "nasaSpi12", well, reasons
    FROM json_to_recordset($1::json) AS r(month text, "areaId" text, stage int, proposed int, decision text, spi3 numeric, spi6 numeric, spi12 numeric, "nasaSpi3" numeric, "nasaSpi6" numeric, "nasaSpi12" numeric, well text, reasons text)
    ON CONFLICT (area_id, month) DO UPDATE SET stage = excluded.stage, proposed = excluded.proposed, decision = excluded.decision, spi3 = excluded.spi3, spi6 = excluded.spi6, spi12 = excluded.spi12,
    nasa_spi3 = excluded.nasa_spi3, nasa_spi6 = excluded.nasa_spi6, nasa_spi12 = excluded.nasa_spi12, well = excluded.well, reasons = excluded.reasons RETURNING area_id"#;

#[derive(Deserialize)]
struct Input { month: String, areas: Vec<Area>, settings: Rules }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Area { id: String, name: String, contact: String, well_id: String, previous_stage: usize, era5: Series, nasa: Series, wells: Vec<Well> }

#[derive(Deserialize)]
struct Series { start: String, mm: Vec<Option<f64>> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Well { month: String, depth_m: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules { baseline_start: i32, baseline_end: i32, min_years: usize, dry_mm: f64, min_mean_mm_per_month: f64, max_source_gap: f64, well_min_years: usize, well_max_age_months: i32 }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or("") }
fn month_index(m: &str) -> i32 { m.get(..4).and_then(|y| y.parse::<i32>().ok()).unwrap_or(0) * 12 + m.get(5..7).and_then(|n| n.parse::<i32>().ok()).unwrap_or(1) - 1 }
fn month_name(i: i32) -> String { format!("{}-{:02}", i / 12, i % 12 + 1) }
fn days_in(m: &str) -> Result<i64> {
    let first = |i: i32| NaiveDate::from_ymd_opt(i / 12, (i % 12 + 1) as u32, 1).ok_or("bad month");
    Ok((first(month_index(m) + 1)? - first(month_index(m))?).num_days())
}

// Collect

/// One row per source and complete month. A month with a missing day stays out.
fn monthly_totals(id: &str, end: &str, era5: &Value, nasa: &Value) -> Result<Vec<Value>> {
    let mut sums: BTreeMap<&str, (f64, i64)> = BTreeMap::new();
    for (i, day) in list(&era5["daily"]["time"], "daily time")?.iter().enumerate() {
        let s = sums.entry(&day.as_str().ok_or("bad day")?[..7]).or_default();
        if let Some(mm) = era5["daily"]["precipitation_sum"][i].as_f64() { *s = (s.0 + mm, s.1 + 1); }
    }
    let mut rows = vec![];
    for (month, (mm, days)) in sums { if days == days_in(month)? { rows.push(json!({ "areaId": id, "source": "era5", "month": month, "mm": round(mm, 1) })); } }
    // NASA gives mm per day. -999 means no data and month 13 is the yearly mean.
    let rates: BTreeMap<&String, &Value> = nasa["properties"]["parameter"]["PRECTOTCORR"].as_object().ok_or("no NASA rain")?.iter().collect();
    for (key, rate) in rates {
        let (month, rate) = (format!("{}-{}", &key[..4], &key[4..]), rate.as_f64().unwrap_or(-999.0));
        if rate >= 0.0 && &key[4..] != "13" && month.as_str() <= &end[..7] { rows.push(json!({ "areaId": id, "source": "nasa", "month": month, "mm": round(rate * days_in(&month)? as f64, 1) })); }
    }
    Ok(rows)
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (sheet, channel, now) = (k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("SLACK_CHANNEL", "#drought"), k.now());
    let (first_month, refresh) = (k.setting("FIRST_MONTH", "1990-01"), k.setting_json("REFRESH_MONTHS", json!(4))?.as_i64().unwrap_or(4) as i32);
    let month = month_name(month_index(&now) - 1);
    let rows = k.sheet_rows("Read areas", &sheet, "Areas")?;
    let last = k.sql_rows("Read last stages", READ_STAGES, &[])?;
    let last_of = |id: &Value| last.as_array().into_iter().flatten().find(|r| r["area_id"] == *id).cloned().unwrap_or_default();
    let areas: Vec<&Value> = list(&rows, "Areas")?.iter().filter(|a| !text(a, "id").is_empty() && last_of(&a["id"])["month"] != *month).collect();
    if areas.is_empty() {
        k.slack("Say it is done", &channel, &format!("The drought check for {month} is already complete for every area."))?;
        k.stop(&format!("{month} is complete"));
    }

    let mut stored: HashMap<(String, String), Value> = HashMap::new();
    for r in list(&k.sql_rows("Read rain archive", READ_RAIN, &[])?, "rain archive")? { stored.insert((text(r, "area_id").into(), text(r, "source").into()), r["months"].clone()); }
    let wells = k.sheet_rows("Read well levels", &sheet, "Wells")?;
    let end = format!("{month}-{:02}", days_in(&month)?);
    let mut fresh = vec![];
    for (i, a) in areas.iter().enumerate() {
        // A new area gets the full record, others the last months, because ERA5 is revised.
        let complete = ["era5", "nasa"].iter().all(|s| stored.get(&(text(a, "id").into(), s.to_string())).is_some_and(|m| m.get(&first_month).is_some()));
        let start = if complete { month_name(month_index(&month) - refresh + 1) } else { first_month.clone() } + "-01";
        let (lat, lon) = (a["latitude"].to_string(), a["longitude"].to_string());
        let query = [("latitude", &*lat), ("longitude", &*lon), ("start_date", &*start), ("end_date", &*end), ("daily", "precipitation_sum"), ("models", "era5"), ("timezone", "UTC")];
        let era5 = k.fetch("Fetch ERA5 rain", "GET", "https://archive-api.open-meteo.com/v1/archive", Req { query: &query, item: Some(i), ..Default::default() })?;
        let query = [("parameters", "PRECTOTCORR"), ("community", "AG"), ("latitude", &*lat), ("longitude", &*lon), ("start", &start[..4]), ("end", &end[..4]), ("format", "JSON")];
        let nasa = k.fetch("Fetch NASA rain", "GET", "https://power.larc.nasa.gov/api/temporal/monthly/point", Req { query: &query, item: Some(i), ..Default::default() })?;
        fresh.push(monthly_totals(text(a, "id"), &end, &era5, &nasa)?);
    }
    // Per area, because psql gets its values through size-limited variables.
    for rows in &fresh { k.sql_write("Save rain archive", SAVE_RAIN, &[json!(rows)])?; }

    for r in fresh.iter().flatten() { stored.entry((text(r, "areaId").into(), text(r, "source").into())).or_insert_with(|| json!({}))[text(r, "month")] = r["mm"].clone(); }
    let series = |id: &str, source: &str| {
        let known = stored.get(&(id.to_string(), source.to_string())).cloned().unwrap_or_default();
        let mm: Vec<Value> = (month_index(&first_month)..=month_index(&month)).map(|i| known[month_name(i)].clone()).collect();
        json!({ "start": first_month, "mm": mm })
    };
    let plain = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() });
    let mut out = vec![];
    for a in areas {
        let (id, well) = (text(a, "id"), plain(&a["wellId"]));
        let levels: Vec<Value> = list(&wells, "Wells")?.iter().filter(|w| !well.is_empty() && plain(&w["wellId"]) == well && w["depthM"].is_number()).map(|w| json!({ "month": w["month"], "depthM": w["depthM"] })).collect();
        out.push(json!({ "id": id, "name": a["name"], "contact": text(a, "contactEmail"), "wellId": well, "previousStage": last_of(&a["id"])["stage"].as_u64().unwrap_or(0),
            "era5": series(id, "era5"), "nasa": series(id, "nasa"), "wells": levels }));
    }
    let rules = json!({ "baselineStart": 1991, "baselineEnd": 2020, "minYears": 30, "dryMm": 1, "minMeanMmPerMonth": 10, "maxSourceGap": 1, "wellMinYears": 10, "wellMaxAgeMonths": 1 });
    Ok(json!({ "now": now, "month": month, "areas": out, "settings": k.setting_json("RULES", rules)? }))
}

// Decide: the statistics. The same algorithms as in logic.js, so that all versions give the same index.

/// Log of the gamma function (Lanczos, g = 7).
fn ln_gamma(z: f64) -> f64 {
    const C: [f64; 8] = [676.5203681218851, -1259.1392167224028, 771.323_428_777_653_1, -176.615_029_162_140_6, 12.507343278686905, -0.13857109526572012, 9.984_369_578_019_572e-6, 1.5056327351493116e-7];
    let t = z + 6.5;
    let s = C.iter().enumerate().fold(0.999_999_999_999_809_9, |s, (i, v)| s + v / (z + i as f64));
    0.5 * (2.0 * PI).ln() + (z - 0.5) * t.ln() - t + s.ln()
}

/// Share of a gamma distribution with shape a and scale 1 that lies below x: a series for small x, a continued fraction (Lentz) for large x.
fn gamma_cdf(a: f64, x: f64) -> f64 {
    let front = (a * x.ln() - x - ln_gamma(a)).exp();
    if x < a + 1.0 {
        let (mut term, mut sum, mut n) = (1.0 / a, 1.0 / a, 1.0);
        while n < 1000.0 && term > sum * 1e-15 {
            term *= x / (a + n);
            sum += term;
            n += 1.0;
        }
        return sum * front;
    }
    let mut b = x + 1.0 - a;
    let (mut c, mut d) = (1e300, 1.0 / b);
    let mut h = d;
    for i in 1..1000 {
        let i = f64::from(i);
        let an = -i * (i - a);
        b += 2.0;
        d = 1.0 / (an * d + b);
        c = b + an / c;
        h *= d * c;
        if (d * c - 1.0).abs() < 1e-15 { break; }
    }
    1.0 - front * h
}

/// Inverse of the standard normal distribution (Acklam). The relative error is below 1.2e-9.
fn normal_quantile(p: f64) -> f64 {
    let poly = |cs: &[f64], x: f64| cs.iter().fold(0.0, |s, c| s * x + c);
    let tail = |q: f64| {
        poly(&[-7.784894002430293e-3, -3.223964580411365e-1, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783], q)
            / poly(&[7.784695709041462e-3, 3.224671290700398e-1, 2.445134137142996, 3.754408661907416, 1.0], q)
    };
    if p < 0.02425 { return tail((-2.0 * p.ln()).sqrt()); }
    if p > 1.0 - 0.02425 { return -tail((-2.0 * (1.0 - p).ln()).sqrt()); }
    let (q, r) = (p - 0.5, (p - 0.5) * (p - 0.5));
    poly(&[-39.69683028665376, 220.9460984245205, -275.9285104469687, 138.357751867269, -30.66479806614716, 2.506628277459239], r) * q
        / poly(&[-54.47609879822406, 161.5858368580409, -155.6989798598866, 66.80131188771972, -13.28068155288572, 1.0], r)
}

/// Rain over the k months that end at month i. None when a month is missing.
fn total(series: &Series, k: i32, i: i32) -> Option<f64> {
    let at = i - month_index(&series.start);
    let part = series.mm.get(usize::try_from(at - k + 1).ok()?..=usize::try_from(at).ok()?)?;
    part.iter().try_fold(0.0, |s, v| v.map(|v| s + v))
}

#[derive(Clone)]
enum Fit { Gamma { shape: f64, scale: f64, dry_share: f64, floor: f64 }, DryTime, Problem(String) }

/// Gamma fit (Thom's maximum likelihood estimate) for one calendar month over the baseline years. Dry totals are counted apart, because a gamma has no zero.
fn fit_month(series: &Series, k: i32, month: i32, cfg: &Rules) -> Fit {
    let known: Vec<f64> = (cfg.baseline_start..=cfg.baseline_end).filter_map(|y| total(series, k, y * 12 + month)).collect();
    let wet: Vec<f64> = known.iter().copied().filter(|v| *v >= cfg.dry_mm).collect();
    if known.len() < cfg.min_years { return Fit::Problem(format!("only {} complete baseline years, need {}", known.len(), cfg.min_years)); }
    let (n, dry, count) = (known.len() as f64, (known.len() - wet.len()) as f64, wet.len() as f64);
    let floor = (dry + 1.0) / (2.0 * (n + 1.0));
    let mean = wet.iter().fold(0.0, |s, v| s + v) / count.max(1.0);
    if normal_quantile(floor) > -1.0 || mean * count / n < cfg.min_mean_mm_per_month * f64::from(k) { return Fit::DryTime; }
    let spread = mean.ln() - wet.iter().fold(0.0, |s, v| s + v.ln()) / count;
    if spread <= 1e-9 { return Fit::Problem("every baseline year has the same rain, so the record looks wrong".into()); }
    let shape = (1.0 + (1.0 + 4.0 * spread / 3.0).sqrt()) / (4.0 * spread);
    Fit::Gamma { shape, scale: mean / shape, dry_share: dry / (n + 1.0), floor }
}

/// The index of one series and accumulation time, with one fit per calendar month.
struct Index<'a> { series: &'a Series, k: i32, cfg: &'a Rules, fits: HashMap<i32, Fit> }

impl Index<'_> {
    fn at(&mut self, i: i32) -> (Option<f64>, Option<f64>, Fit) {
        let (series, k, cfg) = (self.series, self.k, self.cfg);
        let fit = self.fits.entry(i % 12).or_insert_with(|| fit_month(series, k, i % 12, cfg)).clone();
        let mm = total(series, k, i);
        let spi = match (&fit, mm) {
            (Fit::Gamma { shape, scale, dry_share, floor }, Some(mm)) => {
                let p = if mm < cfg.dry_mm { *floor } else { dry_share + (1.0 - dry_share) * gamma_cdf(*shape, mm / scale) };
                Some(round(normal_quantile(p.clamp(1e-6, 1.0 - 1e-6)), 2).clamp(-3.0, 3.0))
            }
            _ => None,
        };
        (spi, mm, fit)
    }
}

// Decide: the drought

struct Scale { months: i32, spi: Option<f64>, nasa_spi: Option<f64>, total_mm: Option<f64>, dry_time: bool, problem: Option<String>, in_drought: bool, severity: u8, since: Option<String>, magnitude: Option<f64> }

/// WMO: a drought starts when the index, staying negative, reaches -1 and ends when it turns positive.
fn assess_scale(area: &Area, k: i32, now: i32, cfg: &Rules) -> Scale {
    let index = |series| Index { series, k, cfg, fits: HashMap::new() };
    let mut main = index(&area.era5);
    let (spi, mm, fit) = main.at(now);
    // A dry season without a usable index inside the event does not end it.
    let (mut size, mut worst, mut first, mut i) = (0.0, 0.0f64, now, now);
    while spi.is_some() {
        match main.at(i) {
            (_, None, _) => break,
            (Some(v), ..) if v > 0.0 => break,
            (Some(v), ..) => (size, worst, first) = (size - v, worst.min(v), i),
            (None, _, Fit::DryTime) => {}
            _ => break,
        }
        i -= 1;
    }
    let active = worst <= -1.0;
    Scale { months: k, spi, nasa_spi: index(&area.nasa).at(now).0, total_mm: mm.map(|v| round(v, 1)), dry_time: matches!(fit, Fit::DryTime), problem: if let Fit::Problem(p) = fit { Some(p) } else { None }, in_drought: active,
        severity: match spi { Some(s) if s <= -2.0 => 3, Some(s) if s <= -1.5 => 2, Some(s) if s <= -1.0 => 1, _ => 0 }, since: active.then(|| month_name(first)), magnitude: active.then(|| round(size, 2)) }
}

/// Percentile as in the NIST handbook, the method that USGS uses for well levels.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let at = p * (sorted.len() as f64 + 1.0);
    let k = at.floor() as usize;
    if k < 1 { return sorted[0]; }
    if k >= sorted.len() { return sorted[sorted.len() - 1]; }
    sorted[k - 1] + (at - k as f64) * (sorted[k] - sorted[k - 1])
}

/// The newest reading against the same calendar month in other years. Depth grows downwards, so levels are negative depths.
fn well_class(wells: &[Well], now: i32, cfg: &Rules) -> Option<&'static str> {
    let recent = wells.iter().filter(|w| month_index(&w.month) <= now).max_by(|a, b| a.month.cmp(&b.month))?;
    if now - month_index(&recent.month) > cfg.well_max_age_months { return None; }
    let mut others: Vec<f64> = wells.iter().filter(|w| w.month < recent.month && w.month[5..] == recent.month[5..]).map(|w| -w.depth_m).collect();
    if others.len() < cfg.well_min_years { return None; }
    others.sort_by(f64::total_cmp);
    Some(if -recent.depth_m < percentile(&others, 0.1) { "low" } else if -recent.depth_m < percentile(&others, 0.25) { "below" } else { "ok" })
}
fn well_words(class: &str) -> &'static str { match class { "low" => "much below normal", "below" => "below normal", _ => "normal or higher" } }

struct Assessed { stage: usize, decision: &'static str, well: Option<&'static str>, well_request: bool, reasons: Vec<String>, line: String, scales: Vec<Scale> }

fn assess(area: &Area, now: i32, cfg: &Rules) -> Assessed {
    let (name, previous) = (&area.name, area.previous_stage);
    let scales: Vec<Scale> = [3, 6, 12].iter().map(|k| assess_scale(area, *k, now, cfg)).collect();
    let mut problems: Vec<String> = vec![];
    for s in &scales {
        let found = if s.total_mm.is_none() { Some("rain is missing in the last 12 months".to_string()) } else { s.problem.clone() };
        if let Some(p) = found.filter(|p| !problems.contains(p)) { problems.push(p); }
    }
    if !problems.is_empty() {
        let line = format!("{name}: not assessed, {}. The stage stays at {}.", problems.join("; "), STAGES[previous]);
        return Assessed { stage: previous, decision: "blocked", well: None, well_request: false, reasons: problems, line, scales };
    }

    let (s3, s6, s12) = (&scales[0], &scales[1], &scales[2]);
    let well = well_class(&area.wells, now, cfg);
    let stage = if s12.in_drought && s12.severity >= 2 && well == Some("low") { 3 }
        else if s12.in_drought || (s3.severity >= 2 && s6.severity >= 2) { 2 }
        else { usize::from(scales.iter().any(|s| s.in_drought)) };

    let mut reasons = vec![];
    for s in &scales {
        if let (Some(spi), Some(since), Some(magnitude)) = (s.spi, &s.since, s.magnitude) { reasons.push(format!("{}-month rain has been in drought since {since} (SPI {spi}, magnitude {magnitude})", s.months)); }
        if s.dry_time { reasons.push(format!("{}-month rain is always low at this time of year, so its SPI is not used", s.months)); }
    }
    let mut apart = false;
    for s in &scales {
        if let (Some(spi), Some(nasa)) = (s.spi, s.nasa_spi) {
            if round(spi - nasa, 2).abs() >= cfg.max_source_gap { apart = true; reasons.push(format!("the sources disagree on {}-month rain: SPI {spi} from ERA5, {nasa} from NASA POWER", s.months)); }
        }
    }
    if stage > 0 && scales.iter().all(|s| s.nasa_spi.is_none()) { reasons.push("NASA POWER has no value, so the rain has no second source".into()); }
    if let Some(w) = well.filter(|_| stage > 0) { reasons.push(format!("the well is {} for the month", well_words(w))); }
    if well == Some("low") && !s12.in_drought { reasons.push("the well is much below normal without a 12-month rain drought, so check pumping before blaming the weather".into()); }

    let changed = stage != previous;
    let decision = if !changed { "hold" } else if stage.max(previous) >= 2 || apart { "ask" } else { "auto" };
    let spis: Vec<String> = scales.iter().map(|s| format!("SPI-{} {}", s.months, s.spi.map_or("not used".into(), |v| v.to_string()))).collect();
    let line = format!("{name}: {}{}. {}{}.", STAGES[stage], if changed { format!(" (was {})", STAGES[previous]) } else { String::new() }, spis.join(", "), well.map(|w| format!(", well {}", well_words(w))).unwrap_or_default());
    Assessed { stage, decision, well, well_request: stage >= 2 && !area.well_id.is_empty() && well.is_none(), reasons, line, scales }
}

fn run(data: Value) -> Result<Value> {
    let Input { month, areas, settings } = serde_json::from_value(data)?;
    let results: Vec<(&Area, Assessed)> = areas.iter().map(|a| (a, assess(a, month_index(&month), &settings))).collect();
    let asks: Vec<String> = results.iter().filter(|(_, r)| r.decision == "ask").map(|(_, r)| std::iter::once(r.line.clone()).chain(r.reasons.iter().map(|x| format!("- {x}"))).collect::<Vec<_>>().join("\n")).collect();
    let blocked: Vec<Value> = results.iter().filter(|(_, r)| r.decision == "blocked").map(|(a, r)| json!({ "areaId": a.id, "name": a.name, "title": format!("Drought data problem in {}, {month}", a.name), "text": r.line })).collect();
    let requests: Vec<Value> = results.iter().filter(|(_, r)| r.well_request).map(|(a, r)| json!({ "areaId": a.id, "name": a.name, "title": format!("Measure the monitoring well in {}", a.name),
        "text": format!("{} is at drought stage {} and has no usable well reading for {month}. Please measure depth to water and add it to the Wells tab.", a.name, STAGES[r.stage]) })).collect();
    let question = (!asks.is_empty()).then(|| format!("Drought stages for {month} need your decision.\n\n{}\n\nPublish these changes?", asks.join("\n\n")));
    let out: Vec<Value> = results.iter().map(|(a, r)| {
        let scales: Vec<Value> = r.scales.iter().map(|s| json!({ "months": s.months, "spi": s.spi, "nasaSpi": s.nasa_spi, "totalMm": s.total_mm, "dryTime": s.dry_time, "problem": s.problem, "inDrought": s.in_drought, "severity": s.severity, "since": s.since, "magnitude": s.magnitude })).collect();
        json!({ "areaId": a.id, "name": a.name, "contact": a.contact, "previousStage": a.previous_stage, "stage": r.stage, "decision": r.decision, "well": r.well, "wellRequest": r.well_request, "reasons": r.reasons, "scales": scales, "line": r.line })
    }).collect();
    Ok(json!({ "month": month, "areas": out, "blocked": blocked, "wellRequests": requests, "question": question }))
}

// Act

fn open_task(k: &mut Kit, step: &str, summary: &str, body: &str) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let issue = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": body } });
    k.send(step, "POST", &url, Req { body: Some(issue), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, _input: &Value, out: &Value) -> Result<()> {
    let (channel, month) = (k.setting("SLACK_CHANNEL", "#drought"), text(out, "month"));
    let approved = match out["question"].as_str() { Some(q) => k.approval("Ask drought lead", &channel, q)?, None => false };
    let (mut lines, mut rows) = (vec![format!("Drought bulletin for {month}")], vec![]);
    for a in list(&out["areas"], "areas")? {
        let (name, line, contact) = (text(a, "name"), text(a, "line"), text(a, "contact"));
        let reasons: Vec<&str> = list(&a["reasons"], "reasons")?.iter().filter_map(Value::as_str).collect();
        let decision = match text(a, "decision") { "ask" if approved => "approved", "ask" => "rejected", d => d };
        let label = |key: &str| STAGES[a[key].as_u64().unwrap_or(0) as usize];
        let kept = if decision == "rejected" { "previousStage" } else { "stage" }; // a refused area keeps its earlier stage
        if decision == "auto" || decision == "approved" {
            let subject = format!("Drought stage for {name}: {}", label(kept));
            let detail = std::iter::once(line.to_string()).chain(reasons.iter().map(|r| format!("- {r}"))).collect::<Vec<_>>().join("\n");
            if contact.is_empty() { k.slack("Report missing contact", &channel, &format!("{subject}. Nobody was told, because the Areas tab has no contact."))?; }
            else { k.gmail("Email area contact", contact, &subject, &detail)?; }
        }
        if decision == "rejected" {
            open_task(k, "Open review task", &format!("Drought stage refused for {name}, {month}"), &format!("{line}\n{}", reasons.join("\n")))?;
            lines.push(format!("{name}: stays at {}, the change to {} was refused.", label(kept), label("stage")));
        } else { lines.push(line.into()); }
        let spi = |i: usize, key: &str| a["scales"][i][key].clone();
        rows.push(json!({ "month": month, "areaId": a["areaId"], "stage": a[kept], "proposed": a["stage"], "decision": decision, "spi3": spi(0, "spi"), "spi6": spi(1, "spi"), "spi12": spi(2, "spi"),
            "nasaSpi3": spi(0, "nasaSpi"), "nasaSpi6": spi(1, "nasaSpi"), "nasaSpi12": spi(2, "nasaSpi"), "well": a["well"], "reasons": reasons.join("; ") }));
    }
    let bulletin = lines.join("\n");
    k.slack("Post bulletin", &channel, &bulletin)?;
    let to = k.setting("BULLETIN_TO", "water-team@example.com");
    k.gmail("Email bulletin", &to, &format!("Drought bulletin, {month}"), &bulletin)?;
    for b in list(&out["blocked"], "blocked")? { open_task(k, "Open data task", text(b, "title"), text(b, "text"))?; }
    for w in list(&out["wellRequests"], "well requests")? { open_task(k, "Request well reading", text(w, "title"), text(w, "text"))?; }
    k.sql_write("Save drought status", SAVE_STATUS, &[json!(rows)])?; // last, so a failed run is repeated
    Ok(())
}

adesk::automation!(build_input, run, act);
