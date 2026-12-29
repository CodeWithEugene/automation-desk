//! Vendor security risk review. See ../README.md.
use adesk::chrono::{DateTime, NaiveDate, Utc};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const FIELDS: [&str; 16] = ["vendor", "domain", "kevName", "contact", "owner", "dataClass", "access", "criticality", "assurance", "periodEnd", "bridgeTo", "exceptions", "dpa", "mfa", "encryption", "incidentPlan"];
const COLUMNS: [&str; 6] = ["vendor", "status", "tier", "residual", "detail", "at"];
const KEV: &str = "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json";

#[derive(Deserialize)]
struct Input { now: String, vendors: Vec<Vendor>, kev: Option<Vec<Entry>>, log: Vec<Review> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vendor { vendor: String, kev_name: String, contact: String, owner: String, data_class: String, access: String, criticality: String, assurance: String,
    period_end: String, bridge_to: String, exceptions: String, dpa: String, mfa: String, encryption: String, incident_plan: String, dmarc: String, security_txt: bool }
#[derive(Deserialize)]
struct Entry { vendor: String, cve: String, added: String }
#[derive(Deserialize)]
struct Review { vendor: String, status: String, at: String }

fn text(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), other => other.to_string() } }
fn rows(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }

// Collect

/// Only public host names are probed: the register must not point the program at internal services.
fn probeable(domain: &str) -> bool {
    let parts: Vec<&str> = domain.split('.').collect();
    let label = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let last = parts.last().copied().unwrap_or("");
    parts.len() > 1 && parts.iter().all(label) && last.len() >= 2 && last.bytes().all(|b| b.is_ascii_lowercase()) && !["local", "internal", "lan", "home", "corp"].contains(&last)
}

fn dmarc_state(answer: &Value) -> &'static str {
    if answer.get("error").is_some() { return "unknown"; }
    let record = rows(&answer["Answer"]).map(|a| text(&a["data"]).replace('"', "")).find(|d| d.starts_with("v=DMARC1")).unwrap_or_default();
    let enforced = record.split(';').any(|t| t.split_once('=').is_some_and(|(k, v)| k.trim() == "p" && ["quarantine", "reject"].iter().any(|p| v.trim().starts_with(p))));
    if enforced { "enforced" } else { "weak" }
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let now = k.now();
    let register = k.sheet_rows("Read vendor register", &sheet, "Vendors")?;
    let reviews = k.sheet_rows("Read review log", &sheet, "Reviews")?;
    let catalog = k.fetch("Fetch exploited list", "GET", KEV, Req { soft: true, ..Default::default() })?;
    let mut vendors: Vec<Value> = rows(&register).map(|r| Value::Object(FIELDS.iter().map(|f| (f.to_string(), json!(text(&r[*f])))).collect()))
        .filter(|v| !text(&v["vendor"]).is_empty() && probeable(&text(&v["domain"]))).collect();
    if vendors.is_empty() { k.stop("No vendors"); }
    for (i, v) in vendors.iter_mut().enumerate() {
        let domain = text(&v["domain"]);
        let name = format!("_dmarc.{domain}");
        let answer = k.fetch("Check DMARC record", "GET", "https://dns.google/resolve", Req { query: &[("name", &name), ("type", "TXT")], item: Some(i), soft: true, ..Default::default() })?;
        let page = k.fetch("Check security contact", "GET", &format!("https://{domain}/.well-known/security.txt"), Req { item: Some(i), soft: true, ..Default::default() })?;
        v["dmarc"] = json!(dmarc_state(&answer));
        v["securityTxt"] = json!(page["data"].as_str().unwrap_or("").lines().any(|l| l.to_lowercase().starts_with("contact:")));
    }
    let wanted: Vec<String> = vendors.iter().map(|v| text(&v["kevName"]).to_lowercase()).filter(|n| !n.is_empty()).collect();
    let kev: Option<Vec<Value>> = catalog["vulnerabilities"].as_array().map(|list| list.iter().filter(|x| wanted.contains(&text(&x["vendorProject"]).to_lowercase()))
        .map(|x| json!({ "vendor": text(&x["vendorProject"]).to_lowercase(), "cve": x["cveID"], "added": x["dateAdded"] })).collect());
    let log: Vec<Value> = rows(&reviews).filter(|r| !text(&r["vendor"]).is_empty()).map(|r| json!({ "vendor": text(&r["vendor"]), "status": text(&r["status"]), "at": text(&r["at"]) })).collect();
    Ok(json!({ "now": now, "vendors": vendors, "kev": kev, "log": log }))
}

