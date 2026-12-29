//! Clean contact and company fields every night, and stop when something looks wrong. See ../README.md.
use adesk::chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use adesk::{json, Kit, Map, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

const HUBSPOT: &str = "https://api.hubapi.com/crm";
const AUTH: Option<&str> = Some("bearer:HUBSPOT_ACCESS_TOKEN");
/// Kind, checked fields, and the property that holds the time of the last change.
const KINDS: [(&str, &[&str], &str); 2] = [("contacts", &["firstname", "lastname", "email", "phone", "country"], "lastmodifieddate"), ("companies", &["name", "domain", "phone", "country"], "hs_lastmodifieddate")];
const LAST_SQL: &str = r#"SELECT to_char(until AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "until" FROM hygiene_runs ORDER BY until DESC LIMIT 1"#;
const EARLIER_SQL: &str = r#"SELECT DISTINCT ON (kind, record_id, field) kind, record_id AS "id", field, old_value AS "from", new_value AS "to", to_char(changed_at, 'YYYY-MM-DD') AS "on"
FROM hygiene_fixes WHERE record_id IN (SELECT jsonb_array_elements_text($1::jsonb)) ORDER BY kind, record_id, field, changed_at DESC"#;
const KNOWN_SQL: &str = r#"SELECT kind, record_id AS "id", field, issue FROM hygiene_issues WHERE record_id IN (SELECT jsonb_array_elements_text($1::jsonb))"#;
const FIXES_SQL: &str = r#"INSERT INTO hygiene_fixes (kind, record_id, field, old_value, new_value, rule, changed_at)
SELECT kind, id, field, "from", "to", rule, $2::timestamptz FROM jsonb_to_recordset($1::jsonb) AS r(kind text, id text, field text, "from" text, "to" text, rule text) RETURNING record_id"#;
const ISSUES_SQL: &str = r#"INSERT INTO hygiene_issues (kind, record_id, field, issue)
SELECT kind, id, field, issue FROM jsonb_to_recordset($1::jsonb) AS r(kind text, id text, field text, issue text) ON CONFLICT DO NOTHING RETURNING record_id"#;
const SOLVED_SQL: &str = r#"DELETE FROM hygiene_issues AS h USING jsonb_to_recordset($1::jsonb) AS r(kind text, id text, field text, issue text)
WHERE h.kind = r.kind AND h.record_id = r.id AND h.field = r.field AND h.issue = r.issue RETURNING h.record_id"#;
const RUN_SQL: &str = r#"INSERT INTO hygiene_runs (until, records, fixes, held, conflicts) VALUES ($1::timestamptz, $2::int, $3::int, $4::boolean, $5::int) RETURNING until"#;

#[derive(Deserialize)]
struct Input { now: String, records: Vec<Record>, countries: Vec<Country>, owners: Vec<Owner>, earlier: Vec<Earlier>, known: Vec<Issue>, rules: Rules }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record { kind: String, id: String, owner_id: Option<String>, stage: String, values: Map<String, Value> }

#[derive(Deserialize)]
struct Country { name: String, names: Vec<String>, dial: String, trunk: String, min: usize, max: usize }

#[derive(Deserialize)]
struct Owner { id: String, name: String }

#[derive(Deserialize)]
struct Earlier { kind: String, id: String, field: String, from: String, to: String, on: String }

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq, Hash)]
struct Issue { kind: String, id: String, field: String, issue: String }

