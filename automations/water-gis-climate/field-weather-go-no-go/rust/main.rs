//! Weather go or no-go for field crews. See ../README.md.
use adesk::chrono::{DateTime, Datelike, Days, Duration, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};

const FIELDS: [(&str, &str); 6] = [("gust", "wind_gusts_10m"), ("rain", "precipitation"), ("temp", "temperature_2m"), ("feels", "apparent_temperature"), ("dew", "dew_point_2m"), ("code", "weather_code")];
const KINDS: [&str; 7] = ["thunder", "gust", "heat", "rain", "cold", "dew", "drying"];
const THUNDER: [f64; 4] = [95.0, 96.0, 97.0, 99.0]; // WMO weather codes

const READ_JOBS: &str = r#"
SELECT j.id, j.crew, j.crew_email, j.crew_phone, j.supplier_email, j.site, j.latitude::float8, j.longitude::float8, j.task, to_char(j.work_date, 'YYYY-MM-DD') AS work_date,
j.start_hour, j.duration_hours, j.earliest_hour, j.latest_hour,
(SELECT json_build_object('maxGustMs', l.max_gust_ms, 'maxRainMm', l.max_rain_mm, 'minTempC', l.min_temp_c, 'maxFeelsC', l.max_feels_c, 'minDewSpreadC', l.min_dew_spread_c, 'dryHoursAfter', l.dry_hours_after) FROM task_limits l WHERE l.task = j.task) AS limits,
(SELECT json_build_object('outcome', c.outcome, 'date', c.for_date, 'hour', c.for_hour) FROM weather_calls c WHERE c.job_id = j.id AND c.told_at IS NOT NULL ORDER BY c.run_at DESC LIMIT 1) AS last_told,
(SELECT json_build_object('date', c.for_date, 'hour', c.for_hour, 'toDate', c.to_date, 'toHour', c.to_hour) FROM weather_calls c WHERE c.job_id = j.id AND c.answer = 'rejected' ORDER BY c.run_at DESC LIMIT 1) AS refused,
(SELECT coalesce(json_agg(DISTINCT to_char(o.work_date, 'YYYY-MM-DD')), '[]'::json) FROM jobs o WHERE o.crew = j.crew AND o.id <> j.id AND o.status = 'planned') AS crew_busy
FROM jobs j WHERE j.status = 'planned' AND j.work_date BETWEEN current_date - 1 AND current_date + 2 ORDER BY j.work_date, j.start_hour, j.id"#;
const SAVE_CALLS: &str = r#"
INSERT INTO weather_calls (run_at, job_id, outcome, route, for_date, for_hour, to_date, to_hour, reasons)
SELECT $1::timestamptz, r."jobId", r.outcome, r.route, r.date, r.hour, r."toDate", r."toHour", r.reasons
FROM json_to_recordset($2::json) AS r("jobId" text, outcome text, route text, date text, hour int, "toDate" text, "toHour" int, reasons json)
ON CONFLICT (run_at, job_id) DO NOTHING RETURNING job_id"#;
const MOVE_JOBS: &str = r#"
UPDATE jobs SET work_date = coalesce(r."toDate"::date, jobs.work_date), start_hour = coalesce(r."toHour", jobs.start_hour), status = CASE WHEN r."toDate" IS NULL THEN 'on_hold' ELSE 'planned' END
FROM json_to_recordset($1::json) AS r("jobId" text, date text, hour int, "toDate" text, "toHour" int)
WHERE jobs.id = r."jobId" AND jobs.status = 'planned' AND jobs.work_date = r.date::date AND jobs.start_hour = r.hour RETURNING jobs.id"#;

