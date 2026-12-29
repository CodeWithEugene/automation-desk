//! Customer record matching across systems. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, Kit, Req, Result, Value};
use std::collections::{HashMap, HashSet};

const NEW_SQL: &str = "SELECT s.record_id AS id, s.source, unaccent(s.given_name) AS given, unaccent(s.family_name) AS family, s.email, s.phone, s.birth_date::text AS \"birthDate\", s.postcode FROM source_customers s WHERE NOT EXISTS (SELECT 1 FROM customer_links l WHERE l.record_id = s.record_id) AND NOT EXISTS (SELECT 1 FROM match_reviews r WHERE r.record_id = s.record_id AND r.closed_at IS NULL) ORDER BY s.record_id LIMIT $1::int";
const CANDIDATE_SQL: &str = "WITH n AS (SELECT lower(x->>'email') AS email, right(regexp_replace(coalesce(x->>'phone',''), '[^0-9]', '', 'g'), 9) AS phone, lower(x->>'postcode') AS postcode, lower(left(x->>'family', 1)) AS initial, x->>'birthDate' AS born FROM json_array_elements($1::json) x) SELECT c.customer_id AS id, unaccent(c.given_name) AS given, unaccent(c.family_name) AS family, c.email, c.phone, c.birth_date::text AS \"birthDate\", c.postcode FROM customers c WHERE EXISTS (SELECT 1 FROM n WHERE lower(c.email) = n.email OR (length(n.phone) = 9 AND right(regexp_replace(coalesce(c.phone,''), '[^0-9]', '', 'g'), 9) = n.phone) OR (lower(c.postcode) = n.postcode AND lower(left(unaccent(c.family_name), 1)) = n.initial) OR c.birth_date::text = n.born) ORDER BY c.customer_id";
const LINK_SQL: &str = "INSERT INTO customer_links (record_id, customer_id, score, method) VALUES ($1, $2, $3::int, $4) ON CONFLICT (record_id) DO NOTHING RETURNING record_id";
const CUSTOMER_SQL: &str = "INSERT INTO customers (customer_id, given_name, family_name, email, phone, birth_date, postcode) VALUES ('C-' || $1, $2, $3, nullif($4, ''), nullif($5, ''), nullif($6, '')::date, nullif($7, '')) ON CONFLICT (customer_id) DO UPDATE SET customer_id = excluded.customer_id RETURNING customer_id";
const NEW_LINK_SQL: &str = "INSERT INTO customer_links (record_id, customer_id, score, method) VALUES ($1, 'C-' || $1, 0, 'new') ON CONFLICT (record_id) DO NOTHING RETURNING record_id";

fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn int(v: &Value) -> i64 { v.as_i64().unwrap_or(0) }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let size = k.setting_json("BATCH_SIZE", json!(200))?;
    let records = k.sql_rows("Read new records", NEW_SQL, &[size])?;
    let candidates = k.sql_rows("Find candidates", CANDIDATE_SQL, &[json!(records.to_string())])?;
    let rejected = k.sql_rows("Read rejected pairs", "SELECT record_id AS \"recordId\", customer_id AS \"masterId\" FROM match_reviews WHERE decision = 'rejected'", &[])?;
    let decisions = k.sql_rows("Read steward decisions", "SELECT review_id AS \"reviewId\", record_id AS \"recordId\", customer_id AS \"masterId\", score, decision = 'approved' AS approved FROM match_reviews WHERE closed_at IS NULL AND decision IS NOT NULL ORDER BY review_id", &[])?;
    let waiting = k.sql_rows("Read open reviews", "SELECT review_id AS \"reviewId\", record_id AS \"recordId\", to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS \"createdAt\" FROM match_reviews WHERE closed_at IS NULL AND decision IS NULL ORDER BY review_id", &[])?;
    let settings = json!({ "autoScore": k.setting_json("AUTO_SCORE", json!(18))?, "reviewScore": k.setting_json("REVIEW_SCORE", json!(9))?, "margin": k.setting_json("MARGIN", json!(4))?,
        "sharedAt": k.setting_json("SHARED_AT", json!(3))?, "remindDays": k.setting_json("REMIND_DAYS", json!(3))? });
    Ok(json!({ "now": k.now(), "records": records, "candidates": candidates, "rejected": rejected, "decisions": decisions, "waiting": waiting, "settings": settings }))
}

