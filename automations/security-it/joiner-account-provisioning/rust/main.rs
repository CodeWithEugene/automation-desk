//! Joiner account provisioning in Okta. See ../README.md.
use adesk::chrono::{Days, NaiveDate};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const FIELDS: [&str; 10] = ["employeeId", "firstName", "lastName", "personalEmail", "department", "title", "managerEmail", "startDate", "type", "endDate"];
const COLUMNS: [&str; 6] = ["employeeId", "login", "status", "reason", "oktaId", "at"];
const TABLE: [(&str, &str); 15] = [("a", "àáâãäåāăą"), ("c", "çćč"), ("d", "đď"), ("e", "èéêëēėęě"), ("g", "ğ"), ("i", "ìíîïīįı"), ("l", "ł"), ("n", "ñńň"), ("o", "òóôõöøōő"), ("r", "ř"), ("s", "šśş"), ("t", "ťţ"), ("u", "ùúûüūůűų"), ("y", "ýÿ"), ("z", "žźż")];
const AUTH: &str = "header:authorization:OKTA_AUTHORIZATION";

#[derive(Deserialize)]
struct Input { now: String, joiners: Vec<Joiner>, roles: Vec<Role>, log: Vec<Entry>, accounts: Vec<Account>, settings: Settings }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Joiner { employee_id: String, first_name: String, last_name: String, personal_email: String, department: String, title: String, manager_email: String, start_date: String, r#type: String, end_date: String }
#[derive(Deserialize)]
struct Role { department: String, title: String, groups: String, privileged: bool }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry { employee_id: String, login: String, status: String, reason: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account { id: String, status: String, login: String, employee_number: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { okta_url: String, domain: String, lead_days: i64 }

fn slug(value: &str) -> String {
    let mut out = String::new();
    for ch in value.to_lowercase().chars() {
        if let Some((k, _)) = TABLE.iter().find(|(_, v)| v.contains(ch)) { out += k; continue; }
        match ch { 'ß' => out += "ss", 'æ' => out += "ae", 'œ' => out += "oe", ' ' | '\'' | '’' | '.' => {} _ => out.push(ch) }
    }
    out
}

fn text(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), other => other.to_string() } }

fn iso(value: &str) -> bool { value.len() == 10 && value.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }) }

fn day(value: &str) -> Option<NaiveDate> { if iso(value) { NaiveDate::parse_from_str(value, "%Y-%m-%d").ok() } else { None } }

fn rows(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let okta = k.setting("OKTA_URL", "https://example.okta.com");
    let lead = k.setting_json("LEAD_DAYS", json!(7))?;
    let now = k.now();
    let joiners = k.sheet_rows("Read joiners", &sheet, "Joiners")?;
    let roles = k.sheet_rows("Read role matrix", &sheet, "Roles")?;
    let log: Vec<Value> = rows(&k.sheet_rows("Read provisioning log", &sheet, "Provisioning")?).filter(|r| !text(&r["employeeId"]).is_empty())
        .map(|r| json!({ "employeeId": text(&r["employeeId"]), "login": text(&r["login"]), "status": text(&r["status"]), "reason": text(&r["reason"]) })).collect();
    let today = day(now.get(..10).unwrap_or("")).ok_or("no date")?;
    let horizon = today.checked_add_days(Days::new(lead.as_u64().ok_or("LEAD_DAYS must be a number")?)).ok_or("bad horizon")?.to_string();
    let due: Vec<Value> = rows(&joiners).filter(|j| !text(&j["employeeId"]).is_empty())
        .map(|j| Value::Object(FIELDS.iter().map(|f| (f.to_string(), json!(text(&j[*f])))).collect()))
        .filter(|j| !log.iter().any(|r| r["employeeId"] == j["employeeId"] && r["status"] == "activated") && !(iso(&text(&j["startDate"])) && text(&j["startDate"]) > horizon)).collect();
    if due.is_empty() { k.stop("Nobody is due"); }
    let clean = |v: String| v.to_lowercase().replace(['"', '\\'], "");
    let mut terms: Vec<String> = vec![];
    for j in &due {
        let login = clean(format!("{}.{}", slug(&text(&j["firstName"])), slug(&text(&j["lastName"]))));
        for t in [format!("profile.employeeNumber eq \"{}\"", clean(text(&j["employeeId"])).to_uppercase()), format!("profile.login sw \"{login}\""), format!("profile.login eq \"{}\"", clean(text(&j["managerEmail"])))] {
            if !terms.contains(&t) { terms.push(t); }
        }
    }
    let search = terms.join(" or ");
    let found = k.fetch("Search Okta", "GET", &format!("{okta}/api/v1/users"), Req { query: &[("search", &search), ("limit", "200")], auth: Some(AUTH), ..Default::default() })?;
    let accounts: Vec<Value> = rows(&found).filter(|u| !text(&u["id"]).is_empty())
        .map(|u| json!({ "id": u["id"], "status": u["status"], "login": text(&u["profile"]["login"]).to_lowercase(), "employeeNumber": text(&u["profile"]["employeeNumber"]) })).collect();
    let roles: Vec<Value> = rows(&roles).filter(|r| !text(&r["department"]).is_empty())
        .map(|r| json!({ "department": text(&r["department"]), "title": text(&r["title"]), "groups": text(&r["groups"]), "privileged": text(&r["privileged"]).to_lowercase() == "yes" })).collect();
    let domain = k.setting("DOMAIN", "example.com");
    Ok(json!({ "now": now, "joiners": due, "log": log, "roles": roles, "accounts": accounts, "settings": { "oktaUrl": okta, "domain": domain, "leadDays": lead } }))
}

