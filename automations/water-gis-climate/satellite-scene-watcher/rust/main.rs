//! New low-cloud Sentinel-2 scenes for small areas. See ../README.md.
use adesk::chrono::{DateTime, Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::cmp::Ordering;

const STAC: &str = "https://planetarycomputer.microsoft.com/api/stac/v1";
const STATISTICS: &str = "https://planetarycomputer.microsoft.com/api/data/v1/item/statistics";
const LOG_COLUMNS: [&str; 9] = ["loggedAt", "area", "pass", "sensedAt", "tiles", "status", "cloudPct", "coveragePct", "note"];

#[derive(Deserialize)]
struct Input { now: String, areas: Vec<Area>, tiles: Vec<Tile>, history: Vec<Before>, problems: Vec<Problem>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Area {
    id: String, name: String, west: f64, south: f64, east: f64, north: f64, max_cloud_pct: f64, min_coverage_pct: f64, max_gap_days: f64,
    watch_from: String, channel: String, last_usable: Option<String>, last_reminder: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tile { area_id: String, pass_id: String, item_id: String, sensed_at: String, scene_cloud_pct: f64, total_pixels: f64, classes: Vec<Class> }

#[derive(Deserialize)]
struct Class { code: f64, pixels: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Before { area_id: String, pass_id: String, tiles: String, status: String }

#[derive(Deserialize)]
struct Problem { id: String, problem: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { review_margin_pct: f64, max_unclassified_pct: f64, review_skip_days: f64, remind_days: f64 }

struct Judged<'a> { used: Vec<&'a Tile>, coverage: f64, cloud: Option<f64>, status: String, settled: bool, replaces: bool, note: String }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn default_channel(k: &Kit) -> String { k.setting("SLACK_CHANNEL", "#imagery") }
fn released(status: &str) -> bool { ["ready", "approved"].contains(&status) }

fn days_between(a: &str, b: &str) -> Result<f64> {
    Ok((DateTime::parse_from_rfc3339(a)? - DateTime::parse_from_rfc3339(b)?).num_milliseconds() as f64 / 86_400_000.0)
}

// Collect

fn check_area(a: &Value, areas: &[Value]) -> Option<String> {
    let missing: Vec<&str> = ["west", "south", "east", "north", "maxCloudPct", "minCoveragePct", "maxGapDays"].into_iter().filter(|f| !a[*f].is_number()).collect();
    if !missing.is_empty() { return Some(format!("{} must be a number", missing.join(", "))); }
    let n = |f: &str| a[f].as_f64().unwrap_or(f64::NAN);
    let (wide, high) = (n("east") - n("west"), n("north") - n("south"));
    if !(wide > 0.0 && high > 0.0 && wide <= 1.0 && high <= 1.0) { return Some("the box must run west to east and south to north, at most 1 degree wide and high".into()); }
    let from = text(a, "watchFrom");
    if from.len() != 10 || !from.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }) { return Some("watchFrom must be a date like 2026-09-01".into()); }
    areas.iter().any(|x| x["id"] == a["id"]).then(|| "the id is used twice".into())
}

/// Spacecraft and start time, tile, and time made, from an id such as S2C_MSIL2A_20261019T073931_R092_T36MZE_20261019T111808.
fn parts(id: &str) -> Option<(String, &str, &str)> {
    let p: Vec<&str> = id.split('_').collect();
    match p[..] {
        [craft, "MSIL2A", start, _, tile, made] if craft.starts_with("S2") && start.len() == 15 && tile.len() == 6 && made.len() == 15 => Some((format!("{craft}_{start}"), tile, made)),
        _ => None,
    }
}

type Kept<'a> = Vec<(&'a str, &'a str, Value)>;

/// Tiles of every pass that is new or changed, plus what was logged before.
fn new_tiles(area: &Value, found: &Value, log: &[Value], tiles: &mut Vec<Value>, history: &mut Vec<Value>) -> Result<()> {
    let mut passes: Vec<(String, Kept)> = vec![];
    for f in list(&found["features"], "features")? {
        let id = text(f, "id");
        let Some((pass, tile, made)) = parts(id) else { continue };
        let at = passes.iter().position(|p| p.0 == pass).unwrap_or_else(|| { passes.push((pass.clone(), vec![])); passes.len() - 1 });
        let kept = &mut passes[at].1;
        let sensed = format!("{}Z", text(&f["properties"], "datetime").get(..19).ok_or("bad datetime")?);
        let entry = (tile, made, json!({ "areaId": area["id"], "passId": pass, "itemId": id, "sensedAt": sensed, "sceneCloudPct": f["properties"]["eo:cloud_cover"] }));
        // The same tile appears again after reprocessing. Keep the version that was made last.
        match kept.iter_mut().find(|t| t.0 == tile) {
            Some(old) => if old.1 < made { *old = entry },
            None => kept.push(entry),
        }
    }
    for (pass, kept) in passes {
        let mut own: Vec<Value> = kept.into_iter().map(|t| t.2).collect();
        own.sort_by(|a, b| text(a, "itemId").cmp(text(b, "itemId")));
        let ids = own.iter().map(|t| text(t, "itemId")).collect::<Vec<_>>().join(" ");
        let before = log.iter().rfind(|r| r["area"] == area["id"] && r["pass"] == *pass); // the newest row wins
        if before.is_some_and(|b| b["tiles"] == *ids) { continue; }
        tiles.extend(own);
        if let Some(b) = before { history.push(json!({ "areaId": area["id"], "passId": pass, "tiles": b["tiles"], "status": b["status"] })); }
    }
    Ok(())
}

fn search(collection: &str, bbox: &Value, range: &str, limit: u32) -> Value {
    json!({ "collections": [collection], "bbox": bbox, "datetime": range, "limit": limit, "sortby": [{ "field": "datetime", "direction": "desc" }] })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let id = sheet(k);
    let table = k.sheet_rows("Read watch areas", &id, "Areas")?;
    let log = k.sheet_rows("Read pass log", &id, "Passes")?;
    let (log, now, fallback) = (list(&log, "Passes")?, k.now(), default_channel(k));
    let lookback = k.setting_json("LOOKBACK_DAYS", json!(12))?.as_u64().ok_or("LOOKBACK_DAYS is not a whole number")?;
    let start = NaiveDate::parse_from_str(now.get(..10).ok_or("no date")?, "%Y-%m-%d")? - Days::new(lookback);
    let (mut areas, mut problems) = (vec![], vec![]);
    for a in list(&table, "Areas")? {
        if let Some(problem) = check_area(a, &areas) {
            problems.push(json!({ "id": a["id"].as_str().map(String::from).unwrap_or_else(|| a["id"].to_string()), "problem": problem }));
            continue;
        }
        let mut area = json!({});
        for f in ["id", "name", "west", "south", "east", "north", "maxCloudPct", "minCoveragePct", "maxGapDays", "watchFrom"] { area[f] = a[f].clone(); }
        area["channel"] = json!(if text(a, "channel").is_empty() { &fallback } else { text(a, "channel") });
        areas.push(area);
    }
    if areas.is_empty() {
        let why = problems.iter().map(|p| format!("{}: {}", text(p, "id"), text(p, "problem"))).collect::<Vec<_>>().join("; ");
        let why = if why.is_empty() { "The Areas tab is empty.".to_string() } else { why };
        k.slack("Report empty area table", &fallback, &format!(":warning: No satellite scenes are being watched. {why}"))?;
        k.stop("No valid area");
    }

    let (mut tiles, mut history) = (vec![], vec![]);
    let range = format!("{start}T00:00:00Z/{}Z", &now[..19]);
    for (i, a) in areas.iter().enumerate() {
        let body = search("sentinel-2-l2a", &json!([a["west"], a["south"], a["east"], a["north"]]), &range, 100);
        let found = k.fetch("Search scenes", "POST", &format!("{STAC}/search"), Req { body: Some(body), item: Some(i), ..Default::default() })?;
        if found["links"].as_array().is_some_and(|l| l.iter().any(|l| l["rel"] == "next")) {
            problems.push(json!({ "id": a["id"], "problem": "the search found more than 100 tiles, so older ones were left out" }));
        }
        new_tiles(a, &found, log, &mut tiles, &mut history)?;
    }
    for (i, t) in tiles.iter_mut().enumerate() {
        let a = areas.iter().find(|a| a["id"] == t["areaId"]).ok_or("no area")?;
        let (w, s, e, n) = (&a["west"], &a["south"], &a["east"], &a["north"]);
        let body = json!({ "type": "Feature", "properties": {}, "geometry": { "type": "Polygon", "coordinates": [[[w, s], [e, s], [e, n], [w, n], [w, s]]] } });
        let query = [("collection", "sentinel-2-l2a"), ("item", text(t, "itemId")), ("assets", "SCL"), ("asset_as_band", "true"), ("categorical", "true"), ("max_size", "1024")];
        let answer = k.fetch("Count pixel classes", "POST", STATISTICS, Req { query: &query, body: Some(body), item: Some(i), ..Default::default() })?;
        let c = &answer["properties"]["statistics"]["SCL"];
        let (counts, codes) = (list(&c["histogram"][0], "histogram counts")?, list(&c["histogram"][1], "histogram classes")?);
        t["totalPixels"] = json!(c["valid_pixels"].as_f64().ok_or("no valid_pixels")? + c["masked_pixels"].as_f64().ok_or("no masked_pixels")?);
        t["classes"] = codes.iter().zip(counts).map(|(code, n)| json!({ "code": code, "pixels": n })).collect();
    }
    for a in &mut areas {
        let newest = |test: &dyn Fn(&str) -> bool, field: &str| log.iter().filter(|r| r["area"] == a["id"] && test(text(r, "status"))).map(|r| text(r, field)).max();
        let (usable, reminder) = (newest(&released, "sensedAt"), newest(&|s| s == "overdue", "loggedAt"));
        a["lastUsable"] = json!(usable);
        a["lastReminder"] = json!(reminder);
    }
    Ok(json!({ "now": now, "areas": areas, "tiles": tiles, "history": history, "problems": problems, "settings": {
        "reviewMarginPct": k.setting_json("REVIEW_MARGIN_PCT", json!(15))?, "maxUnclassifiedPct": k.setting_json("MAX_UNCLASSIFIED_PCT", json!(30))?,
        "reviewSkipDays": k.setting_json("REVIEW_SKIP_DAYS", json!(5))?, "remindDays": k.setting_json("REMIND_DAYS", json!(7))? } }))
}

// Decide

impl Tile {
    fn count(&self, test: impl Fn(u32) -> bool) -> f64 { self.classes.iter().filter(|c| test(c.code as u32)).map(|c| c.pixels).sum() }
    /// Pixels with a real observation: not "no data" and not defective.
    fn seen(&self) -> f64 { self.count(|c| c > 1) }
    /// Cloud shadow, medium cloud, high cloud and cirrus.
    fn cloud(&self) -> f64 { self.count(|c| [3, 8, 9, 10].contains(&c)) }
    fn coverage(&self) -> f64 { if self.total_pixels > 0.0 { self.seen() / self.total_pixels * 100.0 } else { 0.0 } }
}

/// The item id without the time it was made: the same tile and moment, whatever the processing version.
fn place(id: &str) -> &str { id.rsplit_once('_').map_or(id, |p| p.0) }

fn judge<'a>(area: &Area, tiles: &[&'a Tile], before: Option<&Before>, settings: &Settings) -> Judged<'a> {
    // One tile is preferred. Neighbouring tiles overlap, so their summed coverage is an upper limit.
    let mut ordered = tiles.to_vec();
    ordered.sort_by(|a, b| b.coverage().partial_cmp(&a.coverage()).unwrap_or(Ordering::Equal).then(a.cloud().total_cmp(&b.cloud())).then(a.item_id.cmp(&b.item_id)));
    let used: Vec<&Tile> = if round(ordered[0].coverage(), 1) >= area.min_coverage_pct { vec![ordered[0]] } else { ordered.into_iter().filter(|t| t.seen() > 0.0).collect() };
    let seen: f64 = used.iter().map(|t| t.seen()).sum();
    let share = |n: f64| (seen > 0.0).then(|| round(n / seen * 100.0, 1));
    let cloud = share(used.iter().map(|t| t.cloud()).sum());
    let unclassified = share(used.iter().map(|t| t.count(|c| c == 7)).sum());
    let coverage = round(used.iter().map(|t| t.coverage()).sum::<f64>().min(100.0), 1);

    let (limit, least) = (area.max_cloud_pct, area.min_coverage_pct);
    let (c, u) = (cloud.unwrap_or(0.0), unclassified.unwrap_or(0.0));
    let (mut status, mut note) = if coverage < least { ("partial", format!("covers {coverage}% of the area, {least}% is needed")) }
        else if c > limit + settings.review_margin_pct { ("cloudy", format!("cloud or shadow over {c}% of the area")) }
        else if c > limit { ("review", format!("cloud or shadow over {c}% of the area, the limit is {limit}%")) }
        else if u > settings.max_unclassified_pct { ("review", format!("{u}% of the area is unclassified, which often hides thin cloud")) }
        else { ("ready", String::new()) };

    let mut replaces = false;
    if let Some(b) = before {
        let remade = used.iter().any(|t| b.tiles.split(' ').any(|o| o != t.item_id && place(o) == place(&t.item_id)));
        if (released(&b.status) || (b.status == "declined" && status == "review")) && !remade {
            return Judged { used, coverage, cloud, status: b.status.clone(), settled: true, replaces, note: "a neighbouring tile arrived, nothing changes".into() };
        }
        if released(&b.status) {
            replaces = true;
            if status == "ready" { note = "replaces an earlier version of the same pass".into(); }
            else { (status, note) = ("review", format!("a released pass was reprocessed and no longer passes: {note}")); }
        }
    }
    Judged { used, coverage, cloud, status: status.into(), settled: false, replaces, note }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, areas, tiles, history, problems, settings } = serde_json::from_value(data)?;
    let (mut ready, mut review, mut overdue, mut rows) = (vec![], vec![], vec![], vec![]);
    for area in &areas {
        let bbox = json!([area.west, area.south, area.east, area.north]);
        let mut groups: Vec<(&str, Vec<&Tile>)> = vec![];
        for t in tiles.iter().filter(|t| t.area_id == area.id) {
            match groups.iter_mut().find(|g| g.0 == t.pass_id) { Some(g) => g.1.push(t), None => groups.push((&t.pass_id, vec![t])) }
        }
        let mut passes: Vec<(&str, &str, Vec<&Tile>, Judged)> = groups.into_iter().map(|(name, own)| {
            let before = history.iter().find(|h| h.area_id == area.id && h.pass_id == name);
            let judged = judge(area, &own, before, &settings);
            (name, own[0].sensed_at.as_str(), own, judged)
        }).collect();
        passes.sort_by_key(|p| p.1);

        let mut usable: Vec<&str> = passes.iter().filter(|p| p.3.status == "ready").map(|p| p.1).collect();
        usable.extend(area.last_usable.as_deref());
        for (name, sensed, own, p) in &mut passes {
            if p.status == "review" && !p.replaces {
                // A clear image from nearly the same day makes the question pointless.
                let mut near = None;
                for u in &usable { if days_between(u, sensed)?.abs() <= settings.review_skip_days { near = near.max(Some(*u)); } }
                if let Some(u) = near { p.status = "skipped".into(); p.note += &format!("; the clear pass of {} is close enough", &u[..10]); }
            }
            let ids = own.iter().map(|t| t.item_id.as_str()).collect::<Vec<_>>().join(" ");
            rows.push(json!({ "area": area.id, "pass": name, "sensedAt": sensed, "tiles": ids, "status": p.status, "cloudPct": p.cloud, "coveragePct": p.coverage, "note": p.note }));
            if p.settled || !["ready", "review"].contains(&p.status.as_str()) { continue; }
            let mut items: Vec<&str> = p.used.iter().map(|t| t.item_id.as_str()).collect();
            items.sort();
            let scene = round(p.used.iter().map(|t| t.scene_cloud_pct).fold(f64::INFINITY, f64::min), 1);
            let mosaic = if items.len() > 1 { format!(", as a mosaic of {} tiles", items.len()) } else { String::new() };
            let extra = if p.status == "ready" && !p.note.is_empty() { format!(" It {}.", p.note) } else { String::new() };
            let text = format!("{}: Sentinel-2 pass of {} UTC has {}% cloud over the area ({scene}% over the whole scene) and covers {}% of it{mosaic}.{extra}",
                area.name, sensed[..16].replace('T', " "), p.cloud.unwrap_or(0.0), p.coverage);
            let entry = json!({ "channel": area.channel, "note": p.note, "text": text, "job": {
                "key": format!("{}/{}", area.id, items.join("+")), "area": area.id, "bbox": bbox, "sensedAt": sensed, "cloudPct": p.cloud, "coveragePct": p.coverage, "replaces": p.replaces,
                "items": items.iter().map(|i| format!("{STAC}/collections/sentinel-2-l2a/items/{i}")).collect::<Vec<_>>() } });
            if p.status == "ready" { ready.push(entry) } else { review.push(entry) }
        }

        if passes.iter().any(|p| p.3.status == "review") { continue; } // the answer may close the gap
        let since = usable.iter().max().map_or_else(|| format!("{}T00:00:00Z", area.watch_from), |u| u.to_string());
        let gap = days_between(&now, &since)?.floor();
        let reminded = match &area.last_reminder { Some(r) => days_between(&now, r)? < settings.remind_days, None => false };
        if gap > area.max_gap_days && !reminded {
            overdue.push(json!({ "channel": area.channel, "bbox": bbox, "since": since, "until": format!("{}Z", &now[..19]), "gapDays": gap,
                "text": format!(":hourglass: {} has had no usable optical image for {gap} days (limit {}).", area.name, area.max_gap_days) }));
            rows.push(json!({ "area": area.id, "pass": "", "sensedAt": "", "tiles": "", "status": "overdue", "cloudPct": null, "coveragePct": null, "note": format!("no usable image for {gap} days") }));
        }
    }
    let mut lines = vec![];
    for r in &review {
        let urls: Vec<&str> = list(&r["job"]["items"], "items")?.iter().filter_map(Value::as_str).collect();
        lines.push(format!("- {} Doubt: {}. {}", text(r, "text"), text(r, "note"), urls.join(" ")));
    }
    let faults = problems.iter().map(|p| format!("{}: {}", p.id, p.problem)).collect::<Vec<_>>().join("; ");
    Ok(json!({ "ready": ready, "review": review, "overdue": overdue, "rows": rows,
        "reviewText": if lines.is_empty() { String::new() } else { format!("{} satellite pass(es) need a look before use:\n{}\n\nUse all of them?", lines.len(), lines.join("\n")) },
        "problemText": if faults.is_empty() { faults } else { format!(":warning: Satellite watch: {faults}") } }))
}

