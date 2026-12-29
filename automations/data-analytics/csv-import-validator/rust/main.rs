//! CSV import validator with row quarantine. See ../README.md.
use adesk::{json, round, Kit, Req, Result, Value};
use std::collections::{HashMap, HashSet};

const REJECT_COLUMNS: [&str; 6] = ["fileId", "fileName", "line", "column", "value", "problem"];
const FIND: &str = "SELECT status, file_name FROM csv_imports WHERE dataset = $1 AND md5 = $2 AND status = 'loaded' LIMIT 1";
const SIZES: &str = "SELECT total_rows::int AS total_rows FROM csv_imports WHERE dataset = $1 AND status = 'loaded' ORDER BY created_at DESC LIMIT 5";
const KEYS: &str = "SELECT record_key FROM imported_records WHERE dataset = $1 AND strpos(lower($2), split_part(record_key, '|', 1)) > 0";
const LOAD: &str = "INSERT INTO imported_records (dataset, record_key, data, file_id) SELECT $1, r->>'key', r->'data', $2 FROM jsonb_array_elements($3::jsonb) AS r ON CONFLICT (dataset, record_key) DO NOTHING RETURNING record_key";
const RECORD: &str = "INSERT INTO csv_imports (file_id, dataset, md5, file_name, status, total_rows, loaded_rows, reasons, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING file_id";

fn text(v: &Value) -> String { v.as_str().map_or_else(|| if v.is_null() { "null".into() } else { v.to_string() }, str::to_string) }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn drive(k: &Kit, id: &str) -> String { k.setting("DRIVE_API", "https://www.googleapis.com/drive/v3") + "/files/" + id }

fn build_input(k: &mut Kit) -> Result<Value> {
    let event = k.event("Upload webhook")?;
    let now = k.now();
    let (dataset, uploader, file_id) = (text(&event["dataset"]), text(&event["uploader"]), text(&event["fileId"]));
    if !(5..=100).contains(&file_id.len()) || !file_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') { return Err("fileId is not a Drive file ID".into()); }
    let url = drive(k, &file_id);
    let auth = Some("bearer:GOOGLE_ACCESS_TOKEN");
    let info = k.fetch("Get file details", "GET", &url, Req { query: &[("fields", "id,name,md5Checksum,size")], auth, ..Default::default() })?;
    let file = json!({ "id": file_id, "name": info["name"], "md5": info["md5Checksum"], "dataset": dataset, "uploader": uploader });
    let name = text(&info["name"]);
    let limit = k.setting_json("MAX_BYTES", json!(5_000_000))?.as_u64().unwrap_or(0);
    if text(&info["size"]).parse::<u64>()? > limit {
        k.gmail("Refuse large file", &uploader, &format!("Not imported: {name}"), "The file is larger than the import limit. Split it into smaller files and upload them again.")?;
        k.stop("The file is too large");
    }
    if !list(&k.sql_rows("Find earlier import", FIND, &[json!(dataset), file["md5"].clone()])?).is_empty() {
        k.sql_write("Record duplicate", RECORD, &[json!(file_id), json!(dataset), file["md5"].clone(), json!(name), json!("duplicate"), json!(0), json!(0), json!("Same content was already loaded"), json!(now)])?;
        k.gmail("Tell uploader duplicate", &uploader, &format!("Already imported: {name}"), &format!("A file with exactly this content was already loaded into {dataset}. Nothing was changed."))?;
        k.stop("This content was already loaded");
    }
    let sheet_id = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let contract = k.sheet_rows("Read contract", &sheet_id, "Contracts")?;
    let sizes = k.sql_rows("Read recent sizes", SIZES, &[json!(dataset)])?;
    let download = k.fetch("Download file", "GET", &url, Req { query: &[("alt", "media")], auth, ..Default::default() })?;
    let content = text(&download["data"]);
    let keys = k.sql_rows("Find existing keys", KEYS, &[json!(dataset), json!(content)])?;
    let yes = |v: &Value| text(v).trim().to_lowercase() == "yes";
    let number = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()));
    let split = |v: &Value| text(v).split('|').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let contract: Vec<Value> = list(&contract).iter().filter(|c| c["dataset"] == *dataset).map(|c| json!({ "column": c["column"], "aliases": split(&c["aliases"]), "type": c["type"],
        "required": yes(&c["required"]), "unique": yes(&c["unique"]), "allowed": split(&c["allowed"]), "min": number(&c["min"]), "max": number(&c["max"]) })).collect();
    let existing: Vec<&Value> = list(&keys).iter().map(|r| &r["record_key"]).filter(|v| !v.is_null()).collect();
    let previous: Vec<&Value> = list(&sizes).iter().map(|r| &r["total_rows"]).filter(|v| !v.is_null()).collect();
    Ok(json!({ "now": now, "file": file, "text": content, "contract": contract, "existingKeys": existing, "previousRows": previous, "settings": {
        "maxRows": k.setting_json("MAX_ROWS", json!(50000))?, "maxBadPct": k.setting_json("MAX_BAD_PCT", json!(10))?,
        "rejectBadPct": k.setting_json("REJECT_BAD_PCT", json!(40))?, "sizeDropPct": k.setting_json("SIZE_DROP_PCT", json!(50))? } }))
}