// Decide

fn same(a: &str, b: &str) -> bool { a.to_lowercase() == b.to_lowercase() }

fn days_until(value: &str, now: &str) -> Option<i64> { Some((day(value)? - day(now.get(..10)?)?).num_days()) }

fn email(v: &str) -> bool {
    v.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.contains('@') && !v.contains(char::is_whitespace) && b.char_indices().any(|(i, c)| c == '.' && i > 0 && i + 1 < b.len()))
}

/// The role row for a new account, or the first thing that stops it.
fn check<'a>(j: &Joiner, days: Option<i64>, data: &'a Input) -> std::result::Result<&'a Role, String> {
    let checks = [("firstName", !j.first_name.is_empty()), ("lastName", !j.last_name.is_empty()), ("personalEmail", email(&j.personal_email)),
        ("department", !j.department.is_empty()), ("title", !j.title.is_empty()), ("managerEmail", !j.manager_email.is_empty())];
    let missing: Vec<&str> = checks.iter().filter(|c| !c.1).map(|c| c.0).collect();
    if !missing.is_empty() { return Err(format!("missing or invalid {}", missing.join(", "))); }
    let Some(days) = days else { return Err("the start date is not a date (use YYYY-MM-DD)".into()) };
    if days < -14 { return Err("the start date passed more than 14 days ago".into()); }
    if same(&j.r#type, "contractor") && days_until(&j.end_date, &data.now).is_none() { return Err("a contractor needs an end date".into()); }
    let in_dept: Vec<&Role> = data.roles.iter().filter(|r| same(&r.department, &j.department)).collect();
    let role = in_dept.iter().find(|r| same(&r.title, &j.title)).or_else(|| in_dept.iter().find(|r| r.title == "*"));
    let Some(role) = role else { return Err(format!("no role matrix row for {} / {}", j.department, j.title)) };
    if !data.accounts.iter().any(|a| same(&a.login, &j.manager_email) && a.status == "ACTIVE") { return Err("the manager has no active account".into()); }
    let ok = |p: String| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !ok(slug(&j.first_name)) || !ok(slug(&j.last_name)) { return Err("the name cannot be turned into a login automatically".into()); }
    Ok(role)
}