#[derive(Deserialize)]
struct Input { jobs: Vec<Job>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { final_hours: f64, notice_hours: f64, work_days: Vec<u32> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    id: String, crew: String, crew_email: String, crew_phone: String, supplier_email: String, site: String, task: String, date: String, hour: i64, duration_hours: i64, earliest: i64, latest: i64,
    limits: Option<Limits>, last_told: Option<Told>, refused: Option<Refused>, crew_busy: Vec<String>, local_now: String, models: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits { max_gust_ms: Option<f64>, max_rain_mm: Option<f64>, min_temp_c: Option<f64>, max_feels_c: Option<f64>, min_dew_spread_c: Option<f64>, dry_hours_after: i64 }

#[derive(Deserialize)]
struct Told { outcome: String, date: String, hour: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Refused { date: String, hour: i64, to_date: Option<String>, to_hour: Option<i64> }

type Series = Vec<Option<f64>>;
#[derive(Deserialize)]
struct Model { name: String, gust: Series, rain: Series, temp: Series, feels: Series, dew: Series, code: Series }

struct HourValues { gust: f64, rain: f64, temp: [f64; 2], feels: [f64; 2], dew: [f64; 2], code: [f64; 2] }
struct Problem<'a> { kind: &'static str, value: f64, limit: f64, hour: i64, model: &'a str }
#[derive(PartialEq)]
enum State { Clear, Split, Bad, Unknown }
struct Fit<'a> { state: State, found: Vec<Problem<'a>>, gust: f64, rain: f64 }
struct Decision { outcome: &'static str, to_date: Option<String>, to_hour: Option<i64>, reasons: Vec<String>, gust: f64, rain: f64, safety: bool }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Call<'a> {
    job_id: &'a str, crew: &'a str, crew_email: &'a str, crew_phone: &'a str, supplier_email: &'a str, site: &'a str, task: &'a str, route: &'static str, outcome: &'static str, date: &'a str, hour: i64,
    to_date: Option<String>, to_hour: Option<i64>, safety: bool, hold: bool, reasons: Vec<String>, subject: String, text: String, board: String, sms: String, supplier_text: String,
}

fn hh(h: i64) -> String { format!("{h:02}:00") }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }

// Collect

fn faults(j: &Value) -> Vec<&'static str> {
    let between = |key: &str, low: f64, high: f64| j[key].as_f64().is_some_and(|v| (low..=high).contains(&v));
    let mut out = vec![];
    if !between("latitude", -90.0, 90.0) || !between("longitude", -180.0, 180.0) { out.push("no usable coordinates"); }
    let hours_fit = between("earliest_hour", 0.0, 23.0) && between("latest_hour", 1.0, 24.0) && between("duration_hours", 1.0, f64::MAX) && {
        let n = |key: &str| j[key].as_f64().unwrap_or(0.0);
        between("start_hour", n("earliest_hour"), n("latest_hour") - n("duration_hours"))
    };
    if !hours_fit { out.push("the hours do not fit together"); }
    if !text(j, "crew_email").contains('@') { out.push("no crew email"); }
    out
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, office) = (k.now(), k.setting("OFFICE_CHANNEL", "#site-planning"));
    let rows = k.sql_rows("Read planned jobs", READ_JOBS, &[])?;
    let (mut good, mut broken) = (vec![], vec![]);
    for j in rows.as_array().into_iter().flatten().filter(|j| !text(j, "id").is_empty()) {
        let bad = faults(j); // one bad coordinate would make the whole forecast request fail
        if bad.is_empty() { good.push(j); } else { broken.push(format!("- {}, {}: {}", text(j, "id"), text(j, "site"), bad.join(", "))); }
    }
    if !broken.is_empty() { k.slack("Report broken rows", &office, &format!("No weather check is possible for these jobs. Fix the rows:\n{}", broken.join("\n")))?; }
    if good.is_empty() {
        k.sql_write("Log quiet run", "INSERT INTO weather_runs (run_at, jobs) VALUES ($1, 0) RETURNING run_at", &[json!(now)])?;
        k.stop("No job to check");
    }