// Decide

struct Person { id: String, fields: [String; 6] }
const FIELDS: [&str; 6] = ["email", "phone", "family", "given", "birthDate", "postcode"];

fn clean(v: &Value) -> String { text(v).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect() }

fn person(p: &Value) -> Person {
    let digits: String = text(&p["phone"]).chars().filter(char::is_ascii_digit).collect();
    let phone = if digits.len() >= 9 { digits[digits.len() - 9..].to_string() } else { String::new() };
    Person { id: text(&p["id"]).into(), fields: [text(&p["email"]).trim().to_lowercase(), phone, clean(&p["family"]), clean(&p["given"]), text(&p["birthDate"]).into(), clean(&p["postcode"])] }
}

/// A single letter added, dropped, changed or swapped with its neighbour.
fn one_typo(a: &str, b: &str) -> bool {
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let short = x.len().min(y.len());
    if short < 4 || x.len().abs_diff(y.len()) > 1 { return false; }
    let i = x.iter().zip(&y).take_while(|(p, q)| p == q).count();
    let rest = |p: usize, q: usize| x.get(p..).unwrap_or(&[]) == y.get(q..).unwrap_or(&[]);
    rest(i + 1, i + 1) || rest(i + 1, i) || rest(i, i + 1) || (i + 1 < short && x[i] == y[i + 1] && x[i + 1] == y[i] && rest(i + 2, i + 2))
}

fn initial(a: &str, b: &str) -> bool { a.chars().count() == 1 && b.starts_with(a) }

/// Day and month swapped, or one digit wrong.
fn near_date(a: &str, b: &str) -> bool {
    if a.len() != 10 || b.len() != 10 || !a.is_ascii() || !b.is_ascii() { return false; }
    if a[..4] == b[..4] && a[5..7] == b[8..] && a[8..] == b[5..7] { return true; }
    a.chars().zip(b.chars()).filter(|(x, y)| x != y).count() == 1
}

struct Scored { id: String, points: i64, agree: Vec<&'static str>, differ: Vec<&'static str> }

/// Points are log2 likelihood ratios, rounded to whole numbers. Missing values count neither way.
fn score(a: &Person, b: &Person, shared: &HashSet<(usize, String)>) -> Scored {
    let mut s = Scored { id: b.id.clone(), points: 0, agree: vec![], differ: vec![] };
    for (i, (yes, near, no)) in [(10, 0, -2), (7, 0, -1), (5, 3, -4), (3, 2, -5), (8, 3, -8), (3, 0, -1)].into_iter().enumerate() {
        let (x, y) = (&a.fields[i], &b.fields[i]);
        if x.is_empty() || y.is_empty() || shared.contains(&(i, x.clone())) || shared.contains(&(i, y.clone())) { continue; }
        let close = match i { 2 => one_typo(x, y), 3 => one_typo(x, y) || initial(x, y) || initial(y, x), 4 => near_date(x, y), _ => false };
        if x == y { s.points += yes; s.agree.push(FIELDS[i]); } else if close { s.points += near; } else { s.points += no; s.differ.push(FIELDS[i]); }
    }
    s
}

/// Things that stop an automatic link whatever the score.
fn blockers(s: &Scored) -> Vec<String> {
    let mut out = vec![];
    if s.differ.contains(&"birthDate") { out.push("birth dates differ".to_string()); }
    if s.differ.contains(&"given") { out.push("first names differ".into()); }
    if !s.agree.iter().any(|f| ["email", "phone", "birthDate"].contains(f)) { out.push("no email, phone or birth date in common".into()); }
    out
}