fn run(value: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(value)?;
    let cfg = &data.settings;
    let (mut plans, mut waiting, mut still): (Vec<Value>, Vec<String>, i64) = (vec![], vec![], 0);
    let mut taken: Vec<String> = data.accounts.iter().map(|a| a.login.clone()).chain(data.log.iter().map(|r| r.login.clone()).filter(|l| !l.is_empty())).collect();
    for j in &data.joiners {
        let last = data.log.iter().rfind(|r| r.employee_id == j.employee_id);
        let days = days_until(&j.start_date, &data.now);
        if last.is_some_and(|r| r.status == "activated") || days.is_some_and(|d| d > cfg.lead_days) { continue; }
        let name = format!("{} {}", j.first_name, j.last_name).trim().to_string();
        let account = data.accounts.iter().find(|a| same(&a.employee_number, &j.employee_id));
        let checked = if let Some(a) = account {
            if a.status == "DEPROVISIONED" || a.status == "SUSPENDED" { Err("an old account exists for this employee id, so a person must decide about the rehire".into()) }
            else {
                if a.status == "STAGED" && days.is_some_and(|d| d <= 0) {
                    plans.push(json!({ "action": "activate", "employeeId": j.employee_id, "login": a.login, "manager": j.manager_email,
                        "url": format!("{}/api/v1/users/{}/lifecycle/activate?sendEmail=true", cfg.okta_url, a.id), "subject": format!("{name} can sign in today"),
                        "text": format!("The account {} for {name} is now active. The activation email went to their personal address.", a.login) }));
                } else if a.status == "STAGED" { waiting.push(format!("{} activates on {}", a.login, j.start_date)); }
                continue;
            }
        } else {
            if last.is_some_and(|r| r.status == "declined") { waiting.push(format!("{name}: privileged access was declined")); continue; }
            check(j, days, &data)
        };
        let role = match checked {
            Ok(role) => role,
            Err(reason) => {
                if last.is_some_and(|r| r.status == "blocked" && r.reason == reason) { still += 1; continue; }
                let start = if j.start_date.is_empty() { "unknown" } else { &j.start_date };
                plans.push(json!({ "action": "block", "employeeId": j.employee_id, "login": account.map_or("", |a| a.login.as_str()), "reason": reason,
                    "subject": format!("Joiner blocked: {}", if name.is_empty() { &j.employee_id } else { &name }),
                    "text": format!("{name} ({}), starting {start}, cannot be provisioned: {reason}. Fix the joiner record; the next run picks it up.", j.employee_id) }));
                continue;
            }
        };
        let base = format!("{}.{}", slug(&j.first_name), slug(&j.last_name));
        let mut login = format!("{base}@{}", cfg.domain);
        let mut n = 2;
        while taken.contains(&login) { login = format!("{base}{n}@{}", cfg.domain); n += 1; }
        taken.push(login.clone());
        let live = days.is_some_and(|d| d <= 0);
        let groups: Vec<&str> = role.groups.split(';').map(str::trim).filter(|g| !g.is_empty()).collect();
        let profile = json!({ "firstName": j.first_name, "lastName": j.last_name, "login": login, "email": login, "secondEmail": j.personal_email,
            "employeeNumber": j.employee_id, "department": j.department, "title": j.title, "manager": j.manager_email });
        let question = if role.privileged { format!("{name} starts {} as {} ({}), a privileged role with {} group(s). Create {login}?", j.start_date, j.title, j.department, groups.len()) } else { String::new() };
        let state = if live { "It is active now.".to_string() } else { format!("It stays inactive until {}.", j.start_date) };
        plans.push(json!({ "action": if role.privileged { "approve" } else { "create" }, "employeeId": j.employee_id, "login": login, "manager": j.manager_email,
            "status": if live { "activated" } else { "staged" }, "url": format!("{}/api/v1/users?activate={live}", cfg.okta_url), "body": { "profile": profile, "groupIds": groups },
            "question": question, "subject": format!("Account for {name}"), "text": format!("{login} was created for {name} with {} group(s). {state}", groups.len()) }));
    }
    let count = |action: &str| plans.iter().filter(|p| p["action"] == action).count();
    let mut lines: Vec<String> = vec![];
    if !plans.is_empty() || !waiting.is_empty() || still > 0 {
        lines.push(format!("Joiners: {} to create, {} awaiting approval, {} to activate, {} newly blocked, {still} still blocked.", count("create"), count("approve"), count("activate"), count("block")));
        lines.extend(waiting.iter().map(|w| format!("- {w}")));
    }
    Ok(json!({ "plans": plans, "summary": lines.join("\n") }))
}

// Act

fn record(k: &mut Kit, step: &str, p: &Value, now: &Value, fields: Value) -> Result<()> {
    let mut row = json!({ "employeeId": p["employeeId"], "login": p["login"], "at": now });
    for (key, v) in fields.as_object().into_iter().flatten() { row[key] = v.clone(); }
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append(step, &sheet, "Provisioning", &COLUMNS, &[row])?;
    Ok(())
}

fn mail(k: &mut Kit, step: &str, p: &Value) -> Result<()> {
    let s = |key: &str| p[key].as_str().unwrap_or_default();
    k.gmail(step, s("manager"), s("subject"), s("text"))?;
    Ok(())
}

fn create(k: &mut Kit, p: &Value, now: &Value, steps: [&str; 3]) -> Result<()> {
    let made = k.send(steps[0], "POST", p["url"].as_str().unwrap_or_default(), Req { body: Some(p["body"].clone()), auth: Some(AUTH), ..Default::default() })?;
    record(k, steps[1], p, now, json!({ "status": p["status"], "oktaId": made["id"] }))?;
    mail(k, steps[2], p)
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("IT_CHANNEL", "#it-onboarding");
    let now = &input["now"];
    if let Some(summary) = out["summary"].as_str().filter(|s| !s.is_empty()) { k.slack("Post morning summary", &channel, summary)?; }
    for p in rows(&out["plans"]) {
        let s = |key: &str| p[key].as_str().unwrap_or_default();
        match s("action") {
            "create" => create(k, p, now, ["Create account", "Record account", "Tell manager"])?,
            "approve" => {
                if k.approval("Ask IT to approve", &channel, s("question"))? { create(k, p, now, ["Create privileged account", "Record privileged account", "Tell privileged manager"])?; }
                else { record(k, "Record refusal", p, now, json!({ "status": "declined", "reason": "Privileged access not approved" }))?; }
            }
            "activate" => {
                k.send("Activate account", "POST", s("url"), Req { auth: Some(AUTH), ..Default::default() })?;
                record(k, "Record activation", p, now, json!({ "status": "activated" }))?;
                mail(k, "Tell manager it is live", p)?;
            }
            _ => {
                let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
                let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": s("subject"), "description": s("text") } });
                k.send("Open HR ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
                record(k, "Record block", p, now, json!({ "status": "blocked", "reason": s("reason") }))?;
            }
        }
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
