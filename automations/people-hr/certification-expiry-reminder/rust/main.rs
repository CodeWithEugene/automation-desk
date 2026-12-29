//! Remind certificate holders in stages, verify uploads and keep uncovered shifts off the roster.
use adesk::chrono::NaiveDate;
use adesk::{automation, json, Deserialize, Kit, Req, Result, Value};
use std::collections::HashSet;

const SENT: [&str; 2] = ["date", "key"];
const BLOCK: [&str; 5] = ["shiftId", "date", "employeeId", "type", "blockedOn"];
const STAGES: [i64; 5] = [7, 14, 30, 60, 90];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Requirement { role: String, r#type: String, grace_days: i64, blocks_shifts: bool }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Certificate { cert_id: String, employee_id: String, r#type: String, expires: String, verified: bool, evidence: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shift { shift_id: String, employee_id: String, date: String, requires: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { lead_from_days: i64 }
#[derive(Deserialize)]
struct Input { today: String, people: Vec<Value>, requirements: Vec<Requirement>, certificates: Vec<Certificate>, shifts: Vec<Shift>, sent: Vec<Value>, blocks: Vec<Value>, settings: Settings }

fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }

// Collect

fn yes(v: &Value) -> bool { *v == true || cell(v).to_lowercase() == "yes" }

fn build_input(k: &mut Kit) -> Result<Value> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let settings = json!({ "leadFromDays": k.setting_json("LEAD_FROM_DAYS", json!(30))? });
    let people = k.sheet_rows("Read people", &sheet, "People")?;
    let requirements = k.sheet_rows("Read requirements", &sheet, "Requirements")?;
    let certificates = k.sheet_rows("Read certificates", &sheet, "Certificates")?;
    let shifts = k.sheet_rows("Read roster", &sheet, "Shifts")?;
    let sent = k.sheet_rows("Read sent reminders", &sheet, "Sent")?;
    let blocks = k.sheet_rows("Read shift blocks", &sheet, "Blocks")?;
    let now = k.now();
    let keep = |v: &Value, key: &str| rows(v).iter().filter(|r| !cell(&r[key]).is_empty()).cloned().collect::<Vec<_>>();
    let requirements: Vec<Value> = keep(&requirements, "type").iter().map(|r| json!({ "role": r["role"], "type": r["type"],
        "graceDays": r["graceDays"].as_i64().or_else(|| cell(&r["graceDays"]).parse().ok()).unwrap_or(0), "blocksShifts": yes(&r["blocksShifts"]) })).collect();
    let certificates: Vec<Value> = keep(&certificates, "certId").iter().map(|c| json!({ "certId": cell(&c["certId"]), "employeeId": c["employeeId"], "type": c["type"], "expires": cell(&c["expires"]),
        "verified": yes(&c["verified"]), "evidence": cell(&c["evidence"]) })).collect();
    let shifts: Vec<Value> = keep(&shifts, "shiftId").iter().map(|s| json!({ "shiftId": cell(&s["shiftId"]), "employeeId": s["employeeId"], "date": s["date"], "requires": s["requires"] })).collect();
    let sent: Vec<Value> = keep(&sent, "key").iter().map(|s| json!({ "key": s["key"] })).collect();
    let blocks: Vec<Value> = keep(&blocks, "shiftId").iter().map(|b| json!({ "shiftId": cell(&b["shiftId"]) })).collect();
    Ok(json!({ "now": now, "today": now.get(..10), "people": keep(&people, "employeeId"), "requirements": requirements, "certificates": certificates, "shifts": shifts,
        "sent": sent, "blocks": blocks, "settings": settings }))
}

// Decide

fn parse(text: &str) -> Option<NaiveDate> {
    let shaped = text.len() == 10 && text.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    shaped.then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()).flatten()
}
fn days_between(from: &str, to: &str) -> i64 { match (parse(from), parse(to)) { (Some(a), Some(b)) => (b - a).num_days(), _ => 0 } }

struct Check<'a> { data: &'a Input, sent: HashSet<String>, notices: Vec<Value>, verify: Vec<Value>, blocks: Vec<Value>, leads: Vec<String>, missing: Vec<String>, log: Vec<Value> }