// Decide

fn normalise(s: &str) -> String {
    s.to_lowercase().split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit())).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_")
}

/// Comma, semicolon or tab: whichever appears most often outside quotes in the header line.
fn delimiter_of(text: &str) -> char {
    let (mut counts, mut quoted) = ([(',', 0), (';', 0), ('\t', 0)], false);
    for c in text.chars() {
        if c == '"' { quoted = !quoted; }
        else if !quoted && (c == '\n' || c == '\r') { break; }
        else if !quoted { for d in &mut counts { if d.0 == c { d.1 += 1; } } }
    }
    counts.iter().fold(counts[0], |best, d| if d.1 > best.1 { *d } else { best }).0
}

/// RFC 4180: quoted fields may hold delimiters, line breaks and doubled quotes.
fn parse(text: &str, delimiter: char) -> (Vec<Vec<String>>, bool) {
    let (mut records, mut record, mut field, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c != '"' { field.push(c); }
            else if chars.next_if_eq(&'"').is_some() { field.push('"'); }
            else { quoted = false; }
        } else if c == '"' && field.is_empty() { quoted = true; }
        else if c == delimiter { record.push(std::mem::take(&mut field)); }
        else if c == '\n' || c == '\r' {
            if c == '\r' { chars.next_if_eq(&'\n'); }
            record.push(std::mem::take(&mut field));
            records.push(std::mem::take(&mut record));
        } else { field.push(c); }
    }
    if !field.is_empty() || !record.is_empty() { record.push(field); records.push(record); }
    (records, quoted)
}

fn digits(s: &str, min: usize, max: usize) -> bool { (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) }

fn real_date(v: &str) -> bool {
    let p: Vec<&str> = v.split('-').collect();
    if p.len() != 3 || !digits(p[0], 4, 4) || !digits(p[1], 2, 2) || !digits(p[2], 2, 2) { return false; }
    let [y, m, d] = [0, 1, 2].map(|i| p[i].parse::<u32>().unwrap_or(0));
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    (1..=12).contains(&m) && d >= 1 && d <= [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m as usize - 1]
}

