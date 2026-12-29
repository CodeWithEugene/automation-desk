//! Clean up and geocode an address list. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{encode, json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::{thread, time::Duration};

const LOCATED: [&str; 9] = ["id", "key", "latitude", "longitude", "precision", "source", "agreed", "matchedAddress", "checkedAt"];
const REVIEW: [&str; 12] = ["id", "key", "queuedAt", "reason", "street", "city", "postcode", "proposedLat", "proposedLon", "proposedAddress", "mapLink", "decision"];
const RUNS: [&str; 7] = ["runAt", "lookedUp", "located", "review", "missing", "retry", "left"];
const UNIT: [&str; 6] = ["flat", "unit", "apartment", "apt", "suite", "floor"];
const FOLD: [(&str, &str); 18] = [("àáâãäå", "a"), ("çćč", "c"), ("đð", "d"), ("èéêëęě", "e"), ("ìíîïı", "i"), ("łľ", "l"), ("ñńň", "n"), ("òóôõöøő", "o"), ("ř", "r"), ("śšş", "s"), ("ťţ", "t"),
    ("ùúûüůű", "u"), ("ýÿ", "y"), ("źżž", "z"), ("ß", "ss"), ("æ", "ae"), ("œ", "oe"), ("'’", "")];
const SHORT: [(&str, &str); 11] = [("rd", "road"), ("av", "avenue"), ("ave", "avenue"), ("ln", "lane"), ("dr", "drive"), ("blvd", "boulevard"), ("sq", "square"), ("ct", "court"), ("pl", "place"), ("hwy", "highway"), ("str", "strasse")];

#[derive(Deserialize)]
struct Input { now: String, lookups: Vec<Lookup>, confirmed: Vec<Known>, reuse: Vec<Known>, waiting: Vec<Waiting>, left: u32, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_road_score: f64, max_postcode_km: f64, same_spot_km: f64, long_street_km: f64, review_days: i64, max_failed_share: f64 }

#[derive(Deserialize)]
struct Lookup { id: String, key: String, owner: String, street: String, city: String, postcode: String, country: String, nominatim: Option<Vec<Candidate>>, photon: Option<Vec<Candidate>>, centroids: Vec<Point> }

#[derive(Deserialize)]
struct Candidate { lat: f64, lon: f64, source: String, number: String, road: String, settlement: String, postcode: String, country: String, label: String }

#[derive(Deserialize)]
struct Point { lat: f64, lon: f64 }

/// A location that needs no lookup: confirmed by a person, or copied from the same address.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Known { id: String, key: String, lat: f64, lon: f64, label: String, #[serde(default)] precision: String, #[serde(default)] from_id: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Waiting { id: String, queued_at: String }

struct Judged<'a> { c: &'a Candidate, road_score: f64, hit: bool, same_postcode: bool, conflicts: Vec<String> }
struct Verdict<'a> { route: &'static str, reason: String, best: Option<&'a Candidate>, precision: &'static str, agreed: bool }

#[derive(Serialize)]
struct Outcome { route: &'static str, owner: String, row: Value }

// Collect

fn text(v: &Value) -> String {
    match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), _ => v.to_string() }
}