impl Check<'_> {
    /// True the first time a message is due; records it.
    fn once(&mut self, key: &str) -> bool {
        if self.sent.contains(key) { return false; }
        self.log.push(json!({ "date": self.data.today, "key": key }));
        true
    }

    fn one(&mut self, person: &Value, kind: &str, rule: Option<&Requirement>, held: &[&Certificate]) {
        let data = self.data;
        let mut list: Vec<&Certificate> = held.iter().filter(|c| c.r#type == kind && parse(&c.expires).is_some()).copied().collect();
        list.sort_by(|a, b| b.expires.cmp(&a.expires));
        let current = list.iter().find(|c| c.verified).copied();
        let pending = list.iter().find(|c| !c.verified && current.is_none_or(|x| c.expires > x.expires)).copied();
        let (name, id) = (cell(&person["name"]), cell(&person["employeeId"]));
        if let Some(p) = pending {
            if self.once(&format!("verify|{}", p.cert_id)) { self.verify.push(json!({ "certId": p.cert_id, "name": name, "type": kind, "expires": p.expires, "evidence": p.evidence })); }
        }
        if current.is_none() {
            if rule.is_none() { return; }
            if pending.is_none() && self.once(&format!("missing|{id}|{kind}")) { self.missing.push(format!("{name} ({}) has no verified {kind}", cell(&person["role"]))); }
        }
        let left = current.map(|c| days_between(&data.today, &c.expires));
        let lapsed = left.is_none_or(|l| l < -rule.map_or(0, |r| r.grace_days));
        if let (Some(c), Some(left)) = (current, left) {
            let stage = if left < 0 { Some("expired".to_string()) } else { STAGES.iter().find(|s| left <= **s).map(ToString::to_string) };
            if let Some(stage) = stage.filter(|s| pending.is_none() || s == "expired") {
                if self.once(&format!("{}|{}|{stage}", c.cert_id, c.expires)) {
                    let expires = &c.expires;
                    let subject = if left < 0 { format!("Your {kind} has expired") } else { format!("Your {kind} expires in {left} day(s)") };
                    let fact = if left < 0 { format!("Your {kind} expired on {expires}.") } else { format!("Your {kind} expires on {expires}, in {left} day(s).") };
                    let text = format!("Hello {name},\n\n{fact}\nPlease book the renewal and upload the new certificate. It counts once somebody has checked it.");
                    self.notices.push(json!({ "email": person["email"], "name": name, "type": kind, "stage": stage, "daysLeft": left, "expires": expires, "subject": subject, "text": text }));
                    if stage.parse::<i64>().map_or(true, |s| s <= data.settings.lead_from_days) {
                        let what = if left < 0 { format!("expired on {expires}") } else { format!("expires {expires}") };
                        self.leads.push(format!("{name}: {kind} {what} (lead: {})", cell(&person["leadName"])));
                    }
                }
            }
        }
        let Some(rule) = rule.filter(|r| r.blocks_shifts) else { return };
        for s in &data.shifts {
            if s.employee_id == id && s.requires == kind && s.date >= data.today && !data.blocks.iter().any(|b| cell(&b["shiftId"]) == s.shift_id)
                && (lapsed || current.is_some_and(|c| days_between(&c.expires, &s.date) > rule.grace_days)) {
                self.blocks.push(json!({ "shiftId": s.shift_id, "date": s.date, "employeeId": id, "name": name, "type": kind }));
            }
        }
    }
}

