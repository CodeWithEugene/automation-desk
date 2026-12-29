//! Plan each new hire's tasks against working days, open the work, ask before access and chase what is late.
use adesk::chrono::{Datelike, Days, NaiveDate, Weekday};
use adesk::{automation, json, Deserialize, Kit, Req, Result, Value};
use std::collections::HashMap;

const LOG: [&str; 5] = ["loggedAt", "hireId", "taskId", "status", "due"];
const LISTS: [&str; 9] = ["tickets", "approvals", "managerTasks", "welcome", "reminders", "escalations", "cancel", "revoke", "problems"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { lead_days: i64, soon_days: i64 }
#[derive(Deserialize)]
struct Input { now: String, today: String, hires: Vec<Value>, tasks: Vec<Value>, log: Vec<Value>, holidays: Vec<String>, settings: Settings }

fn cell(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn int(v: &Value) -> i64 { v.as_i64().or_else(|| cell(v).trim().parse().ok()).unwrap_or(0) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let country = k.setting("COUNTRY", "US");
    let settings = json!({ "leadDays": k.setting_json("LEAD_DAYS", json!(5))?, "soonDays": k.setting_json("SOON_DAYS", json!(2))? });
    let hires = k.sheet_rows("Read new hires", &sheet, "Hires")?;
    let tasks = k.sheet_rows("Read task template", &sheet, "Template")?;
    let log = k.sheet_rows("Read task log", &sheet, "Tasks")?;
    let now = k.now();
    let year: i32 = now.get(..4).ok_or("no date")?.parse()?;
    let url = "https://date.nager.at/api/v3/PublicHolidays";
    let this_year = k.fetch("Fetch holidays this year", "GET", &format!("{url}/{year}/{country}"), Req::default())?;
    let next_year = k.fetch("Fetch holidays next year", "GET", &format!("{url}/{}/{country}", year + 1), Req::default())?;
    let holidays: Vec<Value> = rows(&this_year).iter().chain(rows(&next_year)).filter(|h| h["global"] == true && rows(&h["types"]).iter().any(|t| t == "Public"))
        .map(|h| h["date"].clone()).collect();
    let keep = |v: &Value, key: &str| rows(v).iter().filter(|r| !cell(&r[key]).is_empty()).cloned().collect::<Vec<_>>();
    Ok(json!({ "now": now, "today": now.get(..10), "hires": keep(&hires, "hireId"), "tasks": keep(&tasks, "taskId"), "log": keep(&log, "hireId"),
        "holidays": holidays, "settings": settings }))
}

// Decide

fn split(v: &Value) -> Vec<String> { cell(v).split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect() }
fn yes(v: &Value) -> bool { *v == true || cell(v).to_lowercase() == "yes" }
fn parse(text: &str) -> Option<NaiveDate> {
    let shaped = text.len() == 10 && text.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    shaped.then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()).flatten()
}

fn working(day: NaiveDate, holidays: &[String]) -> bool { !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) && !holidays.contains(&day.to_string()) }

fn add_working(mut day: NaiveDate, n: i64, holidays: &[String]) -> NaiveDate {
    let mut left = n.abs();
    while left > 0 {
        let next = if n > 0 { day.checked_add_days(Days::new(1)) } else { day.checked_sub_days(Days::new(1)) };
        let Some(next) = next else { break };
        day = next;
        if working(day, holidays) { left -= 1; }
    }
    day
}

fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    !local.is_empty() && domain.len() > 2 && domain[1..domain.len() - 1].contains('.') && !domain.contains('@') && !email.chars().any(|c| c.is_whitespace() || ",;<>\"".contains(c))
}

fn entry(hire: &Value, task: &Value, due: &str) -> Value {
    json!({ "hireId": hire["hireId"], "name": hire["name"], "taskId": task["taskId"], "title": task["title"], "owner": task["owner"], "due": due })
}

type Out = HashMap<&'static str, Vec<Value>>;
type State = HashMap<(String, String), String>;