fn key_of(a: &Value) -> String {
    ["street", "city", "postcode", "countryCode"].map(|k| text(&a[k]).to_lowercase().split(' ').filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")).join("|")
}

/// "Flat 3, 14 High Street" is looked up as "14 High Street".
fn without_unit(street: &str) -> String {
    let parts: Vec<&str> = street.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    let kept: Vec<&str> = parts.iter().copied().filter(|p| !UNIT.contains(&p.split(' ').next().unwrap_or("").to_lowercase().as_str())).collect();
    if kept.is_empty() { parts.join(", ") } else { kept.join(", ") }
}

#[derive(Default)]
struct Plan { lookups: Vec<Value>, confirmed: Vec<Value>, reuse: Vec<Value>, waiting: Vec<Value>, left: u32 }

fn plan_batch(addresses: &[Value], results: &[&Value], reviews: &[&Value], limit: usize) -> Plan {
    let (mut plan, mut planned) = (Plan::default(), HashSet::new());
    for a in addresses {
        let (id, key) = (text(&a["id"]), key_of(a));
        let mine = |r: &Value| text(&r["id"]) == id && r["key"] == *key;
        if id.is_empty() || text(&a["street"]).is_empty() || results.iter().any(|r| mine(r)) { continue; }
        let review = reviews.iter().rev().find(|r| mine(r)).copied();
        let decision = review.map(|r| text(&r["decision"]).to_lowercase());
        match (review, decision.as_deref()) {
            (_, Some("drop")) => continue,
            (Some(r), Some("accept")) if r["proposedLat"].is_number() => {
                plan.confirmed.push(json!({ "id": id, "key": key, "lat": r["proposedLat"], "lon": r["proposedLon"], "label": text(&r["proposedAddress"]) }));
                continue;
            }
            (Some(r), Some(d)) if d != "retry" => { plan.waiting.push(json!({ "id": id, "queuedAt": r["queuedAt"] })); continue; }
            _ => {}
        }
        if let Some(r) = results.iter().find(|r| r["key"] == *key) {
            plan.reuse.push(json!({ "id": id, "key": key, "lat": r["latitude"], "lon": r["longitude"], "label": r["matchedAddress"], "precision": r["precision"], "fromId": text(&r["id"]) }));
            continue;
        }
        if !planned.insert(key.clone()) { continue; } // the same address twice: the second row copies the result the next night
        let source = review.unwrap_or(a);
        if plan.lookups.len() >= limit { plan.left += 1; continue; }
        plan.lookups.push(json!({ "id": id, "key": key, "owner": text(&a["owner"]), "street": without_unit(&text(&source["street"])), "city": text(&source["city"]), "postcode": text(&source["postcode"]), "country": text(&a["countryCode"]).to_lowercase() }));
    }
    plan
}

fn field<'a>(v: &'a Value, keys: &[&str]) -> &'a str { keys.iter().find_map(|k| v[*k].as_str()).unwrap_or_default() }

fn from_nominatim(p: &Value) -> Value {
    let a = &p["address"];
    json!({ "source": "Nominatim", "number": field(a, &["house_number"]), "road": field(a, &["road"]), "settlement": field(a, &["town", "village", "hamlet", "city", "municipality"]),
        "postcode": field(a, &["postcode"]), "country": field(a, &["country_code"]), "label": p["display_name"] })
}

fn from_photon(p: &Value) -> Value {
    let road = if p["type"] == "street" { field(p, &["street", "name"]) } else { field(p, &["street"]) };
    let first = format!("{} {road}", field(p, &["housenumber"]));
    let label: Vec<&str> = [first.trim(), field(p, &["city"]), field(p, &["postcode"]), field(p, &["country"])].into_iter().filter(|s| !s.is_empty()).collect();
    json!({ "source": "Photon", "number": field(p, &["housenumber"]), "road": road, "settlement": field(p, &["city"]), "postcode": field(p, &["postcode"]),
        "country": field(p, &["countrycode"]).to_lowercase(), "label": label.join(", ") })
}

