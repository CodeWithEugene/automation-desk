//! Score leads on fit and interest, and hand the ready ones to sales. See ../README.md.
use adesk::chrono::DateTime;
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;

const DAY: f64 = 86_400_000.0;
const HUBSPOT: &str = "https://api.hubapi.com/crm/v3/objects";
const AUTH: Option<&str> = Some("bearer:HUBSPOT_TOKEN");
const PROPERTIES: [&str; 16] = ["email", "firstname", "lastname", "company", "jobtitle", "country", "hubspot_owner_id", "hs_email_optout", "hs_email_hard_bounce_reason_enum", "lead_tier", "engagements_last_meeting_booked",
    "hs_sales_email_last_replied", "recent_conversion_date", "recent_conversion_event_name", "hs_analytics_last_visit_timestamp", "hs_email_last_click_date"];
const JUNIOR: [&str; 4] = ["assistant", "intern", "student", "trainee"];
const DECIDER: [&str; 13] = ["ceo", "cto", "cfo", "coo", "cio", "chief", "founder", "cofounder", "owner", "president", "director", "head", "vp"];
const INFLUENCER: [&str; 3] = ["manager", "lead", "principal"];

#[derive(Deserialize)]
struct Input { now: String, leads: Vec<Lead>, companies: Vec<Company>, history: Vec<Past>, failures: Vec<Failure>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lead {
    id: String, email: String, domain: String, free_mail: bool, name: String, company: String, job_title: Option<String>, country: Option<String>, owner_id: Option<String>, opted_out: bool, bounced: bool,
    previous_tier: Option<String>, meeting_at: Option<String>, replied_at: Option<String>, form_at: Option<String>, form_name: Option<String>, visited_at: Option<String>, clicked_at: Option<String>,
}

#[derive(Deserialize)]
struct Company { domain: String, status: String, employees: Option<f64>, industry: Option<String>, country: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Past { contact_id: String, outcome: String, logged_at: String }

#[derive(Deserialize)]
struct Failure { domain: String, status: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    portal_id: String, min_employees: f64, max_employees: f64, target_industries: Vec<String>, target_countries: Vec<String>, excluded_domains: Vec<String>, hot_forms: Vec<String>, min_coverage: f64,
    half_life_days: f64, fit_line: f64, interest_line: f64, hysteresis: f64, repeat_days: f64, max_handoffs: usize,
}

struct Scored<'a> { lead: &'a Lead, fit: Option<f64>, coverage: f64, interest: f64, tier: &'static str, warm: bool, reasons: Vec<String> }

fn ms(iso: &str) -> Result<f64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis() as f64) }
fn slack_safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn text(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }).trim().into() }
/// Null when the value is missing or empty.
fn known(v: &Value) -> Value { if text(v).is_empty() { Value::Null } else { v.clone() } }
fn bullets<T>(items: impl IntoIterator<Item = T>, f: impl Fn(T) -> String) -> String { items.into_iter().map(|x| format!("- {}", f(x))).collect::<Vec<_>>().join("\n") }

// Collect

fn read_lead(contact: &Value, free: &Value, aliases: &Value) -> Value {
    let p = &contact["properties"];
    let email = text(&p["email"]).to_lowercase();
    let domain = email.rsplit('@').next().unwrap_or_default();
    let country = text(&p["country"]).to_lowercase();
    let name = [text(&p["firstname"]), text(&p["lastname"])].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    json!({
        "id": contact["id"], "email": email, "domain": domain, "freeMail": rows(free).iter().any(|d| d == domain), "name": if name.is_empty() { email.clone() } else { name }, "company": text(&p["company"]),
        "jobTitle": known(&json!(text(&p["jobtitle"]))), "country": known(&json!(aliases[&country].as_str().unwrap_or(&country))), "ownerId": known(&p["hubspot_owner_id"]), "optedOut": p["hs_email_optout"] == "true",
        "bounced": !known(&p["hs_email_hard_bounce_reason_enum"]).is_null(), "previousTier": known(&p["lead_tier"]), "meetingAt": known(&p["engagements_last_meeting_booked"]), "repliedAt": known(&p["hs_sales_email_last_replied"]),
        "formAt": known(&p["recent_conversion_date"]), "formName": known(&p["recent_conversion_event_name"]), "visitedAt": known(&p["hs_analytics_last_visit_timestamp"]), "clickedAt": known(&p["hs_email_last_click_date"]) })
}