fn run(input: Value) -> Result<Value> {
    let data: Input = adesk::Deserialize::deserialize(&input)?;
    let sent = data.sent.iter().map(|s| cell(&s["key"])).collect();
    let mut check = Check { data: &data, sent, notices: vec![], verify: vec![], blocks: vec![], leads: vec![], missing: vec![], log: vec![] };
    let mut problems: Vec<String> = vec![];
    for person in &data.people {
        let required: Vec<&Requirement> = data.requirements.iter().filter(|r| person["role"] == r.role.as_str() || r.role == "*").collect();
        let held: Vec<&Certificate> = data.certificates.iter().filter(|c| person["employeeId"] == c.employee_id.as_str()).collect();
        problems.extend(held.iter().filter(|c| parse(&c.expires).is_none()).map(|c| format!("{}: {} has no valid expiry date (\"{}\")", cell(&person["name"]), c.r#type, c.expires)));
        let mut kinds: Vec<&str> = vec![];
        for k in required.iter().map(|r| r.r#type.as_str()).chain(held.iter().map(|c| c.r#type.as_str())) { if !kinds.contains(&k) { kinds.push(k); } }
        for kind in kinds { check.one(person, kind, required.iter().find(|r| r.r#type == kind).copied(), &held); }
    }
    let Check { notices, verify, mut blocks, leads, missing, log, .. } = check;
    blocks.sort_by_key(|s| (cell(&s["date"]), cell(&s["shiftId"])));
    let acted = !notices.is_empty() || !verify.is_empty() || !blocks.is_empty() || !missing.is_empty() || !problems.is_empty();
    let listed = blocks.iter().map(|s| format!("- {} {}, shift {}: {}", cell(&s["date"]), cell(&s["name"]), cell(&s["shiftId"]), cell(&s["type"]))).collect::<Vec<_>>().join("\n");
    let bullets = |v: &mut dyn Iterator<Item = &String>| v.map(|a| format!("- {a}")).collect::<Vec<_>>().join("\n");
    let block_text = format!("{} rostered shift(s) have no valid certificate:\n{listed}\nMark them as not allowed to be worked?", blocks.len());
    let lead_text = format!("Certificates that need your attention:\n{}", bullets(&mut leads.iter()));
    let gap_text = format!("Certificate records to fix:\n{}", bullets(&mut missing.iter().chain(&problems)));
    Ok(json!({ "status": if acted { "work" } else { "nothing" }, "today": data.today, "notices": notices, "verify": verify, "blockShifts": blocks, "leadAlerts": leads,
        "missing": missing, "problems": problems, "logRows": log, "blockText": block_text, "leadText": lead_text, "gapText": gap_text }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let lead = k.setting("LEAD_CHANNEL", "#shift-leads");
    let compliance = k.setting("COMPLIANCE_CHANNEL", "#compliance");
    for n in rows(&out["notices"]) { k.gmail("Email the holder", &cell(&n["email"]), &cell(&n["subject"]), &cell(&n["text"]))?; }
    if !rows(&out["leadAlerts"]).is_empty() { k.slack("Tell shift leads", &lead, &cell(&out["leadText"]))?; }
    for v in rows(&out["verify"]) {
        let text = format!("New certificate {}, valid to {}. Evidence: {}. Check it with the issuer, then set verified to yes.", cell(&v["certId"]), cell(&v["expires"]), cell(&v["evidence"]));
        let fields = json!({ "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
            "summary": format!("Verify {} for {}", cell(&v["type"]), cell(&v["name"])),
            "description": { "type": "doc", "version": 1, "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": text }] }] } });
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/3/issue";
        k.send("Open verification task", "POST", &url, Req { body: Some(json!({ "fields": fields })), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    if !rows(&out["missing"]).is_empty() || !rows(&out["problems"]).is_empty() { k.slack("Report record gaps", &compliance, &cell(&out["gapText"]))?; }
    if !rows(&out["blockShifts"]).is_empty() {
        if k.approval("Ask compliance to block", &compliance, &cell(&out["blockText"]))? {
            let entries: Vec<Value> = rows(&out["blockShifts"]).iter().map(|s| json!({ "shiftId": s["shiftId"], "date": s["date"], "employeeId": s["employeeId"], "type": s["type"], "blockedOn": data["today"] })).collect();
            k.sheet_append("Record blocks", &sheet, "Blocks", &BLOCK, &entries)?;
            let roster = k.setting("ROSTER_CHANNEL", "#rostering");
            for r in &entries { k.slack("Ask rostering for cover", &roster, &format!("Find cover for shift {} on {} ({}).", cell(&r["shiftId"]), cell(&r["date"]), cell(&r["type"])))?; }
        } else {
            k.slack("Escalate open shifts", &lead, &format!(":rotating_light: Not decided. These shifts still have no valid certificate:\n{}", cell(&out["blockText"])))?;
        }
    }
    k.sheet_append("Append sent log", &sheet, "Sent", &SENT, rows(&out["logRows"]))?;
    Ok(())
}

automation!(build_input, run, act);