// Decide

fn stamp(v: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v).map(|t| t.to_utc()).ok().or_else(|| NaiveDate::parse_from_str(v, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0).map(|t| t.and_utc()))
}
fn age(value: &str, now: &str) -> Option<i64> { Some((stamp(now)? - stamp(value)?).num_seconds().div_euclid(86400)) }
fn yes(v: &str) -> bool { v.to_lowercase() == "yes" }

/// Inherent risk: what the vendor can touch, before looking at any of its controls.
fn tier_of(v: &Vendor) -> i64 {
    let (data, access, crit) = (v.data_class.to_lowercase(), v.access.to_lowercase(), v.criticality.to_lowercase());
    let sensitive = data == "personal" || data == "restricted";
    let deep = access == "production" || access == "admin";
    if (sensitive && deep) || crit == "critical" { 1 } else if sensitive || deep || crit == "high" { 2 } else if data == "internal" || access == "limited" { 3 } else { 4 }
}

fn gaps_of(v: &Vendor, tier: i64, now: &str) -> Vec<&'static str> {
    let mut gaps = vec![];
    if tier <= 2 {
        match age(&v.period_end, now) {
            Some(old) if !v.assurance.is_empty() => if old > 365 && !age(&v.bridge_to, now).is_some_and(|b| b <= 90) { gaps.push("a current assurance report or bridge letter"); },
            _ => gaps.push("a SOC 2 Type II or ISO 27001 report"),
        }
    }
    if v.data_class.to_lowercase() == "personal" && !yes(&v.dpa) { gaps.push("a signed data processing agreement"); }
    if !yes(&v.mfa) { gaps.push("confirmation that staff access uses multi-factor authentication"); }
    if !yes(&v.encryption) { gaps.push("confirmation of encryption at rest and in transit"); }
    if tier == 1 && !yes(&v.incident_plan) { gaps.push("your incident notification procedure"); }
    gaps
}

