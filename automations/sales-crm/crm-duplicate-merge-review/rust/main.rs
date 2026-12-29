//! Find duplicate HubSpot contacts, let a person decide, and merge what was approved. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

const DAY: i64 = 86_400_000;
const CONTACTS: &str = "https://api.hubapi.com/crm/v3/objects/contacts";
const AUTH: Option<&str> = Some("bearer:HUBSPOT_TOKEN");
const PROPERTIES: [&str; 13] = ["email", "firstname", "lastname", "phone", "company", "jobtitle", "hubspot_owner_id", "lifecyclestage", "createdate", "num_associated_deals", "hs_email_optout", "hs_merged_object_ids", "customer_number"];
const REVIEW_COLUMNS: [&str; 16] = ["addedAt", "pairKey", "confidence", "score", "keepId", "mergeId", "keep", "merge", "evidence", "warnings", "lost", "keepLink", "mergeLink", "fingerprint", "decision", "decidedBy"];
const RESULT_COLUMNS: [&str; 7] = ["loggedAt", "pairKey", "outcome", "keepId", "mergeId", "decidedBy", "detail"];
const STAGES: [&str; 7] = ["subscriber", "lead", "marketingqualifiedlead", "salesqualifiedlead", "opportunity", "customer", "evangelist"];

#[derive(Deserialize)]
struct Input { now: String, queue: Vec<Queued>, results: Vec<Logged>, records: Vec<Record>, candidates: Vec<Candidate>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Queued { added_at: String, pair_key: String, keep_id: String, merge_id: String, fingerprint: String, decision: String, decided_by: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Logged { pair_key: String, outcome: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record { asked_id: String, contact: Option<Contact> }

#[derive(Deserialize)]
struct Candidate { contact: Contact, lookalikes: Vec<Contact> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contact {
    id: String, email: String, first_name: String, last_name: String, phone: String, company: String, job_title: String, owner_id: String, stage: String, created_at: String, deals: i64, opted_out: bool,
    merge_count: i64, customer_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    portal_id: String, likely_score: i64, possible_score: i64, max_merges: usize, max_proposals: usize, merge_limit: i64, remind_days: i64, gmail_domains: Vec<String>, free_domains: Vec<String>,
    nicknames: HashMap<String, String>,
}

fn ms(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis()) }
fn text(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }).trim().into() }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn digits(s: &str) -> String { let d: String = s.chars().filter(char::is_ascii_digit).collect(); d[d.len().saturating_sub(9)..].into() }
fn domain_of(email: &str) -> &str { email.split('@').nth(1).unwrap_or_default() }
fn slack_safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

// Collect

fn read_contact(c: &Value) -> Value {
    let p = &c["properties"];
    json!({ "id": text(&c["id"]), "email": text(&p["email"]).to_lowercase(), "firstName": text(&p["firstname"]), "lastName": text(&p["lastname"]), "phone": text(&p["phone"]), "company": text(&p["company"]),
        "jobTitle": text(&p["jobtitle"]), "ownerId": text(&p["hubspot_owner_id"]), "stage": text(&p["lifecyclestage"]), "createdAt": p["createdate"], "deals": text(&p["num_associated_deals"]).parse::<i64>().unwrap_or(0),
        "optedOut": p["hs_email_optout"] == "true", "mergeCount": text(&p["hs_merged_object_ids"]).split(';').filter(|x| !x.is_empty()).count(), "customerId": text(&p["customer_number"]) })
}

/// Up to three ways to find the same person. HubSpot joins the groups with OR.
fn search_groups(p: &Value, free: &Value) -> Vec<Value> {
    let (first, last, email, phone) = (text(&p["firstname"]), text(&p["lastname"]), text(&p["email"]).to_lowercase(), digits(&text(&p["phone"])));
    let domain = domain_of(&email);
    let filter = |name: &str, operator: &str, value: &str| json!({ "propertyName": name, "operator": operator, "value": value });
    let mut groups = vec![];
    if !first.is_empty() && !last.is_empty() { groups.push(json!({ "filters": [filter("firstname", "EQ", &first), filter("lastname", "EQ", &last)] })); }
    if !last.is_empty() && !domain.is_empty() && !rows(free).iter().any(|d| d == domain) { groups.push(json!({ "filters": [filter("lastname", "EQ", &last), filter("email", "CONTAINS_TOKEN", &format!("*@{domain}"))] })); }
    if phone.len() == 9 { groups.push(json!({ "filters": [filter("hs_searchable_calculated_phone_number", "CONTAINS_TOKEN", &format!("*{phone}"))] })); }
    groups
}

/// Only "not found" means that a record is gone. Any other failure must stop the run.
fn read_again(k: &mut Kit, i: usize, id: &str) -> Result<Value> {
    let r = k.fetch("Read record again", "GET", &format!("{CONTACTS}/{}", encode(id)), Req { query: &[("properties", &PROPERTIES.join(","))], auth: AUTH, item: Some(i), soft: true, ..Default::default() })?;
    if r["properties"].is_object() { return Ok(read_contact(&r)); }
    if r["category"] == "OBJECT_NOT_FOUND" || text(&r["error"]).contains("returned 404") { return Ok(Value::Null); }
    Err(format!("HubSpot: {r}").into())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, id) = (k.now(), sheet(k));
    let rules = k.setting_json("RULES", json!({ "portalId": "123456", "likelyScore": 65, "possibleScore": 45, "maxMerges": 20, "maxProposals": 25, "mergeLimit": 250, "remindDays": 7, "gmailDomains": ["gmail.com", "googlemail.com"],
        "freeDomains": ["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "icloud.com", "proton.me"],
        "nicknames": { "bob": "robert", "rob": "robert", "bill": "william", "will": "william", "liz": "elizabeth", "beth": "elizabeth", "mike": "michael", "jim": "james", "kate": "katherine", "tom": "thomas",
            "dan": "daniel", "sam": "samuel", "alex": "alexander" } }))?;
    let review = k.sheet_rows("Read review list", &id, "Review")?;
    let logged = k.sheet_rows("Read results", &id, "Results")?;
    let results: Vec<Value> = rows(&logged).iter().filter(|r| !text(&r["pairKey"]).is_empty()).map(|r| json!({ "loggedAt": r["loggedAt"], "pairKey": text(&r["pairKey"]), "outcome": text(&r["outcome"]) })).collect();
    let (mut queue, mut ids): (Vec<Value>, Vec<String>) = (vec![], vec![]);
    for r in rows(&review).iter().filter(|r| !text(&r["pairKey"]).is_empty()) {
        // A row is open until a result is logged at or after the time it was listed.
        let (pair, added) = (text(&r["pairKey"]), ms(&text(&r["addedAt"]))?);
        let mut closed = false;
        for x in results.iter().filter(|x| x["pairKey"] == *pair) { closed |= ms(&text(&x["loggedAt"]))? >= added; }
        if closed { continue; }
        let (decision, by, keep, gone) = (text(&r["decision"]).to_lowercase(), text(&r["decidedBy"]), text(&r["keepId"]), text(&r["mergeId"]));
        if ["merge", "swap"].contains(&decision.as_str()) && !by.is_empty() {
            for i in [&keep, &gone] { if !ids.contains(i) { ids.push(i.clone()); } }
        }
        queue.push(json!({ "addedAt": r["addedAt"], "pairKey": pair, "keepId": keep, "mergeId": gone, "fingerprint": text(&r["fingerprint"]), "decision": decision, "decidedBy": by }));
    }
    let mut records = vec![];
    for (i, id) in ids.iter().enumerate() { records.push(json!({ "askedId": id, "contact": read_again(k, i, id)? })); }

    let since = (ms(&now)? - k.setting_json("LOOK_BACK_DAYS", json!(7))?.as_i64().unwrap_or(7) * DAY).to_string();
    let url = format!("{CONTACTS}/search");
    let body = json!({ "filterGroups": [{ "filters": [{ "propertyName": "createdate", "operator": "GTE", "value": since }] }], "sorts": [{ "propertyName": "createdate", "direction": "DESCENDING" }], "properties": PROPERTIES, "limit": 100 });
    let people = k.fetch("Find new contacts", "POST", &url, Req { body: Some(body), auth: AUTH, ..Default::default() })?;
    let mut candidates = vec![];
    for c in rows(&people["results"]) {
        let groups = search_groups(&c["properties"], &rules["freeDomains"]);
        if groups.is_empty() { continue; }
        let body = json!({ "filterGroups": groups, "properties": PROPERTIES, "limit": 10 });
        let found = k.fetch("Search for lookalikes", "POST", &url, Req { body: Some(body), auth: AUTH, item: Some(candidates.len()), ..Default::default() })?;
        candidates.push(json!({ "contact": read_contact(c), "lookalikes": rows(&found["results"]).iter().filter(|x| x["id"] != c["id"]).map(read_contact).collect::<Vec<_>>() }));
    }
    Ok(json!({ "now": now, "queue": queue, "results": results, "records": records, "candidates": candidates, "settings": rules }))
}

// Decide

fn pair_key(a: &str, b: &str) -> String { if a <= b { format!("{a}|{b}") } else { format!("{b}|{a}") } }
fn full_name(c: &Contact) -> String { format!("{} {}", c.first_name, c.last_name).trim().into() }
fn label(c: &Contact) -> String {
    let or = |v: String, other: &str| if v.is_empty() { other.to_string() } else { v };
    format!("{} <{}>", or(full_name(c), "no name"), or(c.email.clone(), "no email"))
}
fn fields(c: &Contact) -> [(&'static str, String); 7] {
    [("email", c.email.clone()), ("name", full_name(c)), ("phone", c.phone.clone()), ("job title", c.job_title.clone()), ("company", c.company.clone()), ("owner", c.owner_id.clone()), ("customer number", c.customer_id.clone())]
}
fn fingerprint(a: &Contact, b: &Contact) -> String {
    let print = |c: &Contact| format!("{}: {}", c.id, fields(c).map(|f| f.1).join(" / "));
    let (x, y) = if a.id < b.id { (a, b) } else { (b, a) };
    format!("{} || {}", print(x), print(y)).trim().into() // a sheet drops trailing spaces
}

/// The same mailbox written differently: a "+tag" everywhere, and dots at Gmail.
fn mailbox(email: &str, gmail: &[String]) -> String {
    let domain = domain_of(email);
    if domain.is_empty() { return String::new(); }
    let base = email.split(['@', '+']).next().unwrap_or_default();
    if gmail.iter().any(|g| g == domain) { format!("{}@gmail.com", base.replace('.', "")) } else { format!("{base}@{domain}") }
}

fn compare(a: &Contact, b: &Contact, s: &Settings) -> (i64, String) {
    let mut found: Vec<(i64, &str)> = vec![];
    if !a.email.is_empty() && !b.email.is_empty() && mailbox(&a.email, &s.gmail_domains) == mailbox(&b.email, &s.gmail_domains) { found.push((60, "same mailbox")); }
    if digits(&a.phone).len() == 9 && digits(&a.phone) == digits(&b.phone) { found.push((35, "same phone number")); }
    let [f1, l1, f2, l2] = [&a.first_name, &a.last_name, &b.first_name, &b.last_name].map(|x| x.to_lowercase());
    let formal = |n: &String| s.nicknames.get(n).unwrap_or(n).clone();
    let initial = |p: &str, q: &str| p.replacen('.', "", 1).chars().count() == 1 && q.starts_with(p.chars().next().unwrap_or(' '));
    if !l1.is_empty() && !l2.is_empty() {
        if l1 != l2 { found.push((-40, "different last names")); }
        else if !f1.is_empty() && !f2.is_empty() {
            found.push(if f1 == f2 { (30, "same name") }
                else if formal(&f1) == formal(&f2) || initial(&f1, &f2) || initial(&f2, &f1) { (20, "same last name and a matching short first name") }
                else { (-30, "different first names") });
        }
    }
    let [d1, d2] = [a, b].map(|c| domain_of(&c.email)).map(|d| if s.free_domains.iter().any(|f| f == d) { "" } else { d });
    if !d1.is_empty() && !d2.is_empty() { found.push(if d1 == d2 { (20, "same company domain") } else { (-10, "different company domains") }); }
    (found.iter().map(|x| x.0).sum(), found.iter().map(|(points, note)| format!("{note} ({points:+})")).collect::<Vec<_>>().join(", "))
}

fn blocked_because(a: &Contact, b: &Contact, s: &Settings) -> Option<String> {
    if !a.customer_id.is_empty() && !b.customer_id.is_empty() && a.customer_id != b.customer_id {
        return Some(format!("they are two billing customers, {} and {}", (&a.customer_id).min(&b.customer_id), (&a.customer_id).max(&b.customer_id)));
    }
    (a.merge_count + b.merge_count + 1 > s.merge_limit).then(|| format!("HubSpot allows {} merges for one record", s.merge_limit))
}

/// Keep the record with the most to lose. The oldest wins a tie.
fn order<'a>(a: &'a Contact, b: &'a Contact) -> Result<(&'a Contact, &'a Contact)> {
    let value = |c: &Contact| -> Result<_> { Ok((!c.customer_id.is_empty(), STAGES.iter().position(|s| *s == c.stage), c.deals, -ms(&c.created_at)?)) };
    let a_first = match value(a)?.cmp(&value(b)?) { Ordering::Equal => a.id < b.id, o => o == Ordering::Greater };
    Ok(if a_first { (a, b) } else { (b, a) })
}

fn propose(a: &Contact, b: &Contact, now: &str, s: &Settings) -> Result<Value> {
    let (score, evidence) = compare(a, b, s);
    let (keep, gone) = order(a, b)?;
    let lost: Vec<String> = fields(keep).iter().zip(fields(gone)).filter(|((f, k), (_, g))| *f != "email" && !k.is_empty() && !g.is_empty() && k.to_lowercase() != g.to_lowercase()).map(|(_, (f, g))| format!("{f}: {g}")).collect();
    let mut warnings = vec![];
    if !keep.owner_id.is_empty() && !gone.owner_id.is_empty() && keep.owner_id != gone.owner_id { warnings.push("they have different owners".to_string()); }
    if keep.opted_out != gone.opted_out { warnings.push(format!("{} opted out of email, so check consent after the merge", label(if keep.opted_out { keep } else { gone }))); }
    if keep.deals > 0 && gone.deals > 0 { warnings.push(format!("both have deals ({} and {})", keep.deals, gone.deals)); }
    let link = |c: &Contact| format!("https://app.hubspot.com/contacts/{}/record/0-1/{}", s.portal_id, c.id);
    Ok(json!({ "addedAt": now, "pairKey": pair_key(&a.id, &b.id), "confidence": if score >= s.likely_score { "likely" } else { "possible" }, "score": score, "keepId": keep.id, "mergeId": gone.id, "keep": label(keep), "merge": label(gone),
        "evidence": evidence, "warnings": warnings.join("; "), "lost": lost.join("; "), "keepLink": link(keep), "mergeLink": link(gone), "fingerprint": fingerprint(a, b), "decision": "", "decidedBy": "" }))
}

fn run(data: Value) -> Result<Value> {
    let Input { now, queue, results, records, candidates, settings: s } = serde_json::from_value(data)?;
    let live = |id: &str| records.iter().find(|r| r.asked_id == id).and_then(|r| r.contact.as_ref());
    let (mut merges, mut outcomes, mut problems, mut proposals, mut pairs) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut used, mut reopened, mut waiting): (HashSet<&str>, HashSet<&str>, usize) = (HashSet::new(), HashSet::new(), 0);