fn run(data: Value) -> Result<Value> {
    let cfg = &data["settings"];
    let (auto, review, margin) = (int(&cfg["autoScore"]), int(&cfg["reviewScore"]), int(&cfg["margin"]));
    let masters: Vec<Person> = list(&data["candidates"]).iter().map(person).collect();
    let mut seen: HashMap<(usize, String), i64> = HashMap::new();
    for m in &masters { for i in 0..2 { if !m.fields[i].is_empty() { *seen.entry((i, m.fields[i].clone())).or_default() += 1; } } }
    let shared: HashSet<(usize, String)> = seen.into_iter().filter(|(_, n)| *n >= int(&cfg["sharedAt"])).map(|(k, _)| k).collect();
    let no: HashSet<(&str, &str)> = list(&data["rejected"]).iter().map(|r| (text(&r["recordId"]), text(&r["masterId"]))).collect();
    let (mut links, mut created, mut reviews, mut held, mut duplicates, mut closed) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    let mut settled: HashSet<String> = list(&data["waiting"]).iter().map(|w| text(&w["recordId"]).into()).collect();
    for d in list(&data["decisions"]) {
        let approved = d["approved"] == true;
        closed.push(json!({ "reviewId": d["reviewId"], "outcome": if approved { "linked" } else { "rejected" } }));
        if approved {
            links.push(json!({ "recordId": d["recordId"], "masterId": d["masterId"], "score": d["score"], "method": "steward" }));
            settled.insert(text(&d["recordId"]).into());
        }
    }
    let mut fresh: Vec<Person> = vec![];
    for raw in list(&data["records"]) {
        if !settled.insert(text(&raw["id"]).into()) { continue; }
        let r = person(raw);
        let id = r.id.clone();
        if r.fields[2].is_empty() || [0, 1, 4].iter().all(|&i| r.fields[i].is_empty()) {
            held.push(json!({ "recordId": id, "why": "too little to match: needs a family name and an email, phone or birth date" }));
            continue;
        }
        let mut ranked: Vec<Scored> = masters.iter().filter(|m| !no.contains(&(id.as_str(), m.id.as_str()))).map(|m| score(&r, m, &shared)).collect();
        ranked.sort_by(|a, b| b.points.cmp(&a.points).then_with(|| a.id.cmp(&b.id)));
        if let Some(best) = ranked.first().filter(|b| b.points >= review) {
            let mut why = blockers(best);
            if let Some(next) = ranked.get(1) {
                if next.points >= review && best.points - next.points < margin { why.push(format!("{} scores almost as high ({})", next.id, next.points)); }
                if next.points >= auto && best.points >= auto { duplicates.push(json!({ "first": best.id, "second": next.id, "recordId": id })); }
            }
            if best.points < auto { why.insert(0, format!("score {} is below {auto}", best.points)); }
            if why.is_empty() { links.push(json!({ "recordId": id, "masterId": best.id, "score": best.points, "method": "auto" })); }
            else { reviews.push(json!({ "recordId": id, "masterId": best.id, "score": best.points, "why": why.join("; ") })); }
            continue;
        }
        if let Some(twin) = fresh.iter().find(|o| score(&r, o, &shared).points >= review) {
            held.push(json!({ "recordId": id, "why": format!("looks like {}, which is being created in this run", twin.id) }));
            continue;
        }
        created.push(json!({ "recordId": id, "given": text(&raw["given"]), "family": text(&raw["family"]), "email": r.fields[0], "phone": text(&raw["phone"]),
            "birthDate": text(&raw["birthDate"]), "postcode": text(&raw["postcode"]) }));
        fresh.push(r);
    }
    let now = DateTime::parse_from_rfc3339(text(&data["now"]))?;
    let mut overdue = vec![];
    for w in list(&data["waiting"]) {
        let days = (now - DateTime::parse_from_rfc3339(text(&w["createdAt"]))?).num_seconds().div_euclid(86400);
        if days >= int(&cfg["remindDays"]) { overdue.push(json!({ "reviewId": w["reviewId"], "recordId": w["recordId"], "days": days })); }
    }
    let message = format!("Customer matching: {} linked, {} new, {} for review, {} held.", links.len(), created.len(), reviews.len(), held.len());
    let mut lines = vec![message.clone()];
    lines.extend(reviews.iter().map(|x| format!("- review {} against {} (score {}): {}", text(&x["recordId"]), text(&x["masterId"]), x["score"], text(&x["why"]))));
    lines.extend(held.iter().map(|x| format!("- held {}: {}", text(&x["recordId"]), text(&x["why"]))));
    lines.extend(duplicates.iter().map(|x| format!("- {} and {} may be the same customer", text(&x["first"]), text(&x["second"]))));
    let counts = json!({ "linked": links.len(), "created": created.len(), "review": reviews.len(), "held": held.len() });
    Ok(json!({ "links": links, "created": created, "reviews": reviews, "held": held, "duplicates": duplicates, "closed": closed, "overdue": overdue,
        "counts": counts, "needsStewards": lines.len() > 1, "stewardText": lines.join("\n"), "message": message }))
}