fn run(value: Value) -> Result<Value> {
    let Input { now, vendors, kev, log } = serde_json::from_value(value)?;
    let (mut actions, mut waiting) = (vec![], vec![]);
    for v in &vendors {
        let tier = tier_of(v);
        if tier == 4 { continue; }
        let history: Vec<&Review> = log.iter().filter(|r| r.vendor == v.vendor).collect();
        let at = history.iter().rposition(|r| ["reviewed", "accepted", "rejected"].contains(&r.status.as_str()));
        let done = at.map(|i| history[i]);
        let since = &history[at.map_or(0, |i| i + 1)..];
        let asked = since.iter().find(|r| r.status == "requested");
        let mine: Vec<&Entry> = kev.iter().flatten().filter(|x| x.vendor == v.kev_name.to_lowercase()).collect();
        let fresh = done.is_some_and(|d| mine.iter().any(|x| stamp(&x.added) > stamp(&d.at)));
        let cadence = if tier == 3 { 730 } else { 365 };
        if done.is_some_and(|d| age(&d.at, &now).is_none_or(|a| a < cadence)) && !fresh && asked.is_none() { continue; }

        let gaps = gaps_of(v, tier, &now);
        let mut findings: Vec<String> = vec![];
        let mut points = gaps.len() * 2;
        let number: f64 = v.exceptions.parse().unwrap_or(0.0);
        if number > 0.0 { points += 2; findings.push(format!("{number} exception(s) in the assurance report")); }
        let recent: Vec<&&Entry> = mine.iter().filter(|x| age(&x.added, &now).is_some_and(|a| a <= 365)).collect();
        if let Some(latest) = recent.iter().map(|x| x.cve.as_str()).max() { points += 2; findings.push(format!("{} known exploited vulnerabilities in 12 months, latest {latest}", recent.len())); }
        if v.dmarc == "weak" { points += 1; findings.push("DMARC is not enforced".into()); }
        if !v.security_txt { points += 1; findings.push("no security.txt contact".into()); }
        if kev.is_none() { findings.push("the exploited vulnerability list could not be read".into()); }
        let residual = if points >= if tier == 1 { 4 } else { 6 } { "high" } else if points >= 2 { "medium" } else { "low" };

        let action = if gaps.is_empty() { if residual == "high" { "accept" } else { "clear" } } else {
            match asked {
                None => "request",
                Some(a) if age(&a.at, &now).is_some_and(|d| d >= 30) && !since.iter().any(|r| r.status == "chased") => "chase",
                Some(a) => { waiting.push(format!("{}: waiting for evidence since {}", v.vendor, a.at.get(..10).unwrap_or(&a.at))); continue; }
            }
        };
        let mut parts: Vec<String> = gaps.iter().map(|g| format!("missing {g}")).collect();
        parts.extend(findings);
        let detail = if parts.is_empty() { "no gaps or findings".into() } else { parts.join("; ") };
        let head = format!("{} (tier {tier}, residual {residual}, owner {})", v.vendor, if v.owner.is_empty() { "unknown" } else { &v.owner });
        let wanted = gaps.iter().map(|g| format!("- {g}")).collect::<Vec<_>>().join("\n");
        let period = if tier == 3 { "two yearly" } else { "annual" };
        let email = format!("Hello,\n\nAs part of our {period} security review of {}, please send us:\n{wanted}\n\nA reply within 30 days is appreciated.\n\nThank you.", v.vendor);
        let (question, subject, body) = match action {
            "request" => (format!("{head} is missing evidence. Send this to {}?\n\n{email}", if v.contact.is_empty() { "nobody: add a contact" } else { &v.contact }),
                format!("Security review: evidence needed from {}", v.vendor), email.clone()),
            "chase" => (String::new(), format!("Vendor has not sent evidence: {}", v.vendor),
                format!("{head} has not answered since {}. Still open: {detail}.", asked.map_or("", |a| a.at.get(..10).unwrap_or(&a.at)))),
            "accept" => (format!("{head} has no missing evidence but stays high risk: {detail}. Accept the risk for a year?"), format!("Reduce risk from {}", v.vendor),
                format!("{head} was not accepted. Findings: {detail}.")),
            _ => Default::default(),
        };
        actions.push(json!({ "action": action, "vendor": v.vendor, "contact": v.contact, "tier": tier, "residual": residual, "detail": detail, "question": question, "subject": subject, "text": body }));
    }
    let mut summary = String::new();
    if !actions.is_empty() || !waiting.is_empty() {
        let n = |a: &str| actions.iter().filter(|x| x["action"] == a).count();
        summary = format!("Vendor reviews: {} need evidence, {} to chase, {} need a risk decision, {} clean.", n("request"), n("chase"), n("accept"), n("clear"));
        for w in &waiting { summary += &format!("\n- {w}"); }
    }
    Ok(json!({ "actions": actions, "summary": summary }))
}

// Act

fn log(k: &mut Kit, step: &str, a: &Value, status: &str, now: &Value) -> Result<()> {
    let row = json!({ "vendor": a["vendor"], "status": status, "tier": a["tier"], "residual": a["residual"], "detail": a["detail"], "at": now });
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append(step, &sheet, "Reviews", &COLUMNS, &[row])?;
    Ok(())
}

fn task(k: &mut Kit, step: &str, a: &Value) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": a["subject"], "description": a["text"] } });
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("RISK_CHANNEL", "#vendor-risk");
    let now = &input["now"];
    if let Some(summary) = out["summary"].as_str().filter(|s| !s.is_empty()) { k.slack("Post weekly summary", &channel, summary)?; }
    for a in rows(&out["actions"]) {
        let s = |key: &str| a[key].as_str().unwrap_or_default();
        match s("action") {
            "request" => {
                if k.approval("Ask owner to send request", &channel, s("question"))? {
                    k.gmail("Email vendor", s("contact"), s("subject"), s("text"))?;
                    log(k, "Log request", a, "requested", now)?;
                } else { log(k, "Log request not sent", a, "held", now)?; }
            }
            "chase" => { task(k, "Open chase task", a)?; log(k, "Log chase", a, "chased", now)?; }
            "accept" => {
                if k.approval("Ask security to accept", &channel, s("question"))? { log(k, "Log acceptance", a, "accepted", now)?; }
                else { task(k, "Open remediation task", a)?; log(k, "Log rejection", a, "rejected", now)?; }
            }
            _ => log(k, "Log clean review", a, "reviewed", now)?,
        }
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