/// A free DNS check first, then the paid lookup for companies that can receive mail.
fn look_up(k: &mut Kit, now: &str, domains: &[String], budget: usize) -> Result<(Vec<Value>, Vec<Value>)> {
    let fact = |domain: &str, status: &str, a: &Value| json!({ "domain": domain, "checkedAt": now, "status": status, "employees": a["employee_count"], "industry": a["industry"], "country": a["location"]["country"] });
    let (mut facts, mut failures, mut alive) = (vec![], vec![], vec![]);
    for (i, domain) in domains.iter().enumerate() {
        let r = k.fetch("Check mail server", "GET", "https://dns.google/resolve", Req { query: &[("name", domain), ("type", "MX")], item: Some(i), ..Default::default() })?;
        let answers = rows(&r["Answer"]);
        // Status 3 means the domain does not exist. A single "0 ." answer means it refuses email (RFC 7505).
        if r["Status"] == 3 || (answers.len() == 1 && answers[0]["data"] == "0 .") { facts.push(fact(domain, "no mail", &Value::Null)); } else { alive.push(domain); }
    }
    let likelihood = k.setting("MIN_LIKELIHOOD", "6");
    for (i, domain) in alive.into_iter().take(budget).enumerate() {
        let req = Req { query: &[("website", domain), ("min_likelihood", &likelihood)], auth: Some("header:X-Api-Key:PDL_API_KEY"), item: Some(i), ..Default::default() };
        let answer = k.fetch("Enrich company", "GET", "https://api.peopledatalabs.com/v5/company/enrich", req).unwrap_or_else(|e| {
            let e = e.to_string(); // 404 means no match; other codes are reported to operations
            json!({ "status": e.split("returned ").nth(1).and_then(|s| s.get(..3)).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0) })
        });
        match answer["status"].as_i64() {
            Some(200) => facts.push(fact(domain, "found", &answer)),
            Some(404) => facts.push(fact(domain, "not found", &Value::Null)),
            code => failures.push(json!({ "domain": domain, "status": code.unwrap_or(0) })),
        }
    }
    let id = sheet(k);
    k.sheet_append("Save company facts", &id, "Companies", &["domain", "checkedAt", "status", "employees", "industry", "country"], &facts)?;
    Ok((facts, failures))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, id) = (k.now(), sheet(k));
    let scoring = k.setting_json("SCORING", json!({ "portalId": "123456", "minEmployees": 50, "maxEmployees": 1000, "targetIndustries": ["computer software", "financial services", "logistics and supply chain"],
        "targetCountries": ["kenya", "uganda", "tanzania"], "excludedDomains": ["competitor.example", "ourcompany.example"], "hotForms": ["demo", "pricing", "contact sales"],
        "minCoverage": 50, "halfLifeDays": 30, "fitLine": 70, "interestLine": 50, "hysteresis": 10, "repeatDays": 30, "maxHandoffs": 5 }))?;
    let free = k.setting_json("FREE_DOMAINS", json!(["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "icloud.com", "proton.me"]))?;
    let aliases = k.setting_json("COUNTRY_ALIASES", json!({ "ke": "kenya", "ug": "uganda", "tz": "tanzania", "uk": "united kingdom", "gb": "united kingdom", "us": "united states", "usa": "united states" }))?;
    let companies = k.sheet_rows("Read company facts", &id, "Companies")?;
    let history = k.sheet_rows("Read history", &id, "History")?;
    let before = ms(&now)? - k.setting_json("RESCORE_HOURS", json!(24))?.as_f64().unwrap_or(24.0) * 3_600_000.0;
    let limit = k.setting_json("BATCH_SIZE", json!(50))?;

    let mut leads: Vec<Value> = vec![];
    for (step, rule, sort) in [
        ("Find new leads", json!({ "propertyName": "lead_scored_at", "operator": "NOT_HAS_PROPERTY" }), json!({ "propertyName": "createdate", "direction": "DESCENDING" })),
        ("Find leads to rescore", json!({ "propertyName": "lead_scored_at", "operator": "LT", "value": format!("{before:.0}") }), json!({ "propertyName": "lead_scored_at", "direction": "ASCENDING" })),
    ] {
        let stage = json!({ "propertyName": "lifecyclestage", "operator": "IN", "values": ["lead", "marketingqualifiedlead"] });
        let body = json!({ "filterGroups": [{ "filters": [stage, rule] }], "sorts": [sort], "properties": PROPERTIES, "limit": limit });
        let found = k.fetch(step, "POST", &format!("{HUBSPOT}/contacts/search"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
        for c in rows(&found["results"]) {
            if text(&c["properties"]["email"]).contains('@') && !leads.iter().any(|l| l["id"] == c["id"]) { leads.push(read_lead(c, &free, &aliases)); }
        }
    }
    if leads.is_empty() { k.stop("No lead needs a score"); }

    let cache = k.setting_json("CACHE_DAYS", json!(90))?.as_f64().unwrap_or(90.0) * DAY;
    let (mut fresh, mut used) = (vec![], 0);
    for r in rows(&companies).iter().filter(|r| !known(&r["domain"]).is_null()) {
        let checked = text(&r["checkedAt"]);
        if ms(&now)? - ms(&checked)? < cache { fresh.push(r.clone()); }
        if r["status"] == "found" && checked[..7] == now[..7] { used += 1; }
    }
    let mut domains: Vec<String> = vec![];
    for l in &leads {
        let domain = text(&l["domain"]);
        let skip = l["freeMail"] == true || l["bounced"] == true || rows(&scoring["excludedDomains"]).contains(&l["domain"]) || fresh.iter().any(|r| r["domain"] == l["domain"]);
        if !skip && !domains.contains(&domain) { domains.push(domain); }
    }
    let budget = k.setting_json("MONTHLY_LOOKUPS", json!(300))?.as_u64().unwrap_or(300) as usize;
    let (added, failures) = if domains.is_empty() { (vec![], vec![]) } else { look_up(k, &now, &domains, budget.saturating_sub(used))? };
    let companies: Vec<Value> = fresh.iter().chain(&added).map(|r| json!({ "domain": r["domain"], "status": r["status"], "employees": text(&r["employees"]).parse::<i64>().ok(), "industry": known(&r["industry"]), "country": known(&r["country"]) })).collect();
    let history: Vec<Value> = rows(&history).iter().filter(|r| !known(&r["contactId"]).is_null()).map(|r| json!({ "contactId": text(&r["contactId"]), "outcome": r["outcome"], "loggedAt": r["loggedAt"] })).collect();
    Ok(json!({ "now": now, "leads": leads, "companies": companies, "history": history, "failures": failures, "settings": scoring }))
}

// Decide

/// Only what is known counts. A missing value lowers the coverage, not the score.
fn fit_of(lead: &Lead, company: Option<&Company>, s: &Settings) -> (Option<f64>, f64, Vec<String>) {
    let mut parts: Vec<(f64, f64, String)> = vec![];
    if let Some(n) = company.and_then(|c| c.employees) {
        let points = if n >= s.min_employees && n <= s.max_employees { 35.0 } else if n >= s.min_employees / 2.0 && n <= s.max_employees * 2.0 { 17.0 } else { 0.0 };
        parts.push((points, 35.0, format!("{n} employees")));
    }
    if let Some(i) = company.and_then(|c| c.industry.as_ref()) { parts.push((if s.target_industries.contains(i) { 25.0 } else { 0.0 }, 25.0, i.clone())); }
    let stated = company.and_then(|c| c.country.as_ref());
    if let Some(country) = lead.country.as_ref().or(stated) {
        let note = match stated { Some(other) if other != country => format!("{country} (company data says {other})"), _ => country.clone() };
        parts.push((if s.target_countries.contains(country) { 20.0 } else { 0.0 }, 20.0, note));
    }
    if let Some(title) = &lead.job_title {
        let lower = title.to_lowercase();
        let has = |list: &[&str]| lower.split(|c: char| !c.is_ascii_lowercase()).any(|w| list.contains(&w));
        parts.push((if has(&JUNIOR) { 0.0 } else if has(&DECIDER) { 20.0 } else if has(&INFLUENCER) { 12.0 } else { 6.0 }, 20.0, title.clone()));
    }
    let (points, coverage) = parts.iter().fold((0.0, 0.0), |t, p| (t.0 + p.0, t.1 + p.1));
    ((coverage >= s.min_coverage).then(|| round(points * 100.0 / coverage, 0)), coverage, parts.iter().map(|(points, most, note)| format!("{note} {points}/{most}")).collect())
}

/// Every signal loses half its value in each half-life.
fn interest_of(lead: &Lead, now: f64, s: &Settings) -> Result<(f64, Vec<String>)> {
    let hot = lead.form_name.as_ref().is_some_and(|n| s.hot_forms.iter().any(|f| n.to_lowercase().contains(f)));
    let form = format!("sent the form \"{}\"", lead.form_name.as_deref().unwrap_or("unknown"));
    let (mut total, mut notes) = (0.0, vec![]);
    for (at, points, what) in [(&lead.meeting_at, 40.0, "booked a meeting"), (&lead.replied_at, 35.0, "replied to a sales email"), (&lead.form_at, if hot { 40.0 } else { 20.0 }, form.as_str()),
        (&lead.visited_at, 15.0, "visited the website"), (&lead.clicked_at, 10.0, "clicked an email")] {
        let Some(at) = at else { continue };
        let age = (now - ms(at)?) / DAY;
        if age < 0.0 { continue; }
        let worth = points * 0.5f64.powf(age / s.half_life_days);
        total += worth;
        if round(worth, 0) > 0.0 { notes.push(format!("{what} {} days ago +{}", age.floor(), round(worth, 0))); }
    }
    Ok((round(total, 0).min(100.0), notes))
}

fn run(data: Value) -> Result<Value> {
    let Input { now, leads, companies, history, failures, settings: s } = serde_json::from_value(data)?;
    let at = ms(&now)?;
    let recent = |id: &str, outcomes: &[&str]| -> Result<bool> {
        for h in history.iter().filter(|h| h.contact_id == id && outcomes.contains(&h.outcome.as_str())) { if (at - ms(&h.logged_at)?) / DAY < s.repeat_days { return Ok(true); } }
        Ok(false)
    };
    let mut scored = vec![];
    for lead in &leads {
        let facts = if lead.free_mail { None } else { companies.iter().find(|c| c.domain == lead.domain) };
        let excluded = if lead.bounced { Some("the email address bounced".to_string()) }
            else if facts.is_some_and(|f| f.status == "no mail") { Some(format!("{} cannot receive email", lead.domain)) }
            else if s.excluded_domains.contains(&lead.domain) { Some(format!("{} is on the exclusion list", lead.domain)) } else { None };
        let (fit, coverage, mut reasons) = fit_of(lead, facts.filter(|f| f.status == "found"), &s);
        let (interest, signals) = interest_of(lead, at, &s)?;
        // A ready lead has to fall clearly below the line before it stops being ready.
        let slack = if lead.previous_tier.as_deref() == Some("ready") { s.hysteresis } else { 0.0 };
        let warm = interest >= s.interest_line - slack;
        let tier = match fit {
            _ if excluded.is_some() => "excluded",
            None => "unknown",
            Some(f) if f >= s.fit_line - slack => if warm { "ready" } else { "nurture" },
            _ => if warm { "check" } else { "low" },
        };
        reasons.extend(signals);
        scored.push(Scored { lead, fit, coverage, interest, tier, warm, reasons: excluded.map(|e| vec![e]).unwrap_or(reasons) });
    }

    let company = |l: &Lead, before: &str, after: &str| if l.company.is_empty() { String::new() } else { format!("{before}{}{after}", l.company) };
    let title = |l: &Lead| slack_safe(&format!("{}{}", l.name, company(l, " at ", "")));
    let link = |l: &Lead| format!("https://app.hubspot.com/contacts/{}/record/0-1/{}", s.portal_id, l.id);
    let updates: Vec<Value> = scored.iter().map(|r| json!({ "id": r.lead.id, "properties": { "lead_fit_score": r.fit.map(|f| f.to_string()).unwrap_or_default(), "lead_interest_score": r.interest.to_string(),
        "lead_tier": r.tier, "lead_score_reasons": r.reasons.join("; "), "lead_scored_at": now } })).collect();
    let mut ready: Vec<&Scored> = vec![];
    for r in scored.iter().filter(|r| r.tier == "ready") { if !recent(&r.lead.id, &["handed over", "refused"])? { ready.push(r); } }
    ready.sort_by(|a, b| b.interest.total_cmp(&a.interest).then(a.lead.id.cmp(&b.lead.id)));
    let subject = |r: &Scored| format!("Call {}{}: fit {}, interest {}", r.lead.name, company(r.lead, " (", ")"), r.fit.unwrap_or(0.0), r.interest);
    let handoffs: Vec<Value> = ready.iter().map(|r| json!({ "contactId": r.lead.id, "email": r.lead.email, "ownerId": r.lead.owner_id, "subject": subject(r), "body": r.reasons.join("\n"),
        "message": format!(":dart: {} is ready for sales. Fit {}, interest {}.\n{}\n{}{}{}", title(r.lead), r.fit.unwrap_or(0.0), r.interest, bullets(&r.reasons, |x| slack_safe(x)),
            if r.lead.opted_out { "Opted out of marketing email.\n" } else { "" }, if r.lead.owner_id.is_some() { "" } else { "No owner yet. Please claim it.\n" }, link(r.lead)) })).collect();
    let mut research = vec![];
    for r in scored.iter().filter(|r| r.tier == "unknown" && r.warm) {
        if recent(&r.lead.id, &["research"])? { continue; }
        research.push(json!({ "contactId": r.lead.id, "email": r.lead.email, "line": format!("- {}: interest {}, but only {} of 100 fit points are known. {}", title(r.lead), r.interest, r.coverage, link(r.lead)) }));
    }
    let hold = ready.len() > s.max_handoffs;
    let count = |t: &str| scored.iter().filter(|r| r.tier == t).count();
    let lines = research.iter().filter_map(|r| r["line"].as_str()).collect::<Vec<_>>().join("\n");
    Ok(json!({
        "counts": { "ready": count("ready"), "nurture": count("nurture"), "check": count("check"), "low": count("low"), "unknown": count("unknown"), "excluded": count("excluded") },
        "updates": updates, "hold": hold, "handoffs": handoffs, "research": research,
        "holdMessage": hold.then(|| format!("{} leads became ready in one run (limit {}). A form flood or a wrong threshold can cause this.\n{}\n\nHand them all to sales?", ready.len(), s.max_handoffs, bullets(ready.iter().take(10), |r| slack_safe(&subject(r))))),
        "researchMessage": (!research.is_empty()).then(|| format!(":mag: Interested leads we know too little about:\n{lines}")),
        "problemMessage": (!failures.is_empty()).then(|| format!(":warning: Company lookups failed, so these leads were scored without company data:\n{}", bullets(&failures, |f| format!("{}: status {}", f.domain, f.status)))) }))
}

// Act

fn log(k: &mut Kit, step: &str, now: &str, people: &[Value], outcome: &str) -> Result<()> {
    let id = sheet(k);
    let rows: Vec<Value> = people.iter().map(|r| json!({ "loggedAt": now, "contactId": r["contactId"], "email": r["email"], "outcome": outcome })).collect();
    k.sheet_append(step, &id, "History", &["loggedAt", "contactId", "email", "outcome"], &rows)?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (now, ops, sales) = (text(&input["now"]), k.setting("OPS_CHANNEL", "#revops"), k.setting("SALES_CHANNEL", "#sales-ready"));
    // Asked before anything is written: a run that stops here finds the same leads again when it is repeated.
    let release = out["hold"] != true || k.approval("Ask revenue operations", &ops, &text(&out["holdMessage"]))?;
    k.send("Write scores", "POST", &format!("{HUBSPOT}/contacts/batch/update"), Req { body: Some(json!({ "inputs": out["updates"] })), auth: AUTH, ..Default::default() })?;
    if let Some(m) = out["researchMessage"].as_str() {
        k.slack("Ask for research", &ops, m)?;
        log(k, "Log research", &now, rows(&out["research"]), "research")?;
    }
    if let Some(m) = out["problemMessage"].as_str() { k.slack("Report failed lookups", &ops, m)?; }
    if !release { return log(k, "Log refusal", &now, rows(&out["handoffs"]), "refused"); }
    for h in rows(&out["handoffs"]) {
        let mut task = json!({ "hs_timestamp": now, "hs_task_subject": h["subject"], "hs_task_body": h["body"], "hs_task_priority": "HIGH", "hs_task_status": "NOT_STARTED" });
        if !h["ownerId"].is_null() { task["hubspot_owner_id"] = h["ownerId"].clone(); }
        let body = json!({ "properties": task, "associations": [{ "to": { "id": h["contactId"] }, "types": [{ "associationCategory": "HUBSPOT_DEFINED", "associationTypeId": 204 }] }] });
        k.send("Create call task", "POST", &format!("{HUBSPOT}/tasks"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
        k.slack("Tell sales", &sales, &text(&h["message"]))?;
        log(k, "Log handover", &now, std::slice::from_ref(h), "handed over")?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