#[derive(Serialize)]
struct Fix { kind: String, id: String, field: String, from: String, to: String, rule: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules {
    portal_id: String, free_domains: Vec<String>, domain_typos: HashMap<String, String>, required: HashMap<String, HashMap<String, Vec<String>>>,
    max_fixes: usize, max_share_pct: f64, min_for_share: usize, conflict_days: i64, max_per_owner: usize,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>> { v[key].as_array().ok_or_else(|| format!("{key} is not a list").into()) }
fn word(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn filled(v: &Value) -> Option<&str> { v.as_str().filter(|s| !s.is_empty()) }
fn ms(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis()) }
fn iso_of(t: i64) -> String { (DateTime::<Utc>::UNIX_EPOCH + Duration::milliseconds(t)).to_rfc3339_opts(SecondsFormat::Millis, true) }
fn day_of(d: &str) -> Result<NaiveDate> { Ok(d.get(..10).ok_or("missing date")?.parse()?) }
fn tidy(s: &str) -> String { s.replace(['\u{200b}', '\u{feff}'], "").split_whitespace().collect::<Vec<_>>().join(" ") }
fn safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn count(n: usize, word: &str) -> String { format!("{n} {word}{}", if n == 1 { "" } else { "s" }) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let last = k.sql_rows("Read last run", LAST_SQL, &[])?;
    let since = match filled(&last[0]["until"]) { Some(t) => ms(t)?, None => ms(&now)? - 86_400_000 };
    let until = ms(&now)? - 300_000; // a changed record takes a moment to reach HubSpot's search
    let (mut end, mut records, mut ids) = (until, vec![], vec![]);
    for (kind, fields, changed) in KINDS {
        let properties: Vec<&str> = fields.iter().copied().chain(["lifecyclestage", "hubspot_owner_id", changed]).collect();
        let body = json!({ "filterGroups": [{ "filters": [{ "propertyName": changed, "operator": "BETWEEN", "value": since.to_string(), "highValue": until.to_string() }] }],
            "sorts": [{ "propertyName": changed, "direction": "ASCENDING" }], "properties": properties, "limit": 200 });
        let page = k.fetch(&format!("Find changed {kind}"), "POST", &format!("{HUBSPOT}/objects/2026-09/{kind}/search"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
        let results = list(&page, "results")?;
        // When there is more than one page, stop at the last record read. The next run starts there.
        if let (true, Some(r)) = (page["paging"]["next"].is_object(), results.last()) { end = end.min(ms(text(&r["properties"], changed))?.max(since + 1)); }
        for r in results {
            let (p, id) = (&r["properties"], word(&r["id"]));
            let values: Map<String, Value> = fields.iter().map(|f| (f.to_string(), json!(word(&p[*f])))).collect();
            records.push(json!({ "kind": kind, "id": id, "ownerId": filled(&p["hubspot_owner_id"]), "stage": word(&p["lifecyclestage"]), "values": values }));
            ids.push(id);
        }
    }
    let ids = [json!(json!(ids).to_string())];
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let table = k.sheet_rows("Read country table", &sheet, "Countries")?;
    let whole = |v: &Value| -> Result<usize> { Ok(word(v).parse()?) };
    let countries = table.as_array().into_iter().flatten().filter(|c| !text(c, "name").is_empty()).map(|c| {
        let mut names = vec![text(c, "name").to_lowercase(), text(c, "code").to_lowercase()];
        names.extend(text(c, "variants").split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()));
        Ok(json!({ "name": c["name"], "names": names, "dial": word(&c["dial"]), "trunk": word(&c["trunk"]), "min": whole(&c["min"])?, "max": whole(&c["max"])? }))
    }).collect::<Result<Vec<_>>>()?;
    let owners = k.fetch("List owners", "GET", &format!("{HUBSPOT}/owners/2026-09?limit=500"), Req { auth: AUTH, ..Default::default() })?;
    let named = |o: &Value| Some([filled(&o["firstName"]), filled(&o["lastName"])].into_iter().flatten().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty()).unwrap_or(text(o, "email").into());
    let owners: Vec<Value> = list(&owners, "results")?.iter().map(|o| json!({ "id": o["id"], "name": named(o) })).collect();
    let earlier = k.sql_rows("Read earlier fixes", EARLIER_SQL, &ids)?;
    let known = k.sql_rows("Read known issues", KNOWN_SQL, &ids)?;
    let rules = k.setting_json("RULES", json!({
        "portalId": "1234567", "freeDomains": ["gmail.com", "outlook.com", "hotmail.com", "yahoo.com", "icloud.com", "proton.me"],
        "domainTypos": { "gmial.com": "gmail.com", "gmai.com": "gmail.com", "gmail.co": "gmail.com", "hotmial.com": "hotmail.com", "outlok.com": "outlook.com", "yaho.com": "yahoo.com" },
        "required": { "opportunity": { "contacts": ["email"], "companies": ["domain", "country"] }, "customer": { "contacts": ["email", "phone"], "companies": ["domain", "country"] } },
        "maxFixes": 100, "maxSharePct": 50, "minForShare": 20, "conflictDays": 30, "maxPerOwner": 10 }))?;
    Ok(json!({ "now": now, "until": iso_of(end), "records": records, "countries": countries, "owners": owners, "earlier": earlier, "known": known, "rules": rules }))
}

// Decide. Each check gives (new value, rule) or an issue.

type Checked = std::result::Result<(String, String), String>;

fn find_country<'a>(value: &str, countries: &'a [Country]) -> Option<&'a Country> {
    let name = tidy(value).to_lowercase();
    countries.iter().find(|c| c.names.contains(&name))
}

fn has_extension(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let rest = lower.trim_end_matches(|c: char| c.is_ascii_digit());
    let rest = if rest.len() == lower.len() { return false } else { rest.strip_suffix(' ').unwrap_or(rest) };
    ["ext", "ext.", "x", "#"].iter().any(|e| rest.ends_with(e))
}

/// Writes a number as + and digits when the country is certain. Anything else goes to a person.
fn phone(value: &str, home: Option<&Country>, countries: &[Country]) -> Checked {
    let text = tidy(value);
    if has_extension(&text) { return Err("has an extension".into()); }
    if text.chars().any(|c| c.is_ascii_alphabetic()) { return Err("contains letters".into()); }
    let fits = |c: &Country, rest: &str| (c.min..=c.max).contains(&rest.len());
    let only = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    let digits = only(&text);
    if text.starts_with('+') || digits.starts_with("00") {
        let digits = if text.starts_with('+') { only(&text.replacen("(0)", "", 1)) } else { digits[2..].to_string() };
        let mut matches = countries.iter().filter_map(|c| Some((c, digits.strip_prefix(&c.dial)?))).peekable();
        if matches.peek().is_none() { return Err("has an unknown country code".into()); }
        return if matches.any(|(c, rest)| fits(c, rest)) { Ok((format!("+{digits}"), "international format".into())) } else { Err("has the wrong number of digits".into()) };
    }
    let Some(home) = home else { return Err("has no country code, and the country is not known".into()) };
    let local = digits.strip_prefix(&home.trunk).unwrap_or(&digits);
    if fits(home, local) { return Ok((format!("+{}{local}", home.dial), format!("country code of {}", home.name))); }
    if digits.strip_prefix(&home.dial).is_some_and(|rest| fits(home, rest)) { return Ok((format!("+{digits}"), "international format".into())); }
    Err(format!("has the wrong number of digits for {}", home.name))
}

fn domain(value: &str, rules: &Rules) -> Checked {
    let lower = tidy(value).to_lowercase();
    let host = lower.strip_prefix("https://").or(lower.strip_prefix("http://")).unwrap_or(&lower);
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host);
    let label = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !host.contains('.') || !host.split('.').all(label) { return Err("is not a web domain".into()); }
    if rules.free_domains.iter().any(|d| d == host) { return Err("is a free mail domain".into()); }
    Ok((host.into(), "domain only".into()))
}