// Act

fn start_job(k: &mut Kit, step: &str, job: &Value) -> Result<()> {
    let url = k.setting("PROCESSING_URL", "https://gis.example.com/jobs/sentinel2");
    k.send(step, "POST", &url, Req { body: Some(job.clone()), auth: Some("bearer:PROCESSING_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let fallback = default_channel(k);
    // Asked first: a live run stops here until somebody decides, so nothing is sent twice.
    let review = list(&out["review"], "review")?;
    let approved = !review.is_empty() && k.approval("Ask analyst", &fallback, text(out, "reviewText"))?;
    for p in list(&out["ready"], "ready")? {
        start_job(k, "Start processing", &p["job"])?;
        k.slack("Tell area owner", text(p, "channel"), text(p, "text"))?;
    }
    for (i, a) in list(&out["overdue"], "overdue")?.iter().enumerate() {
        let body = search("sentinel-1-grd", &a["bbox"], &format!("{}/{}", text(a, "since"), text(a, "until")), 1);
        let found = k.fetch("Find radar passes", "POST", &format!("{STAC}/search"), Req { body: Some(body), item: Some(i), ..Default::default() })?;
        let offer = match list(&found["features"], "features")?.first() {
            Some(r) => format!("The newest radar pass is {}, from {}.", text(r, "id"), text(&r["properties"], "datetime").get(..10).ok_or("bad datetime")?),
            None => "No radar pass was found for this period either.".into(),
        };
        k.slack("Warn about gap", text(a, "channel"), &format!("{} {offer}", text(a, "text")))?;
    }
    if !text(out, "problemText").is_empty() { k.slack("Report input problems", &fallback, text(out, "problemText"))?; }
    if approved {
        for p in review {
            start_job(k, "Start approved passes", &p["job"])?;
            k.slack("Announce approved pass", text(p, "channel"), &format!("{} An analyst approved it.", text(p, "text")))?;
        }
    }
    let mut rows = list(&out["rows"], "rows")?.clone();
    for r in &mut rows {
        r["loggedAt"] = input["now"].clone();
        if r["status"] == "review" { r["status"] = json!(if approved { "approved" } else { "declined" }); }
    }
    let id = sheet(k);
    k.sheet_append("Append pass log", &id, "Passes", &LOG_COLUMNS, &rows)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