/// None when the service did not answer.
fn features(answer: &Value, shape: fn(&Value) -> Value) -> Option<Vec<Value>> {
    Some(answer["features"].as_array()?.iter().map(|f| {
        let mut c = shape(&f["properties"]);
        c["lat"] = f["geometry"]["coordinates"][1].clone();
        c["lon"] = f["geometry"]["coordinates"][0].clone();
        c
    }).collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (sheet, now) = (k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.now());
    let addresses = k.sheet_rows("Read addresses", &sheet, "Addresses")?;
    let (results, reviews) = (k.sheet_rows("Read earlier results", &sheet, "Located")?, k.sheet_rows("Read review decisions", &sheet, "Review")?);
    let filled = |rows: &'_ Value| rows.as_array().into_iter().flatten().filter(|r| !text(&r["key"]).is_empty()).cloned().collect::<Vec<_>>();
    let (results, reviews) = (filled(&results), filled(&reviews));
    let limit = k.setting_json("BATCH_SIZE", json!(40))?.as_u64().ok_or("BATCH_SIZE must be a number")? as usize;
    let plan = plan_batch(addresses.as_array().ok_or("no Addresses tab")?, &results.iter().collect::<Vec<_>>(), &reviews.iter().collect::<Vec<_>>(), limit);
    let contact = k.setting("CONTACT", "address-cleanup (admin@example.com)");
    let mut lookups = vec![];
    for (i, a) in plan.lookups.iter().enumerate() {
        if k.live && i > 0 { thread::sleep(Duration::from_secs(15)); } // the Nominatim policy allows regular scripts 4 requests a minute
        let (street, city, postcode, country) = (field(a, &["street"]), field(a, &["city"]), field(a, &["postcode"]), field(a, &["country"]));
        let query = [("street", street), ("city", city), ("postalcode", postcode), ("countrycodes", country), ("format", "geojson"), ("addressdetails", "1"), ("limit", "3")];
        let nominatim = k.fetch("Ask Nominatim", "GET", "https://nominatim.openstreetmap.org/search", Req { query: &query, headers: &[("user-agent", &contact)], item: Some(i), soft: true, ..Default::default() })?;
        let q = [street, city, postcode].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        let photon = k.fetch("Ask Photon", "GET", "https://photon.komoot.io/api/", Req { query: &[("q", &q), ("limit", "3")], item: Some(i), soft: true, ..Default::default() })?;
        let joined: Vec<char> = postcode.chars().filter(|c| *c != ' ').collect();
        let area = if country == "gb" && joined.len() > 4 { joined[..joined.len() - 3].iter().collect() } else if postcode.is_empty() { "none".into() } else { postcode.to_string() };
        let places = k.fetch("Ask for the postcode", "GET", &format!("https://api.zippopotam.us/{country}/{}", encode(&area)), Req { item: Some(i), soft: true, ..Default::default() })?;
        // Some records have shifted columns, so a point outside the globe is dropped.
        let number = |v: &Value, limit: f64| v.as_str().and_then(|s| s.parse::<f64>().ok()).filter(|n| n.abs() <= limit);
        let centroids: Vec<Value> = places["places"].as_array().into_iter().flatten()
            .filter_map(|p| Some(json!({ "lat": number(&p["latitude"], 90.0)?, "lon": number(&p["longitude"], 180.0)? }))).collect();
        let mut a = a.clone();
        a["nominatim"] = json!(features(&nominatim, from_nominatim));
        a["photon"] = json!(features(&photon, from_photon));
        a["centroids"] = json!(centroids);
        lookups.push(a);
    }
    Ok(json!({ "now": now, "lookups": lookups, "confirmed": plan.confirmed, "reuse": plan.reuse, "waiting": plan.waiting, "left": plan.left, "settings": {
        "minRoadScore": k.setting_json("MIN_ROAD_SCORE", json!(0.8))?, "maxPostcodeKm": k.setting_json("MAX_POSTCODE_KM", json!(25))?, "sameSpotKm": k.setting_json("SAME_SPOT_KM", json!(0.25))?,
        "longStreetKm": k.setting_json("LONG_STREET_KM", json!(2))?, "reviewDays": k.setting_json("REVIEW_DAYS", json!(7))?, "maxFailedShare": k.setting_json("MAX_FAILED_SHARE", json!(0.5))? } }))
}

// Decide

/// Lower case, no accents, single spaces. Letters of other scripts stay as they are.
fn plain(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        match FOLD.iter().find(|(from, _)| from.contains(c)) { Some((_, to)) => out += to, None => out.push(c) }
    }
    let kept: String = out.chars().map(|c| if c.is_ascii_alphanumeric() || c > '\u{7f}' { c } else { ' ' }).collect();
    kept.split(' ').filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ")
}

