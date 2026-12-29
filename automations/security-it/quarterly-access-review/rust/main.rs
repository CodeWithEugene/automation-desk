//! Run a quarterly access review as a daily campaign with decisions, removals and evidence. See ../README.md.
use adesk::chrono::{DateTime, Duration, SecondsFormat, Utc};
use adesk::{encode, json, Kit, Req, Result, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

const ITEM_COLUMNS: [&str; 12] = ["campaign", "itemId", "app", "appId", "userId", "username", "role", "flags", "suggestion", "reviewer", "decision", "decidedBy"];
const EVENT_COLUMNS: [&str; 4] = ["campaign", "event", "itemId", "at"];
const AUTH: &str = "header:Authorization:OKTA_AUTH_HEADER";

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn lower(v: &Value) -> String { text(v).to_lowercase() }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn okta(k: &Kit) -> String { k.setting("OKTA_URL", "https://example.okta.com") }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn parse(t: &str) -> Result<DateTime<Utc>> { Ok(DateTime::parse_from_rfc3339(t)?.with_timezone(&Utc)) }
fn pick(row: &Value, names: &[&str]) -> Value { Value::Object(names.iter().map(|n| (n.to_string(), row[*n].clone())).collect()) }

// Collect

fn read(k: &mut Kit, step: &str, tab: &str, field: &str) -> Result<Vec<Value>> {
    let id = sheet(k);
    let rows = k.sheet_rows(step, &id, tab)?;
    Ok(list(&rows).iter().filter(|r| !text(&r[field]).is_empty()).cloned().collect())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let cfg = json!({ "serviceAccounts": k.setting_json("SERVICE_ACCOUNTS", json!(["ci-bot@example.com"]))?, "conflicts": k.setting_json("CONFLICTS", json!([["0oaPAYROLL", "0oaBANK"]]))?,
        "unusedDays": k.setting_json("UNUSED_DAYS", json!(90))?, "remindDay": k.setting_json("REMIND_DAY", json!(7))?, "escalateDay": k.setting_json("ESCALATE_DAY", json!(14))?,
        "closeDay": k.setting_json("CLOSE_DAY", json!(21))?, "auditor": k.setting("AUDITOR", "compliance@example.com") });
    let since = (parse(&now)? - Duration::days(cfg["unusedDays"].as_i64().ok_or("unusedDays is not a number")?)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let events = read(k, "Read events", "Events", "event")?;
    let items = read(k, "Read items", "Items", "itemId")?;
    let roster = read(k, "Read roster", "Roster", "email")?;
    let apps: Vec<Value> = read(k, "Read apps", "Apps", "appId")?.iter().map(|a| pick(a, &["app", "appId", "reviewer", "backup"])).collect();
    let (mut accounts, mut last_use, mut truncated) = (vec![], vec![], vec![]);
    for (i, app) in apps.iter().enumerate() {
        let app_id = text(&app["appId"]);
        let users = k.fetch("List app accounts", "GET", &format!("{}/api/v1/apps/{}/users", okta(k), encode(app_id)), Req { query: &[("limit", "500")], auth: Some(AUTH), item: Some(i), ..Default::default() })?;
        let users = if users.is_object() { &users["body"] } else { &users };
        let users = users.as_array().filter(|u| u.len() < 500).ok_or("An app user list is missing or cut off, so nothing can be concluded")?;
        let filter = format!("eventType eq \"user.authentication.sso\" and target.id eq \"{app_id}\"");
        let query = [("filter", filter.as_str()), ("since", since.as_str()), ("limit", "1000")];
        let logs = k.fetch("List sign-ins", "GET", &format!("{}/api/v1/logs", okta(k)), Req { query: &query, auth: Some(AUTH), item: Some(i), ..Default::default() })?;
        let logs = if logs.is_object() { &logs["body"] } else { &logs };
        for u in users {
            accounts.push(json!({ "appId": app_id, "userId": u["id"], "username": u["credentials"]["userName"].as_str().filter(|n| !n.is_empty()).unwrap_or(text(&u["id"])), "role": u["profile"]["role"], "created": u["created"] }));
        }
        let mut seen = HashSet::new();
        last_use.extend(list(logs).iter().map(|e| text(&e["actor"]["id"])).filter(|u| seen.insert(u.to_string())).map(|u| json!({ "appId": app_id, "userId": u })));
        if list(logs).len() >= 1000 { truncated.push(app_id.to_string()); }
    }
    let or_empty = |v: &Value| if v.is_null() { json!("") } else { v.clone() };
    let items: Vec<Value> = items.iter().map(|r| {
        let mut item = pick(r, &["campaign", "itemId", "app", "appId", "userId", "username"]);
        item["decision"] = or_empty(&r["decision"]);
        item["decidedBy"] = or_empty(&r["decidedBy"]);
        item
    }).collect();
    Ok(json!({ "now": now, "apps": apps, "accounts": accounts, "lastUse": last_use, "truncated": truncated, "roster": roster.iter().map(|p| pick(p, &["email", "status"])).collect::<Vec<_>>(),
        "items": items, "events": events.iter().map(|e| json!({ "campaign": e["campaign"], "event": e["event"], "itemId": or_empty(&e["itemId"]), "at": e["at"] })).collect::<Vec<_>>(), "settings": cfg }))
}

// Decide

/// Every account becomes one line with what is known about it and a suggested decision.
fn review(data: &Value, campaign: &str) -> Result<Vec<Value>> {
    let (now, apps, cfg) = (parse(text(&data["now"]))?, list(&data["apps"]), &data["settings"]);
    let people: HashMap<String, &Value> = list(&data["roster"]).iter().map(|p| (lower(&p["email"]), p)).collect();
    let service: Vec<String> = list(&cfg["serviceAccounts"]).iter().map(lower).collect();
    let used: HashSet<(&str, &str)> = list(&data["lastUse"]).iter().map(|u| (text(&u["appId"]), text(&u["userId"]))).collect();
    let holds: HashSet<(&str, String)> = list(&data["accounts"]).iter().map(|a| (text(&a["appId"]), lower(&a["username"]))).collect();
    let days = cfg["unusedDays"].as_i64().ok_or("unusedDays is not a number")?;
    let mut lines = vec![];
    for a in list(&data["accounts"]) {
        let (app_id, user_id, user) = (text(&a["appId"]), text(&a["userId"]), lower(&a["username"]));
        let app = apps.iter().find(|x| x["appId"] == app_id).ok_or("account for an unlisted app")?;
        let role = text(&a["role"]);
        let mut flags: Vec<String> = vec![];
        if service.contains(&user) { flags.push("service account".into()); }
        else if let Some(person) = people.get(&user) { if person["status"] != "active" { flags.push("has left".into()); } }
        else { flags.push("no HR record".into()); }
        let lowered = role.to_lowercase();
        if lowered.contains("admin") || lowered.contains("owner") { flags.push("privileged role".into()); }
        if now - parse(text(&a["created"]))? > Duration::days(days) && !used.contains(&(app_id, user_id)) {
            flags.push(if list(&data["truncated"]).iter().any(|t| t == app_id) { "usage unknown".into() } else { format!("no sign-in for {days} days") });
        }
        for pair in list(&cfg["conflicts"]) {
            let other = if pair[0] == app_id { Some(text(&pair[1])) } else if pair[1] == app_id { Some(text(&pair[0])) } else { None };
            if let Some(other) = other.filter(|o| holds.contains(&(*o, user.clone()))) {
                flags.push(format!("also has {}", apps.iter().find(|p| p["appId"] == other).map_or(other, |p| text(&p["app"]))));
            }
        }
        let gone = flags.iter().any(|f| f == "has left" || f == "no HR record" || f.starts_with("no sign-in"));
        let suggestion = if gone { "revoke" } else if flags.is_empty() { "keep" } else { "check" };
        // Nobody reviews their own access.
        let reviewer = if lower(&app["reviewer"]) == user { lower(&app["backup"]) } else { lower(&app["reviewer"]) };
        lines.push(json!({ "campaign": campaign, "itemId": format!("{campaign}:{app_id}:{user_id}"), "app": app["app"], "appId": app_id, "userId": user_id, "username": user,
            "role": role, "flags": flags.join(", "), "suggestion": suggestion, "reviewer": reviewer, "decision": "", "decidedBy": "" }));
    }
    lines.sort_by(|a, b| text(&a["itemId"]).cmp(text(&b["itemId"])));
    Ok(lines)
}

fn line(i: &Value) -> String {
    let role = if text(&i["role"]).is_empty() { String::new() } else { format!(" ({})", text(&i["role"])) };
    let flags = if text(&i["flags"]).is_empty() { String::new() } else { format!(". {}", text(&i["flags"])) };
    format!("- {} in {}{role}: suggested {}{flags} [{}]", text(&i["username"]), text(&i["app"]), text(&i["suggestion"]), text(&i["itemId"]))
}

/// Stored items carry no suggestion, so a chaser names only the account.
fn pending_line(i: &Value) -> String { format!("- {} in {} [{}]", text(&i["username"]), text(&i["app"]), text(&i["itemId"])) }

fn per_person(items: &[&Value], address: impl Fn(&Value) -> String, subject: &str, intro: &str, describe: fn(&Value) -> String) -> Vec<Value> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for i in items { groups.entry(address(i)).or_insert_with(|| vec![intro.to_string()]).push(describe(i)); }
    groups.into_iter().map(|(to, lines)| json!({ "to": to, "subject": subject, "text": lines.join("\n") })).collect()
}

fn run(data: Value) -> Result<Value> {
    let (now, cfg, events) = (text(&data["now"]), &data["settings"], list(&data["events"]));
    let number = |key: &str| cfg[key].as_i64().ok_or_else(|| format!("{key} is not a number"));
    let mut out = json!({ "phase": "idle", "campaign": null, "day": 0, "newItems": [], "emails": [], "revocations": [], "events": [], "leavers": "", "summary": "" });
    let closed: HashSet<&str> = events.iter().filter(|e| e["event"] == "closed").map(|e| text(&e["campaign"])).collect();
    let open = events.iter().rfind(|e| e["event"] == "opened" && !closed.contains(text(&e["campaign"])));
    let stamp = |campaign: &str, event: &str, item: &str| json!({ "campaign": campaign, "event": event, "itemId": item, "at": now });
    let apps = list(&data["apps"]);

    let Some(open) = open else {
        let month: u32 = now.get(5..7).ok_or("bad time")?.parse()?;
        let campaign = format!("{}-Q{}", &now[..4], (month - 1) / 3 + 1);
        out["campaign"] = json!(campaign);
        if closed.contains(campaign.as_str()) {
            out["summary"] = json!(format!("{campaign} is already closed."));
            return Ok(out);
        }
        let lines = review(&data, &campaign)?;
        let refs: Vec<&Value> = lines.iter().collect();
        let leavers: Vec<String> = lines.iter().filter(|i| text(&i["flags"]).contains("has left")).map(line).collect();
        let attention = lines.iter().filter(|i| i["suggestion"] != "keep").count();
        out["phase"] = json!("open");
        out["emails"] = json!(per_person(&refs, |i| text(&i["reviewer"]).to_string(), &format!("Access review {campaign}"),
            &format!("Set decision (keep or revoke) and decidedBy (your address) in the Items tab within {} days.", number("remindDay")?), line));
        if !leavers.is_empty() { out["leavers"] = json!(format!("People who have left still hold access:\n{}", leavers.join("\n"))); }
        out["events"] = json!([stamp(&campaign, "opened", "")]);
        out["summary"] = json!(format!("{campaign} opened: {} account(s), {attention} need attention.", lines.len()));
        out["newItems"] = json!(lines);
        return Ok(out);
    };

    let campaign = text(&open["campaign"]);
    let day = (parse(now)? - parse(text(&open["at"]))?).num_seconds().div_euclid(86400);
    let mine: Vec<&Value> = list(&data["items"]).iter().filter(|i| i["campaign"] == campaign).collect();
    let present: HashSet<(&str, &str)> = list(&data["accounts"]).iter().map(|a| (text(&a["appId"]), text(&a["userId"]))).collect();
    let exists = |i: &Value| present.contains(&(text(&i["appId"]), text(&i["userId"])));
    let valid = |i: &Value| {
        let by = lower(&i["decidedBy"]);
        ["keep", "revoke"].contains(&lower(&i["decision"]).as_str()) && !by.is_empty() && by != lower(&i["username"])
    };
    let says = |i: &Value, what: &str| valid(i) && lower(&i["decision"]) == what;
    let account = |i: &Value| format!("{} in {}", text(&i["username"]), text(&i["app"]));

    // An account that is already gone needs no decision.
    let pending: Vec<&Value> = mine.iter().copied().filter(|i| exists(i) && !valid(i)).collect();
    let to_revoke: Vec<&Value> = mine.iter().copied().filter(|i| exists(i) && says(i, "revoke")).collect();
    let revocations: Vec<Value> = to_revoke.iter().map(|i| pick(i, &["appId", "userId", "app", "username"])).collect();
    let logged: HashSet<(&str, &str)> = events.iter().filter(|e| e["campaign"] == campaign).map(|e| (text(&e["event"]), text(&e["itemId"]))).collect();
    let verified: Vec<&Value> = mine.iter().copied().filter(|i| !exists(i) && says(i, "revoke") && !logged.contains(&("verified", text(&i["itemId"])))).collect();
    let mut new_events: Vec<Value> = verified.iter().map(|i| stamp(campaign, "verified", text(&i["itemId"]))).collect();
    out["campaign"] = json!(campaign);
    out["day"] = json!(day);
    let removals = revocations.len();
    out["revocations"] = json!(revocations);

    if (pending.is_empty() && to_revoke.is_empty()) || day >= number("closeDay")? {
        let removed = mine.iter().filter(|i| says(i, "revoke") && !exists(i)).count();
        let kept = mine.iter().filter(|i| says(i, "keep")).count();
        let mut exceptions: Vec<String> = pending.iter().map(|i| format!("No decision: {}", account(i))).collect();
        exceptions.extend(to_revoke.iter().map(|i| format!("Revocation not yet confirmed: {}", account(i))));
        let mut lines = vec![format!("Access review {campaign} closed on day {day}."),
            format!("Accounts reviewed: {}. Kept: {kept}. Removed and confirmed: {removed}. Exceptions: {}.", mine.len(), exceptions.len())];
        lines.extend(exceptions);
        let summary = lines.join("\n");
        new_events.push(stamp(campaign, "closed", ""));
        out["phase"] = json!("close");
        out["emails"] = json!([{ "to": cfg["auditor"], "subject": format!("Access review {campaign} evidence"), "text": summary }]);
        out["events"] = json!(new_events);
        out["summary"] = json!(summary);
        return Ok(out);
    }

    let app_of = |i: &Value| apps.iter().find(|a| a["appId"] == i["appId"]);
    let (remind, escalate) = (number("remindDay")?, number("escalateDay")?);
    let mut emails = vec![];
    if !pending.is_empty() && day >= escalate && !logged.contains(&("escalated", "")) {
        let backup = |i: &Value| app_of(i).map_or_else(|| lower(&cfg["auditor"]), |a| lower(&a["backup"]));
        emails = per_person(&pending, backup, &format!("Overdue access review {campaign}"), &format!("These have had no valid decision for {day} days. You are the backup reviewer."), pending_line);
        new_events.push(stamp(campaign, "escalated", ""));
    } else if !pending.is_empty() && day >= remind && day < escalate && !logged.contains(&("reminded", "")) {
        let chase = |i: &Value| app_of(i).map_or_else(String::new, |a| if lower(&a["reviewer"]) == lower(&i["username"]) { lower(&a["backup"]) } else { lower(&a["reviewer"]) });
        emails = per_person(&pending, chase, &format!("Reminder: access review {campaign}"), "These still need a decision and your address in decidedBy. Deciding on your own access does not count.", pending_line);
        new_events.push(stamp(campaign, "reminded", ""));
    }
    out["phase"] = json!("followup");
    out["emails"] = json!(emails);
    out["events"] = json!(new_events);
    out["summary"] = json!(format!("{campaign} day {day}: {} undecided, {removals} to remove, {} newly confirmed.", pending.len(), verified.len()));
    Ok(out)
}

// Act

fn record(k: &mut Kit, step: &str, out: &Value) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "Events", &EVENT_COLUMNS, list(&out["events"]))?;
    Ok(())
}