    for q in queue.iter().filter(|q| !q.decision.is_empty()) {
        if !["merge", "swap", "keep both"].contains(&q.decision.as_str()) { problems.push(format!("{}: \"{}\" is not merge, swap or keep both", q.pair_key, q.decision)); continue; }
        if q.decided_by.is_empty() { problems.push(format!("{}: decidedBy is empty", q.pair_key)); continue; }
        let (keep, gone) = if q.decision == "swap" { (live(&q.merge_id), live(&q.keep_id)) } else { (live(&q.keep_id), live(&q.merge_id)) };
        let (outcome, detail) = match (keep, gone) {
            _ if q.decision == "keep both" => ("kept separate", String::new()),
            (Some(keep), Some(gone)) => {
                if keep.id == gone.id { ("changed", format!("both are already record {}", keep.id)) }
                else if pair_key(&keep.id, &gone.id) != q.pair_key || fingerprint(keep, gone) != q.fingerprint {
                    pairs.push((keep, gone));
                    ("changed", "a record changed after the pair was listed, so it needs a new look".into())
                } else if let Some(block) = blocked_because(keep, gone, &s) { ("blocked", block) }
                // A merge can give the surviving record a new ID, so each record takes part in one merge per run.
                else if merges.len() >= s.max_merges || used.contains(keep.id.as_str()) || used.contains(gone.id.as_str()) { waiting += 1; continue; }
                else {
                    used.extend([keep.id.as_str(), gone.id.as_str()]);
                    let mut saved: Vec<String> = fields(gone).iter().map(|(f, v)| format!("{f}: {v}")).collect();
                    saved.extend([format!("stage: {}", gone.stage), format!("opted out: {}", gone.opted_out), format!("created: {}", gone.created_at)]);
                    merges.push(json!({ "pairKey": q.pair_key, "keepId": keep.id, "mergeId": gone.id, "decidedBy": q.decided_by, "backup": saved.join("\n") }));
                    continue;
                }
            }
            _ => ("changed", "one of the records no longer exists".into()),
        };
        if outcome == "changed" { reopened.insert(&q.pair_key); }
        outcomes.push(json!({ "loggedAt": now, "pairKey": q.pair_key, "outcome": outcome, "keepId": q.keep_id, "mergeId": q.merge_id, "decidedBy": q.decided_by, "detail": detail }));
    }

