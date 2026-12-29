//! Quality check of delivered rasters from gdalinfo reports. See ../README.md.
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::BTreeSet;

const FILL_VALUES: [f64; 8] = [-9999.0, -99999.0, -999999.0, -32768.0, -32767.0, 32767.0, 65535.0, 1e20]; // values that software commonly writes for "no data"
const REGISTER: [&str; 9] = ["project", "deliveryId", "revision", "product", "file", "sha256", "result", "notes", "checkedAt"];
const READ_ORDER: &str = "SELECT product, file_prefix, epsg, pixel_size::float8 AS pixel_size, origin_x::float8 AS origin_x, origin_y::float8 AS origin_y, nodata, data_type, bands, unit, min_value::float8 AS min_value, max_value::float8 AS max_value,
    min_valid_pct::float8 AS min_valid_pct, min_coverage_pct::float8 AS min_coverage_pct, aoi, resampling, compression, supplier_email FROM raster_products WHERE project = $1 ORDER BY product";
const READ_HISTORY: &str = "SELECT revision, status, files FROM raster_deliveries WHERE project = $1 AND delivery_id = $2 ORDER BY revision";
const SAVE_RESULT: &str = "INSERT INTO raster_deliveries (project, delivery_id, revision, status, checked_at, files, findings) VALUES ($1, $2, $3::int, $4, $5::timestamptz, $6::jsonb, $7::jsonb)
    ON CONFLICT (project, delivery_id, revision) DO NOTHING RETURNING revision";

#[derive(Deserialize)]
struct Input { delivery: Delivery, products: Vec<Product>, crs: Vec<Crs>, history: History, settings: Limits }

#[derive(Deserialize)]
struct Delivery { id: String, project: String, revision: i64, files: Vec<Raster> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raster { name: String, sha256: String, width: f64, height: f64, has_crs: bool, epsg: Option<i64>, geo: Option<[f64; 6]>, center: Option<[f64; 2]>, pixel_is: String, compression: Option<String>, overviews: bool, bands: Vec<Band> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Band { #[serde(rename = "type")] kind: String, nodata: Option<NoData>, min: Option<f64>, max: Option<f64>, valid_pct: Option<f64>, unit: String, scale: f64, offset: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Product { product: String, file_prefix: String, epsg: i64, pixel_size: f64, origin_x: f64, origin_y: f64, nodata: NoData, data_type: String, bands: usize, unit: String,
    min_value: f64, max_value: f64, min_valid_pct: f64, min_coverage_pct: f64, aoi: Rect, resampling: String, compression: String }

#[derive(Deserialize)]
struct Crs { epsg: i64, bbox: Rect }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History { returns: i64, faulty_hashes: Vec<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits { crs_margin_deg: f64, max_drift_pixels: f64, max_grid_offset_pixels: f64, overview_pixels: f64, max_overlap_pct: f64, max_returns: i64 }

/// [west, south, east, north]
type Rect = [f64; 4];

/// A number, or the text "NaN", which JSON cannot hold as a number.
#[derive(Deserialize)]
#[serde(untagged)]
enum NoData { Number(f64), Text(String) }

impl NoData {
    fn show(&self) -> String { match self { Self::Number(n) => show(*n), Self::Text(t) => t.clone() } }
    fn for_command(&self) -> String { match self { Self::Number(n) if huge(*n) => "VALUE".into(), Self::Number(n) => n.to_string(), Self::Text(t) => t.clone() } }
    fn same(&self, other: &Self) -> bool { match (self, other) { (Self::Number(a), Self::Number(b)) => near(*a, *b), (Self::Text(a), Self::Text(b)) => a == b, _ => false } }
}

// Collect

fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or("") }
fn plain(v: &Value) -> bool { v.as_str().is_some_and(|s| (1..=200).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))) }