    let join = |key: &str| good.iter().map(|j| j[key].to_string()).collect::<Vec<_>>().join(",");
    let query = [("latitude", &*join("latitude")), ("longitude", &*join("longitude")), ("hourly", "temperature_2m,apparent_temperature,dew_point_2m,precipitation,wind_gusts_10m,weather_code"),
        ("models", "ecmwf_ifs025,icon_seamless"), ("wind_speed_unit", "ms"), ("timezone", "auto"), ("forecast_days", "5")];
    let sites = k.fetch("Fetch two forecasts", "GET", "https://api.open-meteo.com/v1/forecast", Req { query: &query, ..Default::default() })?;
    let sites = if sites.is_array() { sites } else { json!([sites]) }; // a single site comes back as an object
    let mut jobs = vec![];
    for (i, j) in good.iter().enumerate() {
        let site = &sites[i];
        let local = DateTime::parse_from_rfc3339(&now)? + Duration::seconds(site["utc_offset_seconds"].as_i64().ok_or("no forecast for a site")?);
        let models: Vec<Value> = [("ECMWF", "ecmwf_ifs025"), ("ICON", "icon_seamless")].iter().map(|(name, id)| {
            let mut m = json!({ "name": name });
            for (key, field) in FIELDS { m[key] = site["hourly"].get(format!("{field}_{id}")).cloned().unwrap_or(json!([])); }
            m
        }).collect();
        jobs.push(json!({ "id": j["id"], "crew": j["crew"], "crewEmail": j["crew_email"], "crewPhone": text(j, "crew_phone"), "supplierEmail": text(j, "supplier_email"), "site": j["site"], "task": j["task"],
            "date": j["work_date"], "hour": j["start_hour"], "durationHours": j["duration_hours"], "earliest": j["earliest_hour"], "latest": j["latest_hour"],
            "limits": j["limits"], "lastTold": j["last_told"], "refused": j["refused"], "crewBusy": j["crew_busy"], "localNow": local.format("%Y-%m-%dT%H:%M").to_string(), "models": models }));
    }
    Ok(json!({ "now": now, "jobs": jobs, "settings": { "finalHours": k.setting_json("FINAL_HOURS", json!(14))?, "noticeHours": k.setting_json("NOTICE_HOURS", json!(2))?, "workDays": k.setting_json("WORK_DAYS", json!([1, 2, 3, 4, 5]))? } }))
}

// Decide

fn at(series: &Series, i: i64) -> Option<f64> { *series.get(usize::try_from(i).ok()?)? }

/// Forecast values of one working hour, or None when any is missing.
/// Gusts and rain are stamped at the end of the hour they cover. The rest are readings at a moment, so both ends of the hour count.
fn hour_of(m: &Model, i: i64) -> Option<HourValues> {
    let ends = |s: &Series| Some([at(s, i)?, at(s, i + 1)?]);
    Some(HourValues { gust: at(&m.gust, i + 1)?, rain: at(&m.rain, i + 1)?, temp: ends(&m.temp)?, feels: ends(&m.feels)?, dew: ends(&m.dew)?, code: ends(&m.code)? })
}

/// Every limit that one working hour breaks, as (kind, value, limit). A limit left blank is not checked.
fn breaches(v: &HourValues, l: &Limits) -> Vec<(&'static str, f64, f64)> {
    let spread = round((v.temp[0] - v.dew[0]).min(v.temp[1] - v.dew[1]), 1);
    let mut out = vec![];
    if v.code.iter().any(|c| THUNDER.contains(c)) { out.push(("thunder", 0.0, 0.0)); }
    let over = [("gust", v.gust, l.max_gust_ms, 1.0), ("heat", v.feels[0].max(v.feels[1]), l.max_feels_c, 1.0), ("rain", v.rain, l.max_rain_mm, 1.0),
        ("cold", v.temp[0].min(v.temp[1]), l.min_temp_c, -1.0), ("dew", spread, l.min_dew_spread_c, -1.0)];
    out.extend(over.into_iter().filter_map(|(kind, value, limit, sign)| limit.filter(|x| sign * value > sign * x).map(|x| (kind, value, x))));
    out
}

/// Does the job fit if it starts at hour `start`, counted from local midnight today? Each forecast model answers separately.
fn assess<'a>(job: &'a Job, limits: &Limits, start: i64) -> Fit<'a> {
    let end = start + job.duration_hours;
    let (mut found, mut known, mut clear, mut top_gust, mut top_rain) = (vec![], true, 0, 0f64, 0f64);
    for m in &job.models {
        let (before, mut rain) = (found.len(), 0.0);
        for i in start..end {
            let Some(v) = hour_of(m, i) else { known = false; continue };
            top_gust = top_gust.max(v.gust);
            rain += v.rain;
            found.extend(breaches(&v, limits).into_iter().map(|(kind, value, limit)| Problem { kind, value, limit, hour: i % 24, model: &m.name }));
        }
        if let Some(max) = limits.max_rain_mm {
            for i in end..end + limits.dry_hours_after {
                match at(&m.rain, i + 1) {
                    None => known = false,
                    Some(wet) if wet > max => found.push(Problem { kind: "drying", value: wet, limit: limits.dry_hours_after as f64, hour: i % 24, model: &m.name }),
                    _ => {}
                }
            }
        }
        top_rain = top_rain.max(rain);
        if found.len() == before { clear += 1; }
    }
    let state = if job.models.is_empty() || !known { State::Unknown } else if clear == job.models.len() { State::Clear } else if clear > 0 { State::Split } else { State::Bad };
    Fit { state, found, gust: top_gust, rain: round(top_rain, 1) }
}