fn is_number(t: &str) -> bool {
    let digits = t.strip_suffix(|c: char| c.is_ascii_lowercase()).unwrap_or(t);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// "14 High St" and "High Street 14" both give number 14 and road "high street".
fn parse(street: &str) -> (Option<String>, String) {
    let line = plain(street);
    let mut tokens: Vec<&str> = line.split(' ').collect();
    let mut number = None;
    while tokens.len() > 1 && is_number(tokens[0]) { // "13-14 High St" keeps the first number
        let first = tokens.remove(0).to_string();
        number = number.or(Some(first));
    }
    if number.is_none() && tokens.len() > 1 && is_number(tokens[tokens.len() - 1]) { number = tokens.pop().map(String::from); }
    let last = tokens.len() - 1;
    let words: Vec<String> = tokens.iter().enumerate().map(|(i, t)| match *t {
        "st" => if i == last { "street".into() } else { "saint".into() },
        t if t.chars().count() > 3 && t.ends_with("str") => format!("{t}asse"), // German Hauptstr.
        t => SHORT.iter().find(|(from, _)| *from == t).map_or(t, |(_, to)| to).into(),
    }).collect();
    (number, words.join(" "))
}

/// 1 means equal. One wrong letter in a road of ten letters gives 0.9.
fn similarity(a: &str, b: &str) -> f64 {
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if x.is_empty() || y.is_empty() { return 0.0; }
    let mut row: Vec<usize> = (0..=y.len()).collect();
    for (i, c) in x.iter().enumerate() {
        let mut next = vec![i + 1];
        for (j, d) in y.iter().enumerate() { next.push((next[j] + 1).min(row[j + 1] + 1).min(row[j] + usize::from(c != d))); }
        row = next;
    }
    1.0 - row[y.len()] as f64 / x.len().max(y.len()) as f64
}

fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let rad = std::f64::consts::PI / 180.0;
    let h = ((b.0 - a.0) * rad / 2.0).sin().powi(2) + (a.0 * rad).cos() * (b.0 * rad).cos() * ((b.1 - a.1) * rad / 2.0).sin().powi(2);
    12742.0 * h.sqrt().asin()
}
fn spot(c: &Candidate) -> (f64, f64) { (c.lat, c.lon) }

fn compact(p: &str) -> String { p.to_uppercase().replace(' ', "") }

/// The part of a postcode that names a district: the outward code in Britain, the first three characters elsewhere.
fn district(p: &str, country: &str) -> String {
    let c: Vec<char> = compact(p).chars().collect();
    let keep = if country != "gb" { 3.min(c.len()) } else if c.len() > 4 { c.len() - 3 } else { c.len() };
    c[..keep].iter().collect()
}

fn judge<'a>(a: &Lookup, c: &'a Candidate, number: Option<&str>, road: &str, cfg: &Settings) -> Judged<'a> {
    let same_postcode = !a.postcode.is_empty() && compact(&a.postcode) == compact(&c.postcode);
    let or = |s: &str, other: &str| if s.is_empty() { other.to_string() } else { s.to_string() };
    let mut conflicts = vec![];
    if c.country != a.country { conflicts.push(format!("the match is in country {}", or(&c.country.to_uppercase(), "unknown"))); }
    if !same_postcode && !a.postcode.is_empty() && !c.postcode.is_empty() && district(&a.postcode, &a.country) != district(&c.postcode, &a.country) {
        conflicts.push(format!("the match has postcode {}, not {}", c.postcode, a.postcode));
    }
    if !same_postcode && plain(&c.settlement) != plain(&a.city) { conflicts.push(format!("the match is in {}, not {}", or(&c.settlement, "an unnamed place"), a.city)); }
    if let Some(away) = a.centroids.iter().map(|p| km((p.lat, p.lon), spot(c))).min_by(f64::total_cmp).filter(|d| *d > cfg.max_postcode_km) {
        conflicts.push(format!("the match is {} km from its postcode district", round(away, 1)));
    }
    Judged { c, road_score: similarity(road, &parse(&c.road).1), hit: number.is_some_and(|n| plain(&c.number).split(' ').any(|t| t == n)), same_postcode, conflicts }
}