/// File names and IDs end up in messages, so only plain characters pass.
fn check_request(d: &Value) -> Vec<String> {
    let mut problems: Vec<String> = vec![];
    if !plain(&d["deliveryId"]) { problems.push("deliveryId is missing or has unusual characters".into()); }
    if !plain(&d["project"]) { problems.push("project is missing or has unusual characters".into()); }
    if d["revision"].as_i64().is_none_or(|r| r < 1) { problems.push("revision must be a whole number from 1".into()); }
    if list(&d["files"]).is_empty() { problems.push("the delivery lists no files".into()); }
    for (i, f) in list(&d["files"]).iter().enumerate() {
        let (name, hash) = (text(f, "name"), text(f, "sha256"));
        if !plain(&f["name"]) { problems.push(format!("file {} has no name or unusual characters in it", i + 1)); }
        else if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) { problems.push(format!("{name} has no SHA-256 checksum")); }
        else if !f["gdalinfo"]["size"].is_array() || !f["gdalinfo"]["bands"].is_array() { problems.push(format!("{name} has no gdalinfo report")); }
    }
    problems.truncate(10);
    problems
}

/// The order and GDAL both may write no-data as text, for example "NaN".
fn nodata(v: &Value) -> Value {
    match v {
        Value::Number(_) => v.clone(),
        Value::String(s) if !s.is_empty() => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map_or(json!("NaN"), |n| json!(n)),
        _ => Value::Null,
    }
}
fn stat(exact: &Value, rounded: &Value) -> Value { let v = nodata(if exact.is_null() { rounded } else { exact }); if v.is_number() { v } else { Value::Null } }
fn or(v: &Value, other: Value) -> Value { if v.is_null() { other } else { v.clone() } }

fn describe(f: &Value) -> Value {
    let g = &f["gdalinfo"];
    let ring: Vec<&Value> = list(&g["wgs84Extent"]["coordinates"][0]).iter().take(4).collect();
    let mean = |n: usize| ring.iter().fold(0.0, |s, c| s + c[n].as_f64().unwrap_or(0.0)) / ring.len() as f64;
    let bands: Vec<Value> = list(&g["bands"]).iter().map(|b| {
        let stats = &b["metadata"][""]; // exact, where minimum and maximum are rounded to 3 decimals
        json!({ "type": b["type"], "nodata": nodata(&b["noDataValue"]), "min": stat(&stats["STATISTICS_MINIMUM"], &b["minimum"]), "max": stat(&stats["STATISTICS_MAXIMUM"], &b["maximum"]),
            "validPct": stat(&stats["STATISTICS_VALID_PERCENT"], &Value::Null), "unit": or(&b["unit"], json!("")), "scale": or(&b["scale"], json!(1)), "offset": or(&b["offset"], json!(0)) })
    }).collect();
    json!({ "name": f["name"], "sha256": f["sha256"], "width": g["size"][0], "height": g["size"][1], "hasCrs": !text(&g["coordinateSystem"], "wkt").is_empty(), "epsg": g["stac"]["proj:epsg"], "geo": g["geoTransform"],
        "center": if ring.is_empty() { Value::Null } else { json!([mean(0), mean(1)]) }, "pixelIs": text(&g["metadata"][""], "AREA_OR_POINT"), "compression": g["metadata"]["IMAGE_STRUCTURE"]["COMPRESSION"],
        "overviews": !list(&g["bands"][0]["overviews"]).is_empty(), "bands": bands })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, channel, d) = (k.now(), k.setting("SLACK_CHANNEL", "#gis-deliveries"), k.event("Delivery arrives")?);
    let problems = check_request(&d);
    if !problems.is_empty() {
        k.slack("Report bad request", &channel, &format!(":warning: A raster delivery could not be read:\n- {}", problems.join("\n- ")))?;
        k.stop("The request could not be read");
    }
    let (project, delivery, revision) = (text(&d, "project"), text(&d, "deliveryId"), &d["revision"]);
    let order = k.sql_rows("Read the order", READ_ORDER, &[json!(project)])?;
    let earlier = k.sql_rows("Read earlier revisions", READ_HISTORY, &[json!(project), json!(delivery)])?;
    if let Some(same) = list(&earlier).iter().find(|r| r["revision"] == *revision) {
        k.slack("Say it was checked", &channel, &format!("{project} delivery {delivery}, revision {revision} was checked before. Result: {}. Send changed files as a new revision.", text(same, "status")))?;
        k.stop("This revision was checked before");
    }
    if list(&order).is_empty() {
        k.slack("Ask for an order", &channel, &format!(":warning: {project} delivery {delivery} arrived, but the project has no products in raster_products. Add them and send the delivery again."))?;
        k.stop("The project has no order");
    }

    let files: Vec<Value> = list(&d["files"]).iter().map(describe).collect();
    let codes: BTreeSet<i64> = list(&order).iter().chain(&files).filter_map(|x| x["epsg"].as_i64()).filter(|c| *c != 0).collect();
    let mut crs = vec![];
    for (i, epsg) in codes.iter().enumerate() {
        // An unknown code only loses the check of the area of use.
        let Ok(found) = k.fetch("Fetch CRS definition", "GET", &format!("https://spatialreference.org/ref/epsg/{epsg}/projjson.json"), Req { item: Some(i), ..Default::default() }) else { continue };
        let b = &found["bbox"];
        if b.is_object() { crs.push(json!({ "epsg": epsg, "bbox": [b["west_longitude"], b["south_latitude"], b["east_longitude"], b["north_latitude"]] })); }
    }
    let products: Vec<Value> = list(&order).iter().map(|p| json!({ "product": p["product"], "filePrefix": p["file_prefix"], "epsg": p["epsg"], "pixelSize": p["pixel_size"], "originX": p["origin_x"], "originY": p["origin_y"], "nodata": nodata(&p["nodata"]),
        "dataType": p["data_type"], "bands": p["bands"], "unit": text(p, "unit"), "minValue": p["min_value"], "maxValue": p["max_value"], "minValidPct": p["min_valid_pct"], "minCoveragePct": p["min_coverage_pct"], "aoi": p["aoi"],
        "resampling": p["resampling"], "compression": text(p, "compression") })).collect();
    let returned: Vec<&Value> = list(&earlier).iter().filter(|r| r["status"] == "returned").collect();
    let faulty: Vec<&Value> = returned.iter().flat_map(|r| list(&r["files"])).filter(|f| f["faulty"] == true).map(|f| &f["sha256"]).collect();
    // The supplier address comes from the order, never from the request.
    Ok(json!({ "now": now, "delivery": { "id": delivery, "project": project, "revision": revision, "supplier": order[0]["supplier_email"], "files": files }, "products": products, "crs": crs,
        "history": { "returns": returned.len(), "faultyHashes": faulty },
        "settings": k.setting_json("LIMITS", json!({ "crsMarginDeg": 1, "maxDriftPixels": 0.1, "maxGridOffsetPixels": 0.01, "overviewPixels": 2048, "maxOverlapPct": 0.1, "maxReturns": 2 }))? }))
}