fn mail(k: &mut Kit, step: &str, out: &Value) -> Result<()> {
    for m in list(&out["emails"]) { k.gmail(step, text(&m["to"]), text(&m["subject"]), text(&m["text"]))?; }
    Ok(())
}

fn act(k: &mut Kit, _data: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#security");
    match text(&out["phase"]) {
        "open" => {
            let id = sheet(k);
            k.sheet_append("Add review items", &id, "Items", &ITEM_COLUMNS, list(&out["newItems"]))?;
            mail(k, "Ask reviewers", out)?;
            if !text(&out["leavers"]).is_empty() { k.slack("Alert security", &channel, text(&out["leavers"]))?; }
            record(k, "Record opening", out)?;
        }
        "followup" => {
            for r in list(&out["revocations"]) {
                let url = format!("{}/api/v1/apps/{}/users/{}", okta(k), encode(text(&r["appId"])), encode(text(&r["userId"])));
                k.send("Remove app access", "DELETE", &url, Req { auth: Some(AUTH), ..Default::default() })?;
            }
            mail(k, "Chase reviewers", out)?;
            record(k, "Record follow-up", out)?;
        }
        "close" => {
            mail(k, "Send the evidence", out)?;
            k.slack("Announce closure", &channel, text(&out["summary"]))?;
            record(k, "Record closure", out)?;
        }
        _ => {}
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