fn check(column: &Value, raw: &str, delimiter: char) -> std::result::Result<Value, String> {
    let v = raw.trim();
    let kind = column["type"].as_str().unwrap_or_default();
    if v.is_empty() { return if column["required"] == true { Err("is required".into()) } else { Ok(Value::Null) }; }
    if kind == "integer" || kind == "decimal" {
        let body = v.strip_prefix('-').unwrap_or(v);
        let comma = kind == "decimal" && delimiter == ';' && body.split_once(',').is_some_and(|(a, b)| digits(a, 1, 99) && digits(b, 1, 99));
        let t = if comma { v.replacen(',', ".", 1) } else { v.to_string() };
        let body = t.strip_prefix('-').unwrap_or(&t);
        let ok = if kind == "integer" { digits(body, 1, 15) } else { body.split_once('.').map_or_else(|| digits(body, 1, 12), |(a, b)| digits(a, 1, 12) && digits(b, 1, 6)) };
        if !ok { return Err(if kind == "integer" { "is not a whole number" } else { "is not a plain number" }.into()); }
        let n: f64 = t.parse().map_err(|_| "is not a plain number".to_string())?;
        if let Some(min) = column["min"].as_f64().filter(|m| n < *m) { return Err(format!("is below the minimum {min}")); }
        if let Some(max) = column["max"].as_f64().filter(|m| n > *m) { return Err(format!("is above the maximum {max}")); }
        return Ok(if n.fract() == 0.0 { json!(n as i64) } else { json!(n) });
    }
    if kind == "date" { return if real_date(v) { Ok(json!(v)) } else { Err("is not a real date written YYYY-MM-DD".into()) }; }
    if kind == "phone" {
        let body = v.strip_prefix('+').unwrap_or(v);
        return if (7..=20).contains(&body.len()) && body.chars().all(|c| c.is_ascii_digit() || " ()-".contains(c)) { Ok(json!(v)) } else { Err("is not a phone number".into()) };
    }
    let allowed: Vec<&str> = list(&column["allowed"]).iter().filter_map(Value::as_str).collect();
    if !allowed.is_empty() {
        return allowed.iter().find(|a| a.to_lowercase() == v.to_lowercase()).map(|a| json!(a)).ok_or_else(|| format!("is not one of {}", allowed.join(", ")));
    }
    if v.starts_with(['=', '+', '-', '@']) { return Err("starts like a spreadsheet formula".into()); }
    if kind == "email" {
        let ok = !v.contains(' ') && v.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.contains('@') && b.char_indices().any(|(i, c)| c == '.' && i > 0 && i + 1 < b.len()));
        return if ok { Ok(json!(v.to_lowercase())) } else { Err("is not an email address".into()) };
    }
    Ok(json!(v))
}

fn median(values: &[f64]) -> f64 {
    let mut s = values.to_vec();
    s.sort_by(f64::total_cmp);
    let half = s.len() / 2;
    if s.len() % 2 == 1 { s[half] } else { (s[half - 1] + s[half]) / 2.0 }
}

struct Row { line: usize, data: Map, key: String }
type Map = adesk::Map<String, Value>;

fn problem(line: usize, column: &str, value: &str, problem: String) -> Value { json!({ "line": line, "column": column, "value": value.chars().take(80).collect::<String>(), "problem": problem }) }