/// The clear start nearest to the planned hour on one day. A tie goes to the earlier start.
fn best_start(job: &Job, limits: &Limits, day: i64, from: i64) -> Option<i64> {
    (job.earliest.max(from)..=job.latest - job.duration_hours).filter(|h| assess(job, limits, day * 24 + h).state == State::Clear).min_by_key(|h| ((h - job.hour).abs(), *h))
}

/// One line for each kind of problem, with its worst hour and the models that show it.
fn explain(found: &[Problem], models: &[Model]) -> Vec<String> {
    KINDS.iter().filter_map(|kind| {
        let hits: Vec<&Problem> = found.iter().filter(|f| f.kind == *kind).collect();
        let sign = if ["cold", "dew"].contains(kind) { -1.0 } else { 1.0 };
        let w = hits.iter().copied().reduce(|a, b| if sign * b.value > sign * a.value { b } else { a })?;
        let (value, limit, when) = (w.value, w.limit, hh(w.hour));
        let line = match *kind {
            "thunder" => format!("thunder around {when}"),
            "gust" => format!("gusts of {value} m/s from {when} (limit {limit})"),
            "heat" => format!("feels like {value} °C around {when} (limit {limit})"),
            "rain" => format!("{value} mm of rain from {when} (limit {limit} mm an hour)"),
            "cold" => format!("{value} °C around {when} (needs {limit})"),
            "dew" => format!("only {value} °C above the dew point around {when} (needs {limit})"),
            _ => format!("{value} mm of rain from {when}, inside the {limit} dry hours needed after finishing"),
        };
        let names: Vec<&str> = models.iter().map(|m| m.name.as_str()).filter(|n| hits.iter().any(|f| f.model == *n)).collect();
        Some(if names.len() == models.len() { format!("{line}, in every forecast") } else { format!("{line}, only in {}", names.join(" and ")) })
    }).collect()
}

fn decide(job: &Job, cfg: &Settings) -> Result<Option<Decision>> {
    let (planned, today) = (NaiveDate::parse_from_str(&job.date, "%Y-%m-%d")?, NaiveDate::parse_from_str(&job.local_now[..10], "%Y-%m-%d")?);
    let day = (planned - today).num_days();
    let now_hour = job.local_now[11..13].parse::<f64>()? + job.local_now[14..16].parse::<f64>()? / 60.0;
    let start = day * 24 + job.hour;
    if start as f64 <= now_hour { return Ok(None); } // already under way
    let check = |reason: String| Ok(Some(Decision { outcome: "check", to_date: Some(job.date.clone()), to_hour: Some(job.hour), reasons: vec![reason], gust: 0.0, rain: 0.0, safety: false }));
    let Some(limits) = &job.limits else { return check(format!("no weather limits are set for {}", job.task)) };
    let plan = assess(job, limits, start);
    if plan.state == State::Unknown { return check("the forecast has gaps in the hours of this job".into()); }
    let seen = |outcome, to_date, to_hour| Ok(Some(Decision { outcome, to_date, to_hour, reasons: explain(&plan.found, &job.models), gust: plan.gust, rain: plan.rain,
        safety: plan.found.iter().any(|f| ["thunder", "gust", "heat"].contains(&f.kind)) }));
    if plan.state == State::Clear { return seen("go", Some(job.date.clone()), Some(job.hour)); }
    if plan.state == State::Split && start as f64 - now_hour > cfg.final_hours { return seen("watch", Some(job.date.clone()), Some(job.hour)); }

    if let Some(h) = best_start(job, limits, day, (now_hour + cfg.notice_hours).ceil() as i64 - day * 24) { return seen("move", Some(job.date.clone()), Some(h)); }
    let days = job.models.iter().map(|m| m.gust.len()).min().unwrap_or(0) as i64 / 24;
    for d in day + 1..days {
        let other = planned + Days::new((d - day) as u64);
        if !cfg.work_days.contains(&other.weekday().num_days_from_sunday()) || job.crew_busy.contains(&other.to_string()) { continue; }
        if let Some(h) = best_start(job, limits, d, 0) { return seen("postpone", Some(other.to_string()), Some(h)); }
    }
    seen("postpone", None, None)
}