// Act

fn pick(x: &Value, keys: &[&str]) -> Vec<Value> { keys.iter().map(|k| x[*k].clone()).collect() }

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    for x in list(&out["links"]) { k.sql_write("Write link", LINK_SQL, &pick(x, &["recordId", "masterId", "score", "method"]))?; }
    for x in list(&out["created"]) {
        k.sql_write("Create customer and link", CUSTOMER_SQL, &pick(x, &["recordId", "given", "family", "email", "phone", "birthDate", "postcode"]))?;
        k.sql_write("Link new customer", NEW_LINK_SQL, &pick(x, &["recordId"]))?;
    }
    for x in list(&out["closed"]) { k.sql_write("Close applied review", "UPDATE match_reviews SET closed_at = now(), outcome = $2 WHERE review_id = $1 RETURNING review_id", &pick(x, &["reviewId", "outcome"]))?; }
    for x in list(&out["reviews"]) { k.sql_write("Queue for review", "INSERT INTO match_reviews (record_id, customer_id, score, why) VALUES ($1, $2, $3::int, $4) RETURNING review_id", &pick(x, &["recordId", "masterId", "score", "why"]))?; }
    if out["needsStewards"] == true {
        let channel = k.setting("STEWARD_CHANNEL", "#data-stewards");
        k.slack("Tell stewards", &channel, text(&out["stewardText"]))?;
    }
    for x in list(&out["duplicates"]) {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
            "summary": format!("Possible duplicate customers {} and {}", text(&x["first"]), text(&x["second"])),
            "description": format!("Source record {} matches both above the automatic threshold. Merge them by hand if they are one person.", text(&x["recordId"])) } });
        k.send("Open duplicate task", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    let overdue = list(&out["overdue"]);
    if !overdue.is_empty() {
        let body = overdue.iter().map(|o| format!("{} has waited {} days (review {})", text(&o["recordId"]), o["days"], o["reviewId"].as_str().map_or_else(|| o["reviewId"].to_string(), String::from))).collect::<Vec<_>>().join("\n");
        let to = k.setting("LEAD_EMAIL", "data-lead@example.com");
        k.gmail("Email data lead", &to, &format!("{} customer match review(s) are overdue", overdue.len()), &body)?;
    }
    let mut row = vec![data["now"].clone()];
    row.extend(pick(&out["counts"], &["linked", "created", "review", "held"]));
    k.sql_write("Log run", "INSERT INTO match_runs (ran_at, linked, created, review, held) VALUES ($1::timestamptz, $2::int, $3::int, $4::int, $5::int) RETURNING ran_at", &row)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