    // A pair is listed again only if its last result was "changed" or "failed".
    let mut seen: HashSet<String> = results.iter().filter(|r| !["changed", "failed"].contains(&r.outcome.as_str())).map(|r| r.pair_key.clone()).collect();
    seen.extend(queue.iter().filter(|q| !reopened.contains(q.pair_key.as_str())).map(|q| q.pair_key.clone()));
    pairs.extend(candidates.iter().flat_map(|c| c.lookalikes.iter().map(move |other| (&c.contact, other))));
    for (a, b) in pairs {
        let key = pair_key(&a.id, &b.id);
        if a.id == b.id || used.contains(a.id.as_str()) || used.contains(b.id.as_str()) || !seen.insert(key.clone()) { continue; }
        let p = propose(a, b, &now, &s)?;
        if p["score"].as_i64() < Some(s.possible_score) { continue; }
        match blocked_because(a, b, &s) {
            Some(block) => outcomes.push(json!({ "loggedAt": now, "pairKey": key, "outcome": "blocked", "keepId": p["keepId"], "mergeId": p["mergeId"], "decidedBy": "", "detail": block })),
            None => proposals.push(p),
        }
    }
    proposals.sort_by(|a, b| b["score"].as_i64().cmp(&a["score"].as_i64()).then(a["pairKey"].as_str().cmp(&b["pairKey"].as_str())));
    let left_out = proposals.len().saturating_sub(s.max_proposals);
    proposals.truncate(s.max_proposals);