/// (subject, text for the crew, line for the board)
fn describe(job: &Job, d: &Decision, target: Option<&str>) -> (String, String, String) {
    let (title, plan, end) = (format!("{} at {}", job.task, job.site), format!("{} {}", job.date, hh(job.hour)), hh(job.hour + job.duration_hours));
    let (hello, short) = (format!("Hello {},\n\n", job.crew), d.reasons.join("; "));
    let why = d.reasons.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n");
    match d.outcome {
        "go" => (format!("Go: {title}, {plan}"), format!("{hello}Both forecasts are clear for {title} on {plan} to {end}.\nHighest gust {} m/s, total rain {} mm in the worse forecast.\n\nThis is a forecast, not a measurement. Stop if conditions on site pass your limits, and for 30 minutes after any thunder.", d.gust, d.rain),
            format!("GO {title}, {plan}")),
        "watch" => (format!("Not confirmed: {title}, {plan}"), format!("{hello}The forecasts disagree about {title} on {plan} to {end}:\n{why}\n\nPrepare, but do not travel until the next check confirms it."), format!("WAIT {title}, {plan}: {short}")),
        "check" => (String::new(), format!("{title} on {plan} has no weather call, because {}. Please decide by hand.", d.reasons.join(" and ")), format!("CHECK {title}, {plan}: {short}")),
        _ => {
            let after = target.map_or("No later slot in the forecast works. The office will call you with a new date.".into(), |t| format!("The new start is {t}. You will get a weather call for it."));
            (target.map_or(format!("On hold: {title}"), |t| format!("New time: {title}, {t}")), format!("{hello}{title} on {plan} is off:\n{why}\n\n{after}"), format!("CHANGE {title}, {plan} to {}: {short}", target.unwrap_or("on hold")))
        }
    }
}