fn triage<'a>(a: &'a Lookup, cfg: &Settings) -> Verdict<'a> {
    let (number, road) = parse(&a.street);
    let mut found: Vec<Judged> = a.nominatim.iter().chain(&a.photon).flatten().map(|c| judge(a, c, number.as_deref(), &road, cfg)).filter(|j| j.road_score >= cfg.min_road_score).collect();
    found.sort_by(|x, y| x.conflicts.len().cmp(&y.conflicts.len()).then(y.hit.cmp(&x.hit)).then(y.road_score.total_cmp(&x.road_score)));
    let Some(best) = found.first() else {
        let down = a.nominatim.is_none() || a.photon.is_none();
        let (route, reason) = if down { ("retry", "a lookup service did not answer") } else { ("missing", "neither service knows this street here") };
        return Verdict { route, reason: reason.into(), best: None, precision: "", agreed: false };
    };
    let rivals: Vec<&Judged> = found.iter().filter(|j| j.conflicts.is_empty() && j.hit == best.hit && j.road_score == best.road_score).collect();
    let apart = |j: &Judged| km(spot(j.c), spot(best.c));
    let agreed = rivals.iter().any(|j| j.c.source != best.c.source && apart(j) <= cfg.same_spot_km);
    let spread = rivals.iter().map(|j| apart(j)).fold(0.0, f64::max);
    let mut reasons = best.conflicts.clone();
    // A misspelt road is safe only if the house number and the full postcode both fit.
    if best.road_score < 1.0 && !(best.hit && best.same_postcode) { reasons.push(format!("the street is spelled \"{}\" on the map", best.c.road)); }
    if best.conflicts.is_empty() && spread > if best.hit { cfg.same_spot_km } else { cfg.long_street_km } { reasons.push(format!("{} places {} km apart fit equally well", rivals.len(), round(spread, 1))); }
    Verdict { route: if reasons.is_empty() { "located" } else { "review" }, reason: reasons.join("; "), best: Some(best.c), precision: if best.hit { "building" } else { "street" }, agreed }
}