// Decide: one file

fn near(a: f64, b: f64) -> bool { a == b || (a - b).abs() <= 1e-6 * a.abs().max(b.abs()) }
fn huge(v: f64) -> bool { v.abs() > 1e15 }
fn show(v: f64) -> String { if huge(v) { if v < 0.0 { "the lowest float value" } else { "the highest float value" }.into() } else { (round(v, 4) + 0.0).to_string() } }
fn looks_empty(v: f64) -> bool { v.abs() > 1e37 || FILL_VALUES.iter().any(|f| near(*f, v)) }
fn off_grid(v: f64, origin: f64, pixel: f64) -> f64 { let n = (v - origin) / pixel; (n - (n + 0.5).floor()).abs() }
fn unit_of(u: &str) -> String {
    let u = u.to_lowercase();
    match u.as_str() { "metre" | "meter" | "metres" | "meters" => "m".into(), "foot" | "feet" => "ft".into(), _ => u }
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Severity { Critical, Major, Minor }
use Severity::{Critical, Major, Minor};
impl Severity { fn name(self) -> &'static str { match self { Critical => "critical", Major => "major", Minor => "minor" } } }

struct Finding { product: String, file: String, code: &'static str, severity: Severity, text: String, fix: String }

/// Collects the findings of one file.
struct Notes<'a> { product: &'a str, file: &'a str, found: Vec<Finding> }
impl Notes<'_> {
    fn add(&mut self, code: &'static str, severity: Severity, text: impl Into<String>, fix: impl Into<String>) {
        self.found.push(Finding { product: self.product.into(), file: self.file.into(), code, severity, text: text.into(), fix: fix.into() });
    }
}

/// The geotransform, if the file can be compared with the project grid.
fn check_place(file: &Raster, p: &Product, crs: &[Crs], cfg: &Limits, notes: &mut Notes, warp: &str) -> Option<[f64; 6]> {
    let mut placed = file.geo;
    match file.geo {
        None => notes.add("georeference", Critical, "has no georeference", ""),
        Some(g) if g[2] != 0.0 || g[4] != 0.0 => { placed = None; notes.add("rotated", Critical, "is rotated, so it does not fit a north-up grid", warp); }
        _ => {}
    }
    match file.epsg {
        _ if !file.has_crs => { placed = None; notes.add("crs", Critical, "has no coordinate reference system", format!("gdal_edit.py -a_srs EPSG:{} FILE, only if the coordinates are already in that system", p.epsg)); }
        None => notes.add("crs-code", Major, format!("has a coordinate reference system without an EPSG code, and the order asks for EPSG:{}", p.epsg), "State the EPSG code, or confirm the datum and projection"),
        Some(e) if e != p.epsg => { placed = None; notes.add("crs", Critical, format!("is in EPSG:{e}, and the order asks for EPSG:{}", p.epsg), warp); }
        _ => {}
    }
    if let (Some(area), Some([lon, lat])) = (crs.iter().find(|c| Some(c.epsg) == file.epsg), file.center) {
        let ([w, s, e, n], t) = (area.bbox, cfg.crs_margin_deg);
        let (after_west, before_east) = (lon >= w - t, lon <= e + t);
        let in_lon = if w <= e { after_west && before_east } else { after_west || before_east };
        if !in_lon || lat < s - t || lat > n + t {
            placed = None;
            notes.add("crs-place", Critical, format!("lies at {}, {} (latitude, longitude), outside the area where EPSG:{} is used, so its label is probably wrong", round(lat, 2), round(lon, 2), area.epsg), "Find the true system of the coordinates, then set it with gdal_edit.py -a_srs");
        }
    }
    placed
}

fn check_band(b: &Band, band: &str, p: &Product, notes: &mut Notes) {
    let (want, fill) = (p.nodata.show(), p.nodata.for_command());
    if b.kind != p.data_type { notes.add("data-type", Major, format!("stores {band} as {}, and the order asks for {}", b.kind, p.data_type), format!("gdal_translate -ot {} INPUT OUTPUT, from the original data if precision was lost", p.data_type)); }
    match &b.nodata {
        None => notes.add("nodata", Major, format!("declares no no-data value in {band}, and the order asks for {want}"), format!("gdal_edit.py -a_nodata {fill} FILE, after checking which value marks the gaps")),
        Some(n) if !n.same(&p.nodata) => notes.add("nodata", Major, format!("declares {} as no-data in {band}, and the order asks for {want}", n.show()), format!("gdalwarp -dstnodata {fill} INPUT OUTPUT")),
        _ => {}
    }
    if !b.unit.is_empty() && !p.unit.is_empty() && unit_of(&b.unit) != unit_of(&p.unit) { notes.add("unit", Critical, format!("gives {band} in {}, and the order asks for {}", b.unit, p.unit), "Convert the values, then set the unit with gdal_edit.py -units"); }
    let (Some(min), Some(max)) = (b.min, b.max) else { return notes.add("statistics", Major, format!("has no statistics for {band}, so its values were not checked"), "Send the output of gdalinfo -json -stats") };
    // Statistics are of the stored numbers. The order gives real values, so scale and offset come in between.
    let real = |raw: f64| (raw * b.scale + b.offset, raw);
    let (mut low, mut high) = (real(min), real(max));
    if high.0 < low.0 { (low, high) = (high, low); }
    let bad = if low.0 < p.min_value { Some(low.1) } else if high.0 > p.max_value { Some(high.1) } else { None };
    match bad {
        Some(raw) if looks_empty(raw) => notes.add("nodata-leak", Critical, format!("uses {} as a real value in {band}, which looks like undeclared no-data", show(raw)), "Declare that value with gdal_edit.py -a_nodata, then convert it with gdalwarp -dstnodata"),
        Some(_) => notes.add("range", Critical, format!("has values from {} to {} in {band}, outside {} to {}", show(low.0), show(high.0), p.min_value, p.max_value), "Check units, scale factors and outliers"),
        None if min == max => notes.add("flat", Major, format!("has the single value {} in all of {band}", show(low.0)), ""),
        None => {}
    }
    if let Some(valid) = b.valid_pct.filter(|v| *v < p.min_valid_pct) { notes.add("gaps", Major, format!("has data in {}% of {band}, and the order asks for {}%", show(valid), p.min_valid_pct), ""); }
}

/// Bounds of the file if it is in the right place. Otherwise it gets no grid checks, because those would only repeat the same fault.
fn check_file(file: &Raster, p: &Product, crs: &[Crs], cfg: &Limits, notes: &mut Notes) -> Option<Rect> {
    let size = p.pixel_size;
    // -tap snaps to multiples of the pixel size, so it only fits a grid that runs through zero.
    let snap = if off_grid(p.origin_x, 0.0, size).max(off_grid(p.origin_y, 0.0, size)) < 1e-6 { "-tap" } else { "-te XMIN YMIN XMAX YMAX" };
    let warp = format!("gdalwarp -t_srs EPSG:{} -tr {size} {size} {snap} -r {} INPUT OUTPUT", p.epsg, p.resampling);
    let on_grid = format!("Export again on the project grid, or resample with {warp}");
    let placed = check_place(file, p, crs, cfg, notes, &warp);
    if let Some(g) = placed {
        let (dx, dy) = (g[1].abs(), g[5].abs());
        let (east, north) = (off_grid(g[0], p.origin_x, size), off_grid(g[3], p.origin_y, size));
        if ((dx - size).abs() * file.width).max((dy - size).abs() * file.height) / size > cfg.max_drift_pixels { notes.add("pixel-size", Major, format!("has pixels of {dx} by {dy}, and the order asks for {size}"), on_grid); }
        else if east.max(north) > cfg.max_grid_offset_pixels { notes.add("grid", Major, format!("is off the project grid by {} pixels east-west and {} north-south", round(east, 2), round(north, 2)), on_grid); }
        if g[5] > 0.0 { notes.add("flipped", Major, "is stored from south to north, which many tools misread", "gdalwarp INPUT OUTPUT writes it north-up"); }
    }
    if file.pixel_is == "Point" { notes.add("point", Minor, "is marked PixelIsPoint, so check that nothing shifted it by half a pixel", "gdal_edit.py -mo AREA_OR_POINT=Area FILE, if the values describe areas"); }
    if file.bands.len() != p.bands { notes.add("bands", Major, format!("has {} band(s), and the order asks for {}", file.bands.len(), p.bands), ""); }
    for (i, b) in file.bands.iter().enumerate() { check_band(b, &format!("band {}", i + 1), p, notes); }
    if !p.compression.is_empty() && file.compression.as_ref() != Some(&p.compression) {
        notes.add("compression", Minor, format!("uses {} compression, and the order asks for {}", file.compression.as_deref().unwrap_or("no"), p.compression), format!("gdal_translate -co COMPRESS={} INPUT OUTPUT", p.compression));
    }
    if file.width.max(file.height) > cfg.overview_pixels && !file.overviews { notes.add("overviews", Minor, "has no overviews, so it opens slowly", "gdaladdo FILE"); }
    placed.map(|g| { let (x2, y2) = (g[0] + g[1] * file.width, g[3] + g[5] * file.height); [g[0].min(x2), g[3].min(y2), g[0].max(x2), g[3].max(y2)] })
}

// Decide: the delivery

/// Exact area covered by a set of rectangles: cut the plane at every edge and test each cell.
fn covered_area(rects: &[Rect]) -> f64 {
    let cuts = |a: usize, b: usize| { let mut v: Vec<f64> = rects.iter().flat_map(|r| [r[a], r[b]]).collect(); v.sort_by(f64::total_cmp); v.dedup(); v };
    let (xs, ys) = (cuts(0, 2), cuts(1, 3));
    let mut area = 0.0;
    for x in xs.windows(2) {
        let column: Vec<&Rect> = rects.iter().filter(|r| r[0] <= x[0] && r[2] >= x[1]).collect();
        for y in ys.windows(2) { if column.iter().any(|r| r[1] <= y[0] && r[3] >= y[1]) { area += (x[1] - x[0]) * (y[1] - y[0]); } }
    }
    area
}

fn check_coverage(p: &Product, bounds: &[Rect], cfg: &Limits, notes: &mut Notes) -> f64 {
    let (size, a) = (|r: &Rect| (r[2] - r[0]) * (r[3] - r[1]), &p.aoi);
    let inside: Vec<Rect> = bounds.iter().map(|b| [b[0].max(a[0]), b[1].max(a[1]), b[2].min(a[2]), b[3].min(a[3])]).filter(|r| r[2] > r[0] && r[3] > r[1]).collect();
    let covered = covered_area(&inside);
    let share = round(covered / size(a) * 100.0, 2);
    let overlap = round((inside.iter().fold(0.0, |s, r| s + size(r)) - covered) / size(a) * 100.0, 2);
    if share < p.min_coverage_pct { notes.add("coverage", Critical, format!("covers {share}% of the project area, and the order asks for {}%", p.min_coverage_pct), "Send the missing tiles, or agree a smaller area"); }
    if overlap > cfg.max_overlap_pct { notes.add("overlap", Major, format!("has tiles that overlap on {overlap}% of the project area"), "Cut the tiles to the tile scheme"); }
    share
}

/// One line per kind of fault, so that 400 tiles with the same mistake do not make 400 lines.
fn group_findings(findings: &[Finding]) -> Vec<(Severity, Value)> {
    let mut groups: Vec<(&Finding, Vec<&str>)> = vec![];
    for f in findings {
        let at = groups.iter().position(|(g, _)| g.product == f.product && g.code == f.code).unwrap_or_else(|| { groups.push((f, vec![])); groups.len() - 1 });
        if !f.file.is_empty() && !groups[at].1.contains(&f.file.as_str()) { groups[at].1.push(&f.file); }
    }
    groups.sort_by_key(|(g, _)| g.severity as u8);
    groups.iter().map(|(g, names)| {
        let who = match names.as_slice() {
            [] => g.product.clone(),
            [one] => one.to_string(),
            many => format!("{} files of {} ({}{}), for example {}", many.len(), g.product, many[..many.len().min(3)].join(", "), if many.len() > 3 { " and more" } else { "" }, many[0]),
        };
        let fix = if g.fix.is_empty() { String::new() } else { format!(" Fix: {}.", g.fix) };
        (g.severity, json!({ "product": g.product, "code": g.code, "severity": g.severity.name(), "files": names.len(), "line": format!("[{}] {who} {}.{fix}", g.severity.name(), g.text) }))
    }).collect()
}

fn run(data: Value) -> Result<Value> {
    let Input { delivery: d, products, crs, history, settings: cfg } = serde_json::from_value(data)?;
    let (mut findings, mut files, mut passed) = (vec![], vec![], 0);
    let mut bounds: Vec<Vec<Option<Rect>>> = products.iter().map(|_| vec![]).collect();
    for (i, file) in d.files.iter().enumerate() {
        let base = file.name.rsplit('/').next().unwrap_or("");
        // The longest matching prefix wins, so that dem_hillshade_ is not taken for dem_.
        let at = (0..products.len()).filter(|j| base.starts_with(&products[*j].file_prefix)).max_by_key(|j| (products[*j].file_prefix.len(), usize::MAX - j));
        let product = at.map_or("other", |j| products[j].product.as_str());
        let mut notes = Notes { product, file: &file.name, found: vec![] };
        match at {
            None => notes.add("not-ordered", Minor, "matches no ordered product", ""),
            Some(j) => { let b = check_file(file, &products[j], &crs, &cfg, &mut notes); bounds[j].push(b); }
        }
        if let Some(twin) = d.files[..i].iter().find(|o| o.sha256 == file.sha256) { notes.add("duplicate", Major, format!("is a byte copy of {}", twin.name), ""); }
        let serious = notes.found.iter().any(|f| f.severity != Minor);
        if serious && history.faulty_hashes.contains(&file.sha256) { notes.add("unchanged", Major, "is the same file that was returned before", ""); }
        if !serious { passed += 1; }
        let result = notes.found.iter().map(|f| f.severity).min_by_key(|s| *s as u8).map_or("ok", Severity::name);
        let codes: Vec<&str> = notes.found.iter().map(|f| f.code).collect();
        files.push(json!({ "name": file.name, "product": product, "sha256": file.sha256, "faulty": serious, "result": result, "codes": codes.join(", ") }));
        findings.append(&mut notes.found);
    }

    let (mut coverage, mut covers) = (vec![], String::new());
    for (p, found) in products.iter().zip(&bounds) {
        let mut notes = Notes { product: &p.product, file: "", found: vec![] };
        let placed: Vec<Rect> = found.iter().flatten().copied().collect();
        let mut share = None;
        if found.is_empty() { notes.add("missing", Critical, "was ordered, but no file for it arrived", format!("Name its files {}*", p.file_prefix)); }
        else if placed.len() == found.len() { share = Some(check_coverage(p, &placed, &cfg, &mut notes)); } // misplaced files would only show up as false gaps
        if let Some(s) = share { covers += &format!(" {} covers {s}%.", p.product); }
        coverage.push(json!({ "product": p.product, "coveragePct": share }));
        findings.append(&mut notes.found);
    }

    let groups = group_findings(&findings);
    let status = match groups.first() { Some((Critical, _)) => "returned", Some((Major, _)) => "review", _ => "accepted" };
    let label = format!("{} delivery {}, revision {}", d.project, d.id, d.revision);
    let letter: Vec<String> = groups.iter().enumerate().map(|(i, (_, g))| format!("{}. {}", i + 1, text(g, "line"))).collect();
    Ok(json!({ "status": status, "label": label, "files": files, "coverage": coverage, "groups": groups.iter().map(|(_, g)| g).collect::<Vec<_>>(), "escalate": history.returns >= cfg.max_returns,
        "summary": format!("{label}: {passed} of {} files have no serious finding.{covers}", d.files.len()), "letter": letter.join("\n") }))
}

// Act

fn open_task(k: &mut Kit, step: &str, summary: &str, body: &str) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let issue = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": body } });
    k.send(step, "POST", &url, Req { body: Some(issue), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn accept(k: &mut Kit, input: &Value, out: &Value, channel: &str) -> Result<&'static str> {
    let (d, label, letter) = (&input["delivery"], text(out, "label"), text(out, "letter"));
    let status = if out["status"] == "review" { "accepted with faults" } else { "accepted" };
    let subject = format!("{label}: {status}");
    let body = format!("{}\n\n{}", text(out, "summary"), if letter.is_empty() { "No findings.".into() } else { format!("Notes:\n{letter}") });
    k.gmail("Tell supplier it is accepted", text(d, "supplier"), &subject, &body)?;
    k.slack("Post acceptance", channel, &format!(":white_check_mark: *{subject}*\n{body}"))?;
    open_task(k, "Open publishing task", &format!("Publish {label}"), &body)?;
    let rows: Vec<Value> = list(&out["files"]).iter().map(|f| json!({ "project": d["project"], "deliveryId": d["id"], "revision": d["revision"], "product": f["product"], "file": f["name"], "sha256": f["sha256"], "result": f["result"],
        "notes": f["codes"], "checkedAt": input["now"] })).collect();
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append("Add to raster register", &sheet, "Register", &REGISTER, &rows)?;
    Ok(status)
}

fn send_back(k: &mut Kit, input: &Value, out: &Value, channel: &str) -> Result<&'static str> {
    let (d, label) = (&input["delivery"], text(out, "label"));
    let subject = format!("{label}: please correct and send again");
    let body = format!("{}\n\nPlease correct:\n{}\n\nSend the corrected files as revision {}. In the commands, INPUT, OUTPUT and FILE stand for your file names.", text(out, "summary"), text(out, "letter"), d["revision"].as_i64().unwrap_or(0) + 1);
    k.gmail("Send findings to supplier", text(d, "supplier"), &subject, &body)?;
    open_task(k, "Open rework task", &subject, &body)?;
    k.slack("Post return", channel, &format!(":x: *{subject}*\n{body}"))?;
    if out["escalate"] == true {
        let to = k.setting("MANAGER_EMAIL", "project-manager@example.com");
        k.gmail("Email project manager", &to, &format!("Repeated failure: {label}"), &format!("This delivery has now been returned {} times.\n\n{body}", input["history"]["returns"].as_i64().unwrap_or(0) + 1))?;
    }
    Ok("returned")
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (channel, d) = (k.setting("SLACK_CHANNEL", "#gis-deliveries"), &input["delivery"]);
    let question = format!("{}\n\n{}\n\nAccept it with these faults? If not, it goes back to the supplier.", text(out, "summary"), text(out, "letter"));
    let ok = out["status"] == "accepted" || (out["status"] == "review" && k.approval("Ask GIS lead", &channel, &question)?);
    let status = if ok { accept(k, input, out, &channel)? } else { send_back(k, input, out, &channel)? };
    // Last, so a failed run can be repeated.
    k.sql_write("Save result", SAVE_RESULT, &[d["project"].clone(), d["id"].clone(), d["revision"].clone(), json!(status), input["now"].clone(), out["files"].clone(), out["groups"].clone()])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