fn email(value: &str, rules: &Rules) -> Checked {
    let text = tidy(value);
    let host = match text.split('@').collect::<Vec<_>>()[..] { [name, host] if !name.is_empty() && !text.contains(' ') && host.contains('.') && host.split('.').all(|p| !p.is_empty()) => host.to_lowercase(), _ => return Err("is not a valid address".into()) };
    match rules.domain_typos.get(&host) { Some(typo) => Err(format!("looks like a typing mistake for {typo}")), None => Ok((text, "extra spaces".into())) }
}

fn check(field: &str, value: &str, r: &Record, data: &Input) -> Checked {
    match field {
        "phone" => return phone(value, find_country(r.values["country"].as_str().unwrap_or_default(), &data.countries), &data.countries),
        "domain" => return domain(value, &data.rules),
        "email" => return email(value, &data.rules),
        "country" => return find_country(value, &data.countries).map(|c| (c.name.clone(), "one spelling for each country".into())).ok_or("is not in the country table".into()),
        _ => {}
    }
    let text = tidy(value);
    let capitals = field != "name" && text.chars().count() > 3 && text == text.to_uppercase() && text != text.to_lowercase();
    if capitals && text == value { Err("is written in capitals".into()) } else { Ok((text, "extra spaces".into())) }
}

