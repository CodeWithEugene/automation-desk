//! Product qualified lead alerts from PostHog usage and HubSpot context. See ../README.md.
use adesk::chrono::{DateTime, Duration, SecondsFormat};
use adesk::{json, Kit, Req, Result, Value};
use std::collections::HashMap;

const HUB: &str = "https://api.hubapi.com/crm";
const AUTH: Option<&str> = Some("bearer:HUBSPOT_ACCESS_TOKEN");
const COLUMNS: [&str; 6] = ["domain", "action", "score", "ownerId", "taskId", "at"];
const FIELDS: [&str; 9] = ["domain", "active7", "prev7", "invites", "integrations", "limits", "pricing", "lastUser", "lastSeen"];
const QUERY: &str = concat!("SELECT splitByChar('@', lower(person.properties.email))[2] AS domain, uniqIf(person_id, timestamp >= now() - INTERVAL 7 DAY) AS active7, ",
    "uniqIf(person_id, timestamp < now() - INTERVAL 7 DAY) AS prev7, countIf(event = 'user invited' AND timestamp >= now() - INTERVAL 7 DAY) AS invites, ",
    "countIf(event = 'integration connected') AS integrations, countIf(event = 'usage limit reached' AND timestamp >= now() - INTERVAL 7 DAY) AS limits, ",
    "countIf(event = '$pageview' AND properties.$pathname LIKE '/pricing%' AND timestamp >= now() - INTERVAL 7 DAY) AS pricing, ",
    "argMax(person.properties.email, timestamp) AS last_user, max(timestamp) AS last_seen FROM events ",
    "WHERE timestamp >= now() - INTERVAL 14 DAY AND person.properties.email LIKE '%@%' GROUP BY domain ORDER BY active7 DESC, domain LIMIT 100");

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn int(v: &Value) -> i64 { v.as_i64().or_else(|| v.as_str().and_then(|t| t.parse().ok())).unwrap_or(0) }
/// Ids arrive as text or numbers; an empty one is no id.
fn id(v: &Value) -> Value {
    match v { Value::String(t) if !t.is_empty() => v.clone(), Value::Number(n) => json!(n.to_string()), _ => Value::Null }
}
fn stamp(at: &str) -> f64 { DateTime::parse_from_rfc3339(at).map(|t| t.timestamp_millis() as f64 / 1000.0).unwrap_or(f64::NAN) }
fn sheet_id(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

// Collect

fn hub(k: &mut Kit, step: &str, path: &str, body: Value) -> Result<Vec<Value>> {
    let reply = k.fetch(step, "POST", &format!("{HUB}{path}"), Req { body: Some(body), auth: AUTH, soft: true, ..Default::default() })?;
    Ok(list(&reply["results"]).to_vec())
}

fn ids(values: &[String]) -> Value { values.iter().map(|i| json!({ "id": i })).collect() }

fn build_input(k: &mut Kit) -> Result<Value> {
    let url = format!("{}/api/projects/{}/query/", k.setting("POSTHOG_HOST", "https://us.posthog.com"), k.setting("POSTHOG_PROJECT", "12345"));
    let body = json!({ "name": "pql accounts", "query": { "kind": "HogQLQuery", "query": QUERY } });
    let reply = k.fetch("Query product usage", "POST", &url, Req { body: Some(body), auth: Some("bearer:POSTHOG_API_KEY"), ..Default::default() })?;
    let usage: Vec<Value> = list(&reply["results"]).iter().map(|row| Value::Object(FIELDS.iter().enumerate().map(|(i, f)| (f.to_string(), row[i].clone())).collect())).collect();

    let domains: Vec<&Value> = usage.iter().map(|u| &u["domain"]).collect();
    let found = hub(k, "Search companies", "/objects/2026-09/companies/search", json!({ "filterGroups": [{ "filters": [{ "propertyName": "domain", "operator": "IN", "values": domains }] }],
        "properties": ["name", "domain", "lifecyclestage", "hubspot_owner_id", "numberofemployees"], "limit": 200 }))?;
    let links = hub(k, "Link deals", "/associations/2026-09/companies/deals/batch/read", json!({ "inputs": found.iter().map(|c| json!({ "id": c["id"] })).collect::<Vec<_>>() }))?;
    let pairs: Vec<(String, Value)> = links.iter().flat_map(|r| list(&r["to"]).iter().map(move |t| (s(&id(&t["toObjectId"])).to_string(), id(&r["from"]["id"])))).collect();
    let deal_ids: Vec<String> = pairs.iter().take(100).map(|p| p.0.clone()).collect();
    let deals = hub(k, "Read deals", "/objects/2026-09/deals/batch/read", json!({ "properties": ["dealname", "hs_is_closed", "hubspot_owner_id"], "inputs": ids(&deal_ids) }))?;
    let owners = k.fetch("List owners", "GET", &format!("{HUB}/owners/2026-09?limit=500"), Req { auth: AUTH, ..Default::default() })?;
    let sheet = sheet_id(k);
    let rows = k.sheet_rows("Read alert log", &sheet, "Alerts")?;
    let rows: Vec<&Value> = list(&rows).iter().filter(|r| !s(&r["domain"]).is_empty()).collect();
    let task_ids: Vec<String> = rows.iter().filter(|r| r["action"] == "task" && !id(&r["taskId"]).is_null()).map(|r| s(&id(&r["taskId"])).to_string()).collect();
    let tasks = hub(k, "Check earlier tasks", "/objects/2026-09/tasks/batch/read", json!({ "properties": ["hs_task_status"], "inputs": ids(&task_ids[task_ids.len().saturating_sub(100)..]) }))?;

    let company_of: HashMap<String, Value> = pairs.into_iter().collect();
    let companies: Vec<Value> = found.iter().map(|c| {
        let p = &c["properties"];
        let name = if s(&p["name"]).is_empty() { &p["domain"] } else { &p["name"] };
        json!({ "id": c["id"], "name": name, "domain": s(&p["domain"]).to_lowercase(), "stage": s(&p["lifecyclestage"]), "ownerId": id(&p["hubspot_owner_id"]), "employees": int(&p["numberofemployees"]) })
    }).collect();
    let deals: Vec<Value> = deals.iter().map(|d| {
        let p = &d["properties"];
        let name = if s(&p["dealname"]).is_empty() { &d["id"] } else { &p["dealname"] };
        json!({ "id": d["id"], "companyId": company_of.get(s(&d["id"])), "open": p["hs_is_closed"] != "true", "ownerId": id(&p["hubspot_owner_id"]), "name": name })
    }).collect();
    let owners: Vec<Value> = list(&owners["results"]).iter().map(|o| {
        let full = format!("{} {}", s(&o["firstName"]), s(&o["lastName"])).trim().to_string();
        json!({ "id": id(&o["id"]), "name": if full.is_empty() { o["email"].clone() } else { json!(full) }, "active": o["archived"] != true })
    }).collect();
    let ledger: Vec<Value> = rows.iter().map(|r| json!({ "domain": r["domain"], "action": r["action"], "score": int(&r["score"]), "ownerId": id(&r["ownerId"]), "taskId": id(&r["taskId"]), "at": r["at"] })).collect();
    let tasks: Vec<Value> = tasks.iter().map(|t| json!({ "id": t["id"], "status": t["properties"]["hs_task_status"] })).collect();
    let mut settings = json!({});
    for (key, env, value) in [("minScore", "MIN_SCORE", json!(50)), ("hotScore", "HOT_SCORE", json!(70)), ("minActive", "MIN_ACTIVE", json!(2)), ("cooldownDays", "COOLDOWN_DAYS", json!(14)),
        ("rescoreJump", "RESCORE_JUMP", json!(20)), ("escalateDays", "ESCALATE_DAYS", json!(3)), ("staleHours", "STALE_HOURS", json!(24)), ("maxPerRep", "MAX_PER_REP", json!(5)),
        ("reps", "REPS", json!(["101", "102"])), ("excluded", "EXCLUDED_DOMAINS", json!(["gmail.com", "outlook.com", "yahoo.com", "hotmail.com", "icloud.com", "proton.me", "ourcompany.example.com"]))] {
        settings[key] = k.setting_json(env, value)?;
    }
    settings["successOwner"] = json!(k.setting("SUCCESS_OWNER", "201"));
    Ok(json!({ "now": k.now(), "truncated": usage.len() >= 100, "usage": usage, "companies": companies, "deals": deals, "owners": owners, "ledger": ledger, "tasks": tasks, "settings": settings }))
}

// Decide

fn growing(u: &Value) -> bool { int(&u["active7"]) as f64 >= int(&u["prev7"]) as f64 * 1.5 && int(&u["active7"]) - int(&u["prev7"]) >= 2 }

/// Every point is named, so a rep can see why an account was raised.
fn score(u: &Value, company: Option<&Value>) -> (i64, Vec<String>) {
    let n = int(&u["active7"]);
    let size = company.map_or(0, |c| int(&c["employees"]));
    let parts = [(if n >= 8 { 35 } else if n >= 3 { 25 } else { 0 }, format!("{n} people active this week")), (if growing(u) { 15 } else { 0 }, format!("up from {} people the week before", u["prev7"])),
        (if int(&u["invites"]) >= 2 { 15 } else { 0 }, format!("{} invitations sent", u["invites"])), (if int(&u["integrations"]) >= 1 { 15 } else { 0 }, "connected an integration".into()),
        (if int(&u["limits"]) >= 1 { 20 } else { 0 }, "hit a plan limit".into()), (if int(&u["pricing"]) >= 2 { 10 } else { 0 }, format!("{} visits to pricing", u["pricing"])),
        (if (20..=2000).contains(&size) { 10 } else { 0 }, format!("{size} employees"))];
    (parts.iter().map(|p| p.0).sum(), parts.into_iter().filter(|p| p.0 > 0).map(|p| p.1).collect())
}

#[derive(Default)]
struct Out { tasks: Vec<Value>, deal_notes: Vec<Value>, unknown: Vec<Value>, escalations: Vec<Value>, deferred: Vec<String>, rows: Vec<Value> }

impl Out {
    fn into_json(self, status: &str, message: String) -> Value {
        json!({ "status": status, "tasks": self.tasks, "dealNotes": self.deal_notes, "unknown": self.unknown, "escalations": self.escalations, "deferred": self.deferred, "rows": self.rows, "message": message })
    }
}

struct Desk<'a> { data: &'a Value, people: HashMap<&'a str, &'a str>, load: HashMap<&'a str, i64>, given: HashMap<String, i64>, out: Out }

impl<'a> Desk<'a> {
    fn cfg(&self, key: &str) -> i64 { int(&self.data["settings"][key]) }
    fn age(&self, at: &Value) -> i64 { ((stamp(s(&self.data["now"])) - stamp(s(at))) / 86400.0).floor() as i64 }
    fn given(&self, rep: &str) -> i64 { self.given.get(rep).copied().unwrap_or(0) }
    fn company(&self, domain: &str) -> Option<&'a Value> {
        list(&self.data["companies"]).iter().filter(|c| c["domain"] == domain)
            .min_by_key(|c| (c["stage"] != "customer", !self.people.contains_key(s(&c["ownerId"])), int(&c["id"])))
    }
    fn quiet(&self, domain: &str, points: i64) -> bool {
        let last = list(&self.data["ledger"]).iter().filter(|r| r["domain"] == domain && ["task", "deal", "unknown"].contains(&s(&r["action"])))
            .min_by(|a, b| stamp(s(&b["at"])).total_cmp(&stamp(s(&a["at"]))));
        last.is_some_and(|r| self.age(&r["at"]) < self.cfg("cooldownDays") && points - int(&r["score"]) < self.cfg("rescoreJump"))
    }
    fn pick(&self, preferred: &str) -> Option<String> {
        if self.people.contains_key(preferred) { return Some(preferred.into()); }
        list(&self.data["settings"]["reps"]).iter().map(s).filter(|r| self.people.contains_key(r) && self.given(r) < self.cfg("maxPerRep"))
            .min_by_key(|r| self.load.get(r).copied().unwrap_or(0) + self.given(r)).map(String::from)
    }

    fn account(&mut self, u: &Value, company: Option<&Value>, points: i64, reasons: &[String]) {
        let domain = s(&u["domain"]);
        let customer = company.is_some_and(|c| c["stage"] == "customer");
        if self.quiet(domain, points) || (customer && !(int(&u["limits"]) >= 1 || growing(u))) { return; }
        let why = format!("{}. Last active user: {}.", reasons.join(", "), s(&u["lastUser"]));
        let now = self.data["now"].clone();
        let row = |action: &str, owner: Value| json!({ "domain": domain, "action": action, "score": points, "ownerId": owner, "taskId": null, "at": now });
        let Some(company) = company else {
            self.out.unknown.push(json!({ "domain": domain, "score": points, "text": format!("Not in the CRM: {domain}, score {points}. {why} Create the company if it fits.") }));
            self.out.rows.push(row("unknown", Value::Null));
            return;
        };
        let name = s(&company["name"]);
        let deal = list(&self.data["deals"]).iter().find(|d| d["companyId"] == company["id"] && d["open"] == true);
        if let Some(deal) = deal.filter(|_| !customer) {
            let owner = self.people.get(s(&deal["ownerId"]));
            let text = format!("{}: usage is up on your open deal {}. {name}, score {points}. {why}", owner.copied().unwrap_or("No active owner"), s(&deal["name"]));
            self.out.rows.push(row("deal", if owner.is_some() { deal["ownerId"].clone() } else { Value::Null }));
            self.out.deal_notes.push(json!({ "domain": domain, "score": points, "text": text }));
            return;
        }
        let preferred = if customer { &self.data["settings"]["successOwner"] } else { &company["ownerId"] };
        let Some(owner) = self.pick(s(preferred)).filter(|o| self.given(o) < self.cfg("maxPerRep")) else {
            self.out.deferred.push(domain.into());
            return;
        };
        *self.given.entry(owner.clone()).or_default() += 1;
        let hot = points >= self.cfg("hotScore");
        let due = DateTime::parse_from_rfc3339(s(&self.data["now"])).map(|t| (t.to_utc() + Duration::days(if hot { 0 } else { 1 })).to_rfc3339_opts(SecondsFormat::Millis, true)).unwrap_or_default();
        let kind = if customer { "expansion" } else { "new" };
        self.out.tasks.push(json!({ "domain": domain, "companyId": company["id"], "kind": kind, "ownerId": owner, "ownerName": self.people[owner.as_str()], "score": points,
            "priority": if hot { "HIGH" } else { "MEDIUM" }, "dueAt": due, "subject": format!("{}: {name} (score {points})", if customer { "Expansion" } else { "Product qualified" }), "body": why }));
    }

    fn escalate(&mut self) {
        let ledger = list(&self.data["ledger"]);
        for r in ledger {
            let task = &r["taskId"];
            let open = list(&self.data["tasks"]).iter().any(|t| t["id"] == *task && t["status"] != "COMPLETED");
            if r["action"] != "task" || !open || self.age(&r["at"]) < self.cfg("escalateDays") || ledger.iter().any(|x| x["action"] == "escalated" && x["taskId"] == *task) { continue; }
            let name = self.people.get(s(&r["ownerId"])).copied().unwrap_or("no longer active");
            let text = format!("Still open after {} days: the follow-up for {} (score {}), owner {name}.", self.age(&r["at"]), s(&r["domain"]), r["score"]);
            self.out.escalations.push(json!({ "domain": r["domain"], "taskId": task, "ownerId": r["ownerId"], "score": r["score"], "text": text }));
        }
    }
}