fn push(out: &mut Out, key: &'static str, v: Value) { out.entry(key).or_default().push(v); }

fn plan_hire(out: &mut Out, hire: &Value, data: &Input, state: &State, today: NaiveDate) {
    let id = cell(&hire["hireId"]);
    let Some(start) = parse(&cell(&hire["startDate"])) else {
        push(out, "problems", json!(format!("{id}: start date \"{}\" is not a YYYY-MM-DD date", cell(&hire["startDate"]))));
        return;
    };
    let h = &data.holidays;
    let mine: Vec<&Value> = data.tasks.iter().filter(|t| t["appliesTo"] == "*" || split(&t["appliesTo"]).iter().any(|a| hire["role"] == a.as_str() || hire["employment"] == a.as_str())).collect();
    let soon = today >= add_working(start, -data.settings.soon_days, h);
    let mut welcome = vec![];
    for &t in &mine {
        let task = cell(&t["taskId"]);
        let due = add_working(start, int(&t["offsetDays"]), h);
        let s = state.get(&(id.clone(), task.clone())).map(String::as_str);
        let depends = cell(&t["dependsOn"]);
        if matches!(s, Some("done" | "cancelled" | "revoke_requested")) { continue; }
        if !depends.is_empty() && !data.tasks.iter().any(|x| cell(&x["taskId"]) == depends) {
            push(out, "problems", json!(format!("{task}: depends on unknown task {depends}")));
            continue;
        }
        let waiting = !depends.is_empty() && mine.iter().any(|x| cell(&x["taskId"]) == depends) && state.get(&(id.clone(), depends.clone())).map(String::as_str) != Some("done");
        let mut item = entry(hire, t, &due.to_string());
        if yes(&t["blocking"]) && soon && due <= today {
            let mut late = item.clone();
            late["why"] = json!(if s == Some("open") { "not done".into() } else if waiting { format!("waiting for {depends}") } else { "not started".into() });
            push(out, "escalations", late);
        } else if s == Some("open") && due < today {
            push(out, "reminders", item.clone());
        }
        if s == Some("open") || waiting || today < add_working(due, -data.settings.lead_days, h) { continue; }
        let item = item.take();
        if yes(&t["sensitive"]) { push(out, "approvals", item); }
        else if t["owner"] == "hire" { welcome.push(item); }
        else { push(out, if t["owner"] == "manager" { "managerTasks" } else { "tickets" }, item); }
    }
    if welcome.is_empty() { return; }
    let email = cell(&hire["personalEmail"]).trim().to_string();
    if !valid_email(&email) {
        push(out, "problems", json!(format!("{id}: no usable personal email, so {} task(s) were not sent", welcome.len())));
        return;
    }
    let mut lines = vec![format!("Hello {},", cell(&hire["name"])), String::new(), "Please do the following:".into()];
    lines.extend(welcome.iter().map(|w| format!("- {} (by {})", cell(&w["title"]), cell(&w["due"]))));
    lines.extend([String::new(), "Reply to this email if anything is unclear.".into()]);
    push(out, "welcome", json!({ "hireId": id, "email": email, "subject": format!("Before your first day on {}", cell(&hire["startDate"])), "text": lines.join("\n") }));
    for w in welcome { push(out, "welcomeRows", w); }
}

fn run(input: Value) -> Result<Value> {
    let data: Input = adesk::Deserialize::deserialize(&input)?;
    let today = parse(&data.today).ok_or("today is not a date")?;
    let is_open = working(today, &data.holidays);
    let state: State = data.log.iter().map(|r| ((cell(&r["hireId"]), cell(&r["taskId"])), cell(&r["status"]))).collect();
    let mut out: Out = LISTS.iter().chain(&["welcomeRows"]).map(|k| (*k, vec![])).collect();
    for hire in data.hires.iter().filter(|_| is_open) {
        if hire["status"] == "withdrawn" {
            for t in &data.tasks {
                let s = state.get(&(cell(&hire["hireId"]), cell(&t["taskId"]))).map(String::as_str);
                if yes(&t["sensitive"]) && matches!(s, Some("open" | "done")) { push(&mut out, "revoke", entry(hire, t, &data.today)); }
                else if s == Some("open") { push(&mut out, "cancel", entry(hire, t, &data.today)); }
            }
        } else if hire["status"] == "active" {
            plan_hire(&mut out, hire, &data, &state, today);
        }
    }
    let lines = |key: &str, tail: &dyn Fn(&Value) -> String| out[key].iter().map(|i| format!("- {} ({}): {}{}", cell(&i["name"]), cell(&i["hireId"]), cell(&i["title"]), tail(i))).collect::<Vec<_>>().join("\n");
    let status = if !is_open { "closed_day" } else if LISTS.iter().any(|k| !out[k].is_empty()) { "work" } else { "nothing" };
    let approval = format!("Access requests for new hires:\n{}\nOpen these tickets?", lines("approvals", &|i| format!(", needed by {}", cell(&i["due"]))));
    let manager = format!("Manager tasks for new hires:\n{}", lines("managerTasks", &|i| format!(", by {}", cell(&i["due"]))));
    let reminder = format!("Overdue onboarding tasks:\n{}", lines("reminders", &|i| format!(" ({}), was due {}", cell(&i["owner"]), cell(&i["due"]))));
    let escalation = format!("Blocking tasks for people who start now:\n{}", lines("escalations", &|i| format!(", {}, due {}", cell(&i["why"]), cell(&i["due"]))));
    let problem = format!("Onboarding data problems:\n{}", out["problems"].iter().map(|p| format!("- {}", cell(p))).collect::<Vec<_>>().join("\n"));
    let mut result = json!({ "status": status, "loggedAt": data.now, "approvalText": approval, "managerText": manager, "reminderText": reminder, "escalationText": escalation, "problemText": problem });
    for (key, list) in out { result[key] = Value::Array(list); }
    Ok(result)
}

// Act

struct Ctx { sheet: String, now: String }

impl Ctx {
    fn log(&self, k: &mut Kit, step: &str, items: &Value, status: &str) -> Result<()> {
        let entries: Vec<Value> = rows(items).iter().map(|i| json!({ "loggedAt": self.now, "hireId": i["hireId"], "taskId": i["taskId"], "status": status, "due": i["due"] })).collect();
        k.sheet_append(step, &self.sheet, "Tasks", &LOG, &entries)?;
        Ok(())
    }
}

fn ticket(k: &mut Kit, step: &str, item: &Value, prefix: &str, description: &str) -> Result<()> {
    let fields = json!({ "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
        "summary": format!("{prefix}{} for {} [{}/{}]", cell(&item["title"]), cell(&item["name"]), cell(&item["hireId"]), cell(&item["taskId"])),
        "description": { "type": "doc", "version": 1, "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": description }] }] } });
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/3/issue";
    k.send(step, "POST", &url, Req { body: Some(json!({ "fields": fields })), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let ctx = Ctx { sheet: k.setting("SHEET_ID", "YOUR_SHEET_ID"), now: cell(&data["now"]) };
    let (hr, ops) = (k.setting("HR_CHANNEL", "#people-ops"), k.setting("OPS_CHANNEL", "#onboarding"));
    let (lead, it) = (k.setting("LEAD_CHANNEL", "#people-leads"), k.setting("IT_CHANNEL", "#it-approvals"));
    for t in rows(&out["tickets"]) { ticket(k, "Open task ticket", t, "", &format!("Owner: {}. Due {}.", cell(&t["owner"]), cell(&t["due"])))?; }
    ctx.log(k, "Log ticket tasks", &out["tickets"], "open")?;
    for w in rows(&out["welcome"]) { k.gmail("Email new hire", &cell(&w["email"]), &cell(&w["subject"]), &cell(&w["text"]))?; }
    ctx.log(k, "Log emailed tasks", &out["welcomeRows"], "open")?;
    if !rows(&out["managerTasks"]).is_empty() {
        k.slack("Post manager tasks", &ops, &cell(&out["managerText"]))?;
        ctx.log(k, "Log manager tasks", &out["managerTasks"], "open")?;
    }
    if !rows(&out["approvals"]).is_empty() {
        if k.approval("Ask IT lead", &it, &cell(&out["approvalText"]))? {
            for a in rows(&out["approvals"]) { ticket(k, "Open access ticket", a, "", &format!("Approved access request. Due {}.", cell(&a["due"])))?; }
            ctx.log(k, "Log access tasks", &out["approvals"], "open")?;
        } else {
            k.slack("Say access is held", &hr, "Access tickets were not approved and were not opened. They will be asked again on the next working day.")?;
        }
    }
    for (list, step, channel, text) in [("reminders", "Remind owners", &ops, "reminderText"), ("escalations", "Alert people lead", &lead, "escalationText"), ("problems", "Report data problems", &hr, "problemText")] {
        if !rows(&out[list]).is_empty() { k.slack(step, channel, &cell(&out[text]))?; }
    }
    ctx.log(k, "Log cancelled tasks", &out["cancel"], "cancelled")?;
    for r in rows(&out["revoke"]) { ticket(k, "Open revoke ticket", r, "Remove access: ", "The offer was withdrawn. Check what was granted and remove it.")?; }
    ctx.log(k, "Log revoke requests", &out["revoke"], "revoke_requested")
}

automation!(build_input, run, act);