fn run(data: Value) -> Result<Value> {
    let (file, contract, cfg) = (&data["file"], list(&data["contract"]), &data["settings"]);
    let raw = data["text"].as_str().ok_or("no text")?;
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let delimiter = delimiter_of(clean);
    let mut errors: Vec<String> = vec![];
    if clean.contains('\u{fffd}') { errors.push("the file is not valid UTF-8".into()); }
    let (records, unterminated) = parse(clean, delimiter);
    if unterminated { errors.push("a quoted field is never closed".into()); }
    if contract.is_empty() { errors.push(format!("there is no contract for dataset {}", text(&file["dataset"]))); }
    let header: &[String] = records.first().map_or(&[], Vec::as_slice);

    let (mut mapping, mut ignored, mut used) = (vec![], vec![], HashSet::new());
    let mut header_errors = vec![];
    for (i, name) in header.iter().enumerate() {
        let key = normalise(name);
        let column = contract.iter().find(|c| normalise(&text(&c["column"])) == key || list(&c["aliases"]).iter().any(|a| normalise(&text(a)) == key));
        let Some(column) = column else { if !key.is_empty() { ignored.push(name.trim().to_string()); } continue };
        let target = text(&column["column"]);
        if !used.insert(target.clone()) { header_errors.push(format!("two headers map to {target}")); }
        mapping.push((i, target, column));
    }
    for c in contract {
        if (c["required"] == true || c["unique"] == true) && !used.contains(&text(&c["column"])) { header_errors.push(format!("required column {} is missing", text(&c["column"]))); }
    }
    if !contract.is_empty() { errors.extend(header_errors); }
    let body: Vec<(usize, &Vec<String>)> = records.iter().enumerate().skip(1).filter(|(_, f)| f.iter().any(|x| !x.trim().is_empty())).map(|(i, f)| (i + 1, f)).collect();
    if body.is_empty() { errors.push("the file has no data rows".into()); }
    let max_rows = cfg["maxRows"].as_f64().unwrap_or(0.0);
    if body.len() as f64 > max_rows { errors.push(format!("the file has {} rows, the limit is {max_rows}", body.len())); }

    let (mut rejected, mut parsed): (Vec<Value>, Vec<Row>) = (vec![], vec![]);
    if errors.is_empty() {
        let keys: Vec<String> = contract.iter().filter(|c| c["unique"] == true).map(|c| text(&c["column"])).collect();
        for &(line, fields) in &body {
            if fields.len() != header.len() { rejected.push(problem(line, "", "", format!("has {} fields, the header has {}", fields.len(), header.len()))); continue; }
            let (mut values, mut problems) = (Map::new(), vec![]);
            for (i, target, column) in &mapping {
                match check(column, &fields[*i], delimiter) {
                    Ok(v) => { values.insert(target.clone(), v); }
                    Err(p) => problems.push(problem(line, target, &fields[*i], p)),
                }
            }
            if !problems.is_empty() { rejected.append(&mut problems); continue; }
            let key = if keys.is_empty() { format!("{}:{line}", text(&file["id"])) } else { keys.iter().map(|k| text(values.get(k).unwrap_or(&Value::Null)).to_lowercase()).collect::<Vec<_>>().join("|") };
            parsed.push(Row { line, data: values, key });
        }
    }

    let (mut order, mut groups): (Vec<&str>, HashMap<&str, Vec<&Row>>) = (vec![], HashMap::new());
    for row in &parsed {
        if !groups.contains_key(row.key.as_str()) { order.push(&row.key); }
        groups.entry(&row.key).or_default().push(row);
    }
    let known: HashSet<String> = list(&data["existingKeys"]).iter().map(|k| text(k).to_lowercase()).collect();
    let mut rows: Vec<Value> = vec![];
    for key in order {
        let copies = &groups[key];
        let same = copies.iter().all(|c| c.data == copies[0].data);
        for (i, row) in copies.iter().enumerate() {
            let why = if known.contains(key) { Some("is already in the table".to_string()) } else if !same { Some("repeats a key with different values".into()) } else if i > 0 { Some(format!("repeats line {}", copies[0].line)) } else { None };
            match why { Some(p) => rejected.push(problem(row.line, "key", key, p)), None => rows.push(json!({ "key": key, "data": row.data })) }
        }
    }
    rejected.sort_by_key(|r| r["line"].as_u64());

    let total = body.len();
    let bad = if errors.is_empty() { rejected.iter().map(|r| r["line"].as_u64()).collect::<HashSet<_>>().len() } else { total };
    let pct = if total > 0 { round(bad as f64 / total as f64 * 100.0, 1) } else { 0.0 };
    let (max_bad, reject_bad) = (cfg["maxBadPct"].as_f64().unwrap_or(0.0), cfg["rejectBadPct"].as_f64().unwrap_or(0.0));
    let mut reasons = errors.clone();
    let status = if !errors.is_empty() { "reject" }
        else if rows.is_empty() { reasons.push("no row passed the checks".into()); "reject" }
        else if pct > reject_bad { reasons.push(format!("{pct}% of rows failed, above {reject_bad}%")); "reject" }
        else {
            if pct > max_bad { reasons.push(format!("{pct}% of rows failed, above {max_bad}%")); }
            let previous: Vec<f64> = list(&data["previousRows"]).iter().filter_map(Value::as_f64).collect();
            if previous.len() >= 3 {
                let usual = median(&previous);
                if (total as f64) < usual * (1.0 - cfg["sizeDropPct"].as_f64().unwrap_or(0.0) / 100.0) { reasons.push(format!("{total} rows against a usual {usual}: the export may be cut off")); }
            }
            if !reasons.is_empty() { "approve" } else if bad > 0 { "partial" } else { "clean" }
        };
    if status == "reject" { rows.clear(); }
    let mut lines: Vec<String> = reasons.iter().map(|r| format!("- {r}")).collect();
    lines.extend(rejected.iter().take(20).map(|r| {
        let (column, value) = (text(&r["column"]), text(&r["value"]));
        let column = if column.is_empty() { column } else { format!(" {column}") };
        let value = if value.is_empty() { value } else { format!(" ({value})") };
        format!("Line {}{column}: {}{value}", r["line"], text(&r["problem"]))
    }));
    if rejected.len() > 20 { lines.push(format!("and {} more, listed in the Rejected sheet", rejected.len() - 20)); }
    for r in &mut rejected { r["fileId"] = file["id"].clone(); r["fileName"] = file["name"].clone(); }
    let message = format!("{} ({}): {total} row(s), {} ready to load, {bad} held back.", text(&file["name"]), text(&file["dataset"]), rows.len());
    let route = if status == "reject" || status == "approve" { status } else { "load" };
    Ok(json!({ "status": status, "route": route, "totalRows": total, "badRows": bad, "badPct": pct, "reasons": reasons, "rows": rows, "rejected": rejected,
        "ignoredColumns": ignored, "message": message, "report": lines.join("\n") }))
}