fn link(r: &Record, rules: &Rules) -> String {
    let get = |f: &str| r.values.get(f).and_then(Value::as_str).unwrap_or_default();
    let (label, other, code) = if r.kind == "companies" { (tidy(get("name")), tidy(get("domain")), "0-2") } else { (tidy(&format!("{} {}", get("firstname"), get("lastname"))), tidy(get("email")), "0-1") };
    let label = [label, other].into_iter().find(|l| !l.is_empty()).unwrap_or("no name".into());
    format!("<https://app.hubspot.com/contacts/{}/record/{code}/{}|{}>", rules.portal_id, r.id, safe(&label))
}

/// An issue with the owner to tell. A conflict has no line, because it is reported on its own.
struct Found<'a> { issue: Issue, owner: Option<&'a str>, line: Option<String> }

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let (rules, today) = (&data.rules, day_of(&data.now)?);
    let names: HashMap<&str, &str> = data.owners.iter().map(|o| (o.id.as_str(), o.name.as_str())).collect();
    let owner = |r: &'_ Record| r.owner_id.as_deref().and_then(|i| names.get_key_value(i)).map(|(i, _)| *i);
    let known: HashSet<&Issue> = data.known.iter().collect();
    let (mut fixes, mut found, mut conflicts, mut filled) = (Vec::<Fix>::new(), Vec::<Found>::new(), vec![], HashMap::<String, usize>::new());

    for r in &data.records {
        for (field, value) in &r.values {
            let value = value.as_str().unwrap_or_default();
            let shown = tidy(value);
            let issue = |issue: &str| Issue { kind: r.kind.clone(), id: r.id.clone(), field: field.clone(), issue: issue.into() };
            let report = |why: &str| Found { issue: issue(why), owner: owner(r), line: Some(format!("• {}: {field}{} {why}.", link(r, rules), if shown.is_empty() { String::new() } else { format!(" \"{}\"", safe(&shown)) })) };
            if shown.is_empty() {
                if rules.required.get(&r.stage).and_then(|s| s.get(&r.kind)).is_some_and(|f| f.contains(field)) { found.push(report(&format!("is missing for this {}", r.stage))); }
                continue;
            }
            *filled.entry(format!("{} {field}", r.kind)).or_default() += 1;
            let (to, rule) = match check(field, value, r, &data) { Err(why) => { found.push(report(&why)); continue; } Ok(fix) => fix };
            if to == value { continue; }
            let before = data.earlier.iter().find(|e| e.kind == r.kind && e.id == r.id && e.field == *field);
            if let Some(b) = before.filter(|b| b.from == value && b.to == to) {
                if (today - day_of(&b.on)?).num_days() <= rules.conflict_days {
                    let back = issue("was changed back");
                    if !known.contains(&back) { conflicts.push(json!({ "kind": r.kind, "id": r.id, "field": field, "issue": back.issue, "line": format!("• {}: {field} went from \"{}\" back to \"{}\".", link(r, rules), safe(&to), safe(value)) })); }
                    found.push(Found { issue: back, owner: None, line: None });
                    continue;
                }
            }
            fixes.push(Fix { kind: r.kind.clone(), id: r.id.clone(), field: field.clone(), from: value.into(), to, rule });
        }
    }

    // Two companies in this batch that end up with one domain are probably duplicates.
    let mut domains: HashMap<String, &str> = HashMap::new();
    for r in data.records.iter().filter(|r| r.kind == "companies") {
        let Ok((host, _)) = domain(r.values["domain"].as_str().unwrap_or_default(), rules) else { continue };
        if let Some(twin) = domains.get(&host) {
            let issue = format!("is the same as in company {twin}");
            let line = Some(format!("• {}: domain \"{host}\" {issue}.", link(r, rules)));
            found.push(Found { issue: Issue { kind: r.kind.clone(), id: r.id.clone(), field: "domain".into(), issue }, owner: owner(r), line });
        } else { domains.insert(host, &r.id); }
    }

    let fresh: Vec<&Found> = found.iter().filter(|f| !known.contains(&f.issue)).collect();
    let people: BTreeSet<(bool, Option<&str>)> = fresh.iter().filter(|f| f.line.is_some()).map(|f| (f.owner.is_none(), f.owner)).collect();
    let messages: Vec<Value> = people.into_iter().map(|(_, id)| {
        let lines: Vec<&String> = fresh.iter().filter(|f| f.owner == id).filter_map(|f| f.line.as_ref()).collect();
        let mut out = vec![format!("*{}*: {} to check in HubSpot", id.map_or("No active owner".into(), |i| safe(names[i])), count(lines.len(), "field"))];
        out.extend(lines.iter().take(rules.max_per_owner).map(|l| l.to_string()));
        if lines.len() > rules.max_per_owner { out.push(format!("and {} more", lines.len() - rules.max_per_owner)); }
        json!({ "ownerId": id, "text": out.join("\n") })
    }).collect();

    // A sudden wave of changes points to a bad import or a bad rule, so a person looks first.
    let mut per_field: Vec<(String, Vec<&Fix>)> = vec![];
    for f in &fixes {
        let place = format!("{} {}", f.kind, f.field);
        match per_field.iter_mut().find(|(p, _)| *p == place) { Some((_, rows)) => rows.push(f), None => per_field.push((place, vec![f])) }
    }
    let waves: Vec<&str> = per_field.iter().filter(|(p, rows)| filled[p] >= rules.min_for_share && rows.len() as f64 / filled[p] as f64 * 100.0 > rules.max_share_pct).map(|(p, _)| p.as_str()).collect();
    let hold = (fixes.len() > rules.max_fixes || !waves.is_empty()).then(|| {
        let why = if waves.is_empty() { format!("The limit is {} a night.", rules.max_fixes) } else { format!("Unusually many records would change in: {}.", waves.join(", ")) };
        let mut out = vec![format!("*{} on hold.* {why}", count(fixes.len(), "automatic change"))];
        for (p, rows) in &per_field {
            let sample: Vec<String> = rows.iter().take(3).map(|f| format!("\"{}\" to \"{}\"", safe(&f.from), safe(&f.to))).collect();
            out.push(format!("• {p}: {} of {}, for example {}", rows.len(), filled[p], sample.join("; ")));
        }
        out.extend([String::new(), "Write them?".into()]);
        out.join("\n")
    });
    let seen: HashSet<(&str, &str)> = data.records.iter().map(|r| (r.kind.as_str(), r.id.as_str())).collect();
    let solved: Vec<&Issue> = data.known.iter().filter(|i| seen.contains(&(i.kind.as_str(), i.id.as_str())) && !found.iter().any(|f| f.issue == **i)).collect();
    let new_issues: Vec<&Issue> = fresh.iter().map(|f| &f.issue).collect();
    Ok(json!({ "fixes": fixes, "conflicts": conflicts, "newIssues": new_issues, "messages": messages, "hold": hold, "solved": solved }))
}