    let mut old = 0;
    for q in queue.iter().filter(|q| q.decision.is_empty()) { if ms(&now)? - ms(&q.added_at)? > s.remind_days * DAY { old += 1; } }
    let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut lines = vec![];
    if !proposals.is_empty() {
        lines.push(format!("- {} to review, {} likely", count(proposals.len(), "new pair", "new pairs"), proposals.iter().filter(|p| p["confidence"] == "likely").count()));
        lines.extend(proposals.iter().take(5).map(|p| format!("    {} into {}: {}", slack_safe(&text(&p["merge"])), slack_safe(&text(&p["keep"])), text(&p["evidence"]))));
    }
    if !merges.is_empty() { lines.push(format!("- {} running now", count(merges.len(), "approved merge", "approved merges"))); }
    if waiting > 0 { lines.push(format!("- {} for the next run", count(waiting, "approved merge waits", "approved merges wait"))); }
    lines.extend(outcomes.iter().filter(|o| o["outcome"] != "kept separate").map(|o| format!("- {} {}: {}", text(&o["pairKey"]), text(&o["outcome"]), slack_safe(&text(&o["detail"])))));
    if old > 0 { lines.push(format!("- {} waited more than {} days for a decision", count(old, "pair has", "pairs have"), s.remind_days)); }
    lines.extend(problems.iter().map(|p| format!("- Cannot read the decision for {}", slack_safe(p))));
    let digest = (!lines.is_empty()).then(|| format!("Duplicate contacts\n{}", lines.join("\n")));
    Ok(json!({ "merges": merges, "outcomes": outcomes, "proposals": proposals, "notListed": left_out, "waiting": waiting, "problems": problems, "digest": digest }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (now, id, channel) = (text(&input["now"]), sheet(k), k.setting("SLACK_CHANNEL", "#crm-cleanup"));
    for m in rows(&out["merges"]) {
        let pair = text(&m["pairKey"]);
        k.sheet_append("Save a copy first", &id, "Backup", &["loggedAt", "pairKey", "mergeId", "values"], &[json!({ "loggedAt": now, "pairKey": pair, "mergeId": m["mergeId"], "values": m["backup"] })])?;
        let body = json!({ "primaryObjectId": m["keepId"], "objectIdToMerge": m["mergeId"] });
        let r = k.send("Merge contacts", "POST", &format!("{CONTACTS}/merge"), Req { body: Some(body), auth: AUTH, ..Default::default() }).unwrap_or_else(|e| json!({ "message": e.to_string() }));
        let (merged, message) = (text(&r["id"]), text(&r["message"]));
        let (outcome, detail) = if merged.is_empty() { ("failed", message.clone()) } else { ("merged", format!("now record {merged}")) };
        k.sheet_append("Log merge", &id, "Results", &RESULT_COLUMNS, &[json!({ "loggedAt": now, "pairKey": pair, "outcome": outcome, "keepId": m["keepId"], "mergeId": m["mergeId"], "decidedBy": m["decidedBy"], "detail": detail })])?;
        if merged.is_empty() { k.slack("Report failed merge", &channel, &format!(":warning: HubSpot refused to merge {pair}: {message}"))?; }
    }
    k.sheet_append("Add to review list", &id, "Review", &REVIEW_COLUMNS, rows(&out["proposals"]))?;
    k.sheet_append("Log outcomes", &id, "Results", &RESULT_COLUMNS, rows(&out["outcomes"]))?;
    if let Some(digest) = out["digest"].as_str() { k.slack("Post digest", &channel, &format!("{digest}\n<https://docs.google.com/spreadsheets/d/{id}|Open the review list>"))?; }
    Ok(())
}

adesk::automation!(build_input, run, act);