fn run(data: Value) -> Result<Value> {
    let Input { jobs, settings } = serde_json::from_value(data)?;
    let (mut calls, mut changes) = (vec![], vec![]);
    for job in &jobs {
        let Some(d) = decide(job, &settings)? else { continue };
        let change = ["move", "postpone"].contains(&d.outcome);
        let slot = d.to_date.as_ref().zip(d.to_hour);
        let target = slot.map(|(date, h)| format!("{date} {}", hh(h)));
        let told = job.last_told.as_ref().filter(|p| p.date == job.date && p.hour == job.hour).map(|p| p.outcome.as_str());
        let refused = change && job.refused.as_ref().is_some_and(|p| p.date == job.date && p.hour == job.hour && p.to_date == d.to_date && p.to_hour == d.to_hour);
        let repeat = !change && d.outcome != "check" && told == Some(d.outcome);
        let route = if refused || repeat { "quiet" } else if change { "change" } else { d.outcome };
        let hold = route == "change" && matches!(told, Some("go" | "watch"));
        let (subject, text, board) = describe(job, &d, target.as_deref());
        if route == "change" {
            changes.push(format!("\n*{}*, {}, {}{}\n{} {} to {}{}\n{}", job.site, job.task, job.crew, if d.safety { " (safety)" } else { "" }, job.date, hh(job.hour), target.as_deref().unwrap_or("on hold, no slot in the forecast"),
                if job.supplier_email.is_empty() { "" } else { ", supplier will be told" }, d.reasons.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n")));
        }
        let supplier_text = if !change || job.supplier_email.is_empty() { String::new() } else {
            let ask = match slot {
                Some((date, h)) => format!("move the delivery for {} from {} to {date}, for a start at {}", job.site, job.date, hh(h)),
                None => format!("hold the delivery for {} on {}. We will call with a new date", job.site, job.date),
            };
            format!("Please {ask}. The weather does not allow the work as planned.")
        };
        let sms = if hold { format!("HOLD: {} at {}, {} {}. {}. Do not start until the office calls.", job.task, job.site, job.date, hh(job.hour), d.reasons[0]) } else { String::new() };
        calls.push(Call { job_id: &job.id, crew: &job.crew, crew_email: &job.crew_email, crew_phone: &job.crew_phone, supplier_email: &job.supplier_email, site: &job.site, task: &job.task, route, outcome: d.outcome,
            date: &job.date, hour: job.hour, to_date: d.to_date, to_hour: d.to_hour, safety: d.safety, hold, reasons: d.reasons, subject, text, board, sms, supplier_text });
    }
    let question = if changes.is_empty() { String::new() } else { format!("{} job(s) cannot run as planned. Approve all of these changes?\n{}", changes.len(), changes.join("\n")) };
    let board = if calls.is_empty() { "Weather calls: every job in the list has already started.".into() } else { format!("Weather calls\n{}", calls.iter().map(|c| format!("- {}", c.board)).collect::<Vec<_>>().join("\n")) };
    Ok(json!({ "calls": calls, "changes": changes.len(), "question": question, "board": board }))
}

// Act

fn mark_told(k: &mut Kit, now: &Value, call: &Value) -> Result<Value> {
    k.sql_write("Mark as told", "UPDATE weather_calls SET told_at = now() WHERE run_at = $1 AND job_id = $2 RETURNING job_id", &[now.clone(), call["jobId"].clone()])
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (now, channel) = (&data["now"], k.setting("OFFICE_CHANNEL", "#site-planning"));
    let calls = out["calls"].as_array().ok_or("no calls")?;
    k.sql_write("Save every call", SAVE_CALLS, &[now.clone(), out["calls"].clone()])?;
    k.slack("Post the board", &channel, text(out, "board"))?;
    for c in calls {
        match text(c, "route") {
            route @ ("go" | "watch") => {
                k.gmail(if route == "go" { "Email go" } else { "Email not confirmed" }, text(c, "crewEmail"), text(c, "subject"), text(c, "text"))?;
                mark_told(k, now, c)?;
            }
            "check" => { k.slack("Ask for a manual call", &channel, &format!(":grey_question: {}", text(c, "text")))?; }
            _ if c["hold"] == true => { // goes out before anyone approves the new time
                let url = format!("https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json", k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID"));
                let body = json!({ "From": k.setting("SMS_FROM", "+15005550006"), "To": c["crewPhone"], "Body": c["sms"] });
                k.send("Text the crew to hold", "POST", &url, Req { body: Some(body), headers: &[("content-type", "application/x-www-form-urlencoded")], auth: Some("basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN"), ..Default::default() })?;
                mark_told(k, now, c)?;
            }
            _ => {}
        }
    }
    if out["changes"] == 0 { return Ok(()); }

    let approved = k.approval("Ask the dispatcher", &channel, text(out, "question"))?;
    k.sql_write("Record the answer", "UPDATE weather_calls SET answer = $2 WHERE run_at = $1 AND route = 'change' RETURNING job_id", &[now.clone(), json!(if approved { "approved" } else { "rejected" })])?;
    if !approved {
        let held = calls.iter().filter(|c| c["hold"] == true).map(|c| format!("{} {}", text(c, "crew"), text(c, "crewPhone"))).collect::<Vec<_>>().join(", ");
        k.slack("Say the plan stands", &channel, &format!("The plan stands. These crews were told to hold, so call them yourself: {}", if held.is_empty() { "none" } else { &held }))?;
        return Ok(());
    }
    let changes: Vec<&Value> = calls.iter().filter(|c| c["route"] == "change").collect();
    let moved = k.sql_write("Move the jobs", MOVE_JOBS, &[json!(changes)])?;
    for c in changes {
        if !moved.as_array().into_iter().flatten().any(|m| m["id"] == c["jobId"]) { continue; } // the job changed after the question was asked
        k.gmail("Email the new plan", text(c, "crewEmail"), text(c, "subject"), text(c, "text"))?;
        if !text(c, "supplierEmail").is_empty() { k.gmail("Email the supplier", text(c, "supplierEmail"), &format!("Delivery change: {}, {}", text(c, "site"), text(c, "date")), text(c, "supplierText"))?; }
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