// Act

/// Writes only the fields that still hold the value that was checked. Returns how many.
fn write_fixes(k: &mut Kit, now: &Value, fixes: &[Value]) -> Result<usize> {
    let (mut batches, mut current) = (vec![], HashMap::new());
    for (kind, ..) in KINDS {
        let (mut ids, mut fields): (Vec<&str>, Vec<&str>) = (vec![], vec![]);
        for f in fixes.iter().filter(|f| f["kind"] == kind) {
            if !ids.contains(&text(f, "id")) { ids.push(text(f, "id")); }
            if !fields.contains(&text(f, "field")) { fields.push(text(f, "field")); }
        }
        for chunk in ids.chunks(100) {
            let inputs: Vec<Value> = chunk.iter().map(|i| json!({ "id": i })).collect();
            let req = Req { body: Some(json!({ "properties": fields, "inputs": inputs })), auth: AUTH, item: Some(batches.len()), ..Default::default() };
            let found = k.fetch("Read current values", "POST", &format!("{HUBSPOT}/objects/2026-09/{kind}/batch/read"), req)?;
            for r in list(&found, "results")? { current.insert((kind, word(&r["id"])), r["properties"].clone()); }
            batches.push((kind, chunk.to_vec()));
        }
    }
    let keep: Vec<&Value> = fixes.iter().filter(|f| current.get(&(text(f, "kind"), word(&f["id"]))).is_some_and(|p| p[text(f, "field")] == f["from"])).collect();
    k.sql_write("Record the fixes", FIXES_SQL, &[json!(json!(keep).to_string()), now.clone()])?; // old values are saved before anything is written
    for (kind, ids) in batches {
        let inputs: Vec<Value> = ids.iter().filter_map(|id| {
            let properties: Map<String, Value> = keep.iter().filter(|f| f["kind"] == kind && f["id"] == *id).map(|f| (text(f, "field").into(), f["to"].clone())).collect();
            (!properties.is_empty()).then(|| json!({ "id": id, "properties": properties }))
        }).collect();
        if !inputs.is_empty() { k.send("Write the fixes", "POST", &format!("{HUBSPOT}/objects/2026-09/{kind}/batch/update"), Req { body: Some(json!({ "inputs": inputs })), auth: AUTH, ..Default::default() })?; }
    }
    Ok(keep.len())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (channel, admins) = (k.setting("CHANNEL", "#crm-quality"), k.setting("ADMIN_CHANNEL", "#revops"));
    let (fixes, conflicts) = (list(out, "fixes")?, list(out, "conflicts")?);
    let go = !fixes.is_empty() && (out["hold"].is_null() || k.approval("Ask the CRM admin", &admins, text(out, "hold"))?);
    let written = if go { write_fixes(k, &input["now"], fixes)? } else { 0 };
    for m in list(out, "messages")? { k.slack("Tell record owners", if m["ownerId"].is_null() { &admins } else { &channel }, text(m, "text"))?; }
    let mut lines = vec!["*Another tool or person undoes these fixes.* They are left alone until the source is corrected.".to_string()];
    for (i, c) in conflicts.iter().enumerate() {
        let (kind, id, field) = (text(c, "kind"), text(c, "id"), text(c, "field"));
        let history = k.fetch("Read who changed it back", "GET", &format!("{HUBSPOT}/objects/2026-09/{kind}/{id}?propertiesWithHistory={field}"), Req { auth: AUTH, item: Some(i), ..Default::default() })?;
        let change = &history["propertiesWithHistory"][field][0];
        lines.push(format!("{} Changed by {}{}{}.", text(c, "line"), filled(&change["sourceType"]).unwrap_or("an unknown source"),
            filled(&change["sourceId"]).map(|s| format!(" ({s})")).unwrap_or_default(), filled(&change["timestamp"]).and_then(|t| t.get(..10)).map(|t| format!(" on {t}")).unwrap_or_default()));
    }
    if !conflicts.is_empty() { k.slack("Report conflicts", &admins, &lines.join("\n"))?; }
    k.sql_write("Save new issues", ISSUES_SQL, &[json!(out["newIssues"].to_string())])?;
    k.sql_write("Clear solved issues", SOLVED_SQL, &[json!(out["solved"].to_string())])?;
    let records = list(input, "records")?.len();
    k.sql_write("Save run", RUN_SQL, &[input["until"].clone(), json!(records), json!(written), json!(!out["hold"].is_null()), json!(conflicts.len())])?; // last, so a failed run is repeated
    Ok(())
}

adesk::automation!(build_input, run, act);