fn run(data: Value) -> Result<Value> {
    let Input { now, lookups, confirmed, reuse, waiting, left, settings: cfg } = serde_json::from_value(data)?;
    let located = |id: &str, key: &str, (lat, lon): (f64, f64), label: &str, precision: &str, source: &str, agreed: bool, owner: &str| Outcome { route: "located", owner: owner.into(), row: json!({
        "id": id, "key": key, "latitude": lat, "longitude": lon, "precision": precision, "source": source, "agreed": if agreed { "yes" } else { "no" }, "matchedAddress": label, "checkedAt": now }) };
    let mut results: Vec<Outcome> = confirmed.iter().map(|c| located(&c.id, &c.key, (c.lat, c.lon), &c.label, "confirmed", "person", true, "")).collect();
    results.extend(reuse.iter().map(|r| located(&r.id, &r.key, (r.lat, r.lon), &r.label, &r.precision, &format!("same address as {}", r.from_id), true, "")));
    results.extend(lookups.iter().map(|a| {
        let v = triage(a, &cfg);
        if let (Some(b), "located") = (v.best, v.route) { return located(&a.id, &a.key, spot(b), &b.label, v.precision, &b.source, v.agreed, &a.owner); }
        let link = v.best.map(|b| format!("https://www.openstreetmap.org/?mlat={0}&mlon={1}#map=18/{0}/{1}", b.lat, b.lon)).unwrap_or_default();
        Outcome { route: v.route, owner: a.owner.clone(), row: json!({ "id": a.id, "key": a.key, "queuedAt": now, "reason": v.reason, "street": a.street, "city": a.city, "postcode": a.postcode,
            "proposedLat": v.best.map(|b| b.lat), "proposedLon": v.best.map(|b| b.lon), "proposedAddress": v.best.map_or("", |b| &b.label), "mapLink": link, "decision": "" }) }
    }));
    let of = |route: &str| results.iter().filter(|r| r.route == route).collect::<Vec<_>>();
    let (review, missing, retry) = (of("review"), of("missing"), of("retry"));
    let get = |r: &Outcome, key: &str| r.row[key].as_str().unwrap_or_default().to_string();

    let names: BTreeSet<&str> = missing.iter().map(|m| m.owner.as_str()).filter(|o| !o.is_empty()).collect();
    let owners: Vec<Value> = names.iter().map(|owner| {
        let lines: Vec<String> = missing.iter().filter(|m| m.owner == *owner)
            .map(|m| format!("- {}: {}", get(m, "id"), ["street", "city", "postcode"].map(|k| get(m, k)).into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "))).collect();
        json!({ "owner": owner, "subject": format!("{} address(es) cannot be found on the map", lines.len()),
            "text": format!("Please check these addresses with the customer and correct them in the Addresses tab. A corrected row is looked up again the next night.\n\n{}", lines.join("\n")) })
    }).collect();
    let today = DateTime::parse_from_rfc3339(&now)?;
    let mut late = vec![];
    for w in &waiting {
        let days = (today - DateTime::parse_from_rfc3339(&w.queued_at)?).num_days();
        if days >= cfg.review_days { late.push(format!("- {}: {days} days", w.id)); }
    }
    let outage = !lookups.is_empty() && retry.len() as f64 / lookups.len() as f64 > cfg.max_failed_share;
    let review_text = if review.is_empty() { String::new() } else {
        let mut lines = vec![format!("{} address(es) need a look. Open the map link in the Review tab, then set decision to accept, retry or drop.", review.len())];
        lines.extend(review.iter().take(10).map(|r| format!("- {}: {}, {}. {}. {}", get(r, "id"), get(r, "street"), get(r, "city"), get(r, "reason"), get(r, "mapLink"))));
        if review.len() > 10 { lines.push(format!("and {} more", review.len() - 10)); }
        lines.join("\n")
    };
    let late_text = if late.is_empty() { String::new() } else { format!("{} address(es) have waited {} days or more for a decision:\n{}", late.len(), cfg.review_days, late.join("\n")) };
    let outage_text = if outage { format!("{} of {} address lookups got no answer. Nothing is lost: they are tried again the next night.", retry.len(), lookups.len()) } else { String::new() };
    let (n_located, n_review, n_missing, n_retry) = (of("located").len(), review.len(), missing.len(), retry.len());
    Ok(json!({ "results": results, "owners": owners, "outage": outage, "located": n_located, "review": n_review, "missing": n_missing, "retry": n_retry,
        "reviewText": review_text, "lateText": late_text, "outageText": outage_text,
        "run": { "runAt": now, "lookedUp": lookups.len(), "located": n_located, "review": n_review, "missing": n_missing, "retry": n_retry, "left": left } }))
}

// Act

fn act(k: &mut Kit, _data: &Value, out: &Value) -> Result<()> {
    let (sheet, channel) = (k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("REVIEW_CHANNEL", "#address-review"));
    let rows = |routes: &[&str]| out["results"].as_array().into_iter().flatten().filter(|r| routes.contains(&field(r, &["route"]))).map(|r| r["row"].clone()).collect::<Vec<_>>();
    let words = |key: &str| field(out, &[key]);
    k.sheet_append("Save location", &sheet, "Located", &LOCATED, &rows(&["located"]))?;
    k.sheet_append("Queue for review", &sheet, "Review", &REVIEW, &rows(&["review", "missing"]))?;
    if !words("reviewText").is_empty() { k.slack("Ask the reviewers", &channel, words("reviewText"))?; }
    for o in out["owners"].as_array().into_iter().flatten() { k.gmail("Ask the record owner", field(o, &["owner"]), field(o, &["subject"]), field(o, &["text"]))?; }
    if !words("lateText").is_empty() { k.gmail("Email the data manager", &k.setting("DATA_MANAGER", "data-manager@example.com"), "Address reviews are waiting", words("lateText"))?; }
    if out["outage"] == true { k.slack("Report the outage", &channel, &format!(":warning: {}", words("outageText")))?; }
    k.sheet_append("Log the run", &sheet, "Runs", &RUNS, &[out["run"].clone()])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