fn run(data: Value) -> Result<Value> {
    let cfg = &data["settings"];
    let people: HashMap<&str, &str> = list(&data["owners"]).iter().filter(|o| o["active"] == true).map(|o| (s(&o["id"]), s(&o["name"]))).collect();
    let mut d = Desk { data: &data, people, load: HashMap::new(), given: HashMap::new(), out: Out::default() };
    for rep in list(&cfg["reps"]).iter().map(s) {
        let n = list(&data["ledger"]).iter().filter(|x| x["action"] == "task" && x["ownerId"] == rep && d.age(&x["at"]) < 30).count();
        d.load.insert(rep, n as i64);
    }
    let usage = list(&data["usage"]);
    let newest = usage.iter().map(|u| stamp(s(&u["lastSeen"]))).fold(0.0, f64::max);
    if usage.is_empty() || (stamp(s(&data["now"])) - newest) / 3600.0 > cfg["staleHours"].as_f64().unwrap_or(0.0) {
        return Ok(d.out.into_json("stale", format!("No product usage newer than {} hours. Check event tracking before trusting a quiet day.", cfg["staleHours"])));
    }
    let mut scored = vec![];
    for u in usage {
        if list(&cfg["excluded"]).contains(&u["domain"]) || int(&u["active7"]) < d.cfg("minActive") { continue; }
        let company = d.company(s(&u["domain"]));
        let (points, reasons) = score(u, company);
        if points >= d.cfg("minScore") { scored.push((u, company, points, reasons)); }
    }
    scored.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| s(&a.0["domain"]).cmp(s(&b.0["domain"]))));
    for (u, company, points, reasons) in &scored { d.account(u, *company, *points, reasons); }
    d.escalate();
    let out = d.out;
    let mut message = vec![format!("Product qualified accounts: {} task(s), {} on open deals, {} not in the CRM, {} overdue.", out.tasks.len(), out.deal_notes.len(), out.unknown.len(), out.escalations.len())];
    if data["truncated"] == true { message.push("The usage query hit its row limit, so quieter accounts were not scored.".into()); }
    if !out.deferred.is_empty() { message.push(format!("Waiting for a free rep: {}.", out.deferred.join(", "))); }
    Ok(out.into_json("ok", message.join("\n")))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (sales, lead, sheet) = (k.setting("SALES_CHANNEL", "#pql"), k.setting("LEAD_CHANNEL", "#sales-leads"), sheet_id(k));
    if out["status"] != "ok" { return k.slack("Report broken tracking", &lead, &format!(":warning: {}", s(&out["message"]))).map(drop); }
    k.slack("Post summary", &sales, s(&out["message"]))?;
    for (i, t) in list(&out["tasks"]).iter().enumerate() {
        let body = json!({ "properties": { "hs_timestamp": t["dueAt"], "hs_task_subject": t["subject"], "hs_task_body": t["body"], "hubspot_owner_id": t["ownerId"], "hs_task_status": "NOT_STARTED", "hs_task_priority": t["priority"] },
            "associations": [{ "to": { "id": t["companyId"] }, "types": [{ "associationCategory": "HUBSPOT_DEFINED", "associationTypeId": 192 }] }] });
        let reply = k.send("Create follow-up task", "POST", &format!("{HUB}/objects/2026-09/tasks"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
        let made = if reply.is_array() { &reply[i] } else { &reply };
        let row = json!({ "domain": t["domain"], "action": "task", "score": t["score"], "ownerId": t["ownerId"], "taskId": id(&made["id"]), "at": input["now"] });
        k.sheet_append("Log tasks", &sheet, "Alerts", &COLUMNS, &[row])?;
    }
    for note in list(&out["dealNotes"]) { k.slack("Tell the deal owner", &sales, s(&note["text"]))?; }
    for note in list(&out["unknown"]) { k.slack("Flag missing company", &sales, s(&note["text"]))?; }
    k.sheet_append("Log notes", &sheet, "Alerts", &COLUMNS, list(&out["rows"]))?;
    for e in list(&out["escalations"]) { k.slack("Tell the sales lead", &lead, s(&e["text"]))?; }
    let rows: Vec<Value> = list(&out["escalations"]).iter().map(|e| json!({ "domain": e["domain"], "action": "escalated", "score": e["score"], "ownerId": e["ownerId"], "taskId": e["taskId"], "at": input["now"] })).collect();
    k.sheet_append("Log escalations", &sheet, "Alerts", &COLUMNS, &rows)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