// Act

fn record(k: &mut Kit, step: &str, status: &str, loaded: usize, reasons: &str, data: &Value, out: &Value) -> Result<()> {
    let f = &data["file"];
    k.sql_write(step, RECORD, &[f["id"].clone(), f["dataset"].clone(), f["md5"].clone(), f["name"].clone(), json!(status), out["totalRows"].clone(), json!(loaded), json!(reasons), data["now"].clone()])?;
    Ok(())
}

fn quarantine(k: &mut Kit, out: &Value) -> Result<()> {
    let id = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append("Append rejected rows", &id, "Rejected", &REJECT_COLUMNS, list(&out["rejected"]))?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let file = &data["file"];
    let (name, uploader, dataset) = (text(&file["name"]), text(&file["uploader"]), text(&file["dataset"]));
    let (message, report) = (text(&out["message"]), text(&out["report"]));
    let reasons = list(&out["reasons"]).iter().map(text).collect::<Vec<_>>().join("; ");
    let channel = k.setting("SLACK_CHANNEL", "#data-imports");
    if out["route"] == "reject" {
        record(k, "Record rejection", "rejected", 0, &reasons, data, out)?;
        quarantine(k, out)?;
        k.gmail("Email rejection", &uploader, &format!("Not imported: {name}"), &format!("{message}\nNothing was loaded.\n\n{report}"))?;
        return Ok(());
    }
    if out["route"] == "approve" && !k.approval("Ask data owner", &channel, &format!("{message}\n\n{report}\n\nLoad the good rows?"))? {
        record(k, "Record refusal", "refused", 0, &reasons, data, out)?;
        k.gmail("Email refusal", &uploader, &format!("Not imported: {name}"), &format!("{message}\nThe data owner declined the load.\n\n{report}"))?;
        return Ok(());
    }
    let loaded = k.sql_write("Load rows", LOAD, &[file["dataset"].clone(), file["id"].clone(), out["rows"].clone()])?;
    let count = list(&loaded).iter().filter(|r| !r["record_key"].is_null()).count();
    let sent = list(&out["rows"]).len();
    quarantine(k, out)?;
    record(k, "Record import", "loaded", count, &reasons, data, out)?;
    if count != sent {
        k.slack("Alert count mismatch", &channel, &format!(":warning: {name}: {sent} rows were sent to {dataset} but {count} were inserted. Another load may have added the same keys."))?;
    }
    k.slack("Post summary", &channel, &format!("{message} Inserted {count}."))?;
    let held = if list(&out["rejected"]).is_empty() { String::new() } else { format!("\n\nRows held back. Fix them and upload only those rows:\n{report}") };
    k.gmail("Email import report", &uploader, &format!("Imported: {name}"), &format!("{message}\nInserted {count} row(s) into {dataset}.{held}"))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
