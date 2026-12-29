//! Warn, then disable, Entra ID accounts that have stopped signing in. See ../README.md.
use adesk::chrono::{DateTime, Duration, Utc};
use adesk::{encode, json, Kit, Req, Result, Value};
use std::collections::HashMap;

const AUTH: &str = "bearer:GRAPH_ACCESS_TOKEN";
const GRAPH: &str = "https://graph.microsoft.com/v1.0";
const COLUMNS: [&str; 4] = ["userId", "userPrincipalName", "stage", "at"];
const SELECT: &str = "id,userPrincipalName,mail,accountEnabled,userType,onPremisesSyncEnabled,createdDateTime,signInActivity";

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn parse(t: &str) -> Result<DateTime<Utc>> { Ok(DateTime::parse_from_rfc3339(t)?.with_timezone(&Utc)) }
fn days(start: &Value, end: &str) -> Result<i64> { Ok((parse(end)? - parse(text(start))?).num_seconds().div_euclid(86400)) }
fn pick(row: &Value, names: &[&str]) -> Value { Value::Object(names.iter().map(|n| (n.to_string(), row[*n].clone())).collect()) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn channel(k: &Kit) -> String { k.setting("SLACK_CHANNEL", "#it-security") }

// Collect

fn whole(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)]) -> Result<Vec<Value>> {
    let page = k.fetch(step, "GET", &format!("{GRAPH}{path}"), Req { query, auth: Some(AUTH), ..Default::default() })?;
    match page["value"].as_array() {
        Some(value) if page["@odata.nextLink"].is_null() => Ok(value.clone()),
        _ => Err(format!("{step}: missing or incomplete, add paging before trusting it").into()),
    }
}

fn members(k: &mut Kit, step: &str, env: &str, default: &str) -> Result<Vec<Value>> {
    let path = format!("/groups/{}/members", encode(&k.setting(env, default)));
    Ok(whole(k, step, &path, &[("$select", "id"), ("$top", "999")])?.iter().map(|m| m["id"].clone()).collect())
}

fn account(u: &Value) -> Value {
    let seen = &u["signInActivity"];
    json!({ "id": u["id"], "upn": u["userPrincipalName"], "mail": text(&u["mail"]), "enabled": u["accountEnabled"] == true, "guest": u["userType"] == "Guest",
        "synced": u["onPremisesSyncEnabled"] == true, "created": u["createdDateTime"], "lastSuccess": text(&seen["lastSuccessfulSignInDateTime"]),
        "lastInteractive": text(&seen["lastSignInDateTime"]), "lastNonInteractive": text(&seen["lastNonInteractiveSignInDateTime"]) })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let cfg = json!({ "memberDays": k.setting_json("MEMBER_DAYS", json!(90))?, "guestDays": k.setting_json("GUEST_DAYS", json!(60))?, "newAccountDays": k.setting_json("NEW_ACCOUNT_DAYS", json!(30))?,
        "graceDays": k.setting_json("GRACE_DAYS", json!(14))?, "deleteReviewDays": k.setting_json("DELETE_REVIEW_DAYS", json!(90))?, "restoreGraceDays": k.setting_json("RESTORE_GRACE_DAYS", json!(60))?,
        "maxDisablePct": k.setting_json("MAX_DISABLE_PCT", json!(5))?, "maxDisableFloor": k.setting_json("MAX_DISABLE_FLOOR", json!(5))?,
        "minSignInCoverage": k.setting_json("MIN_SIGNIN_COVERAGE", json!(50))?, "servicePrefixes": k.setting_json("SERVICE_PREFIXES", json!(["svc-", "sa-"]))? });
    let users = whole(k, "List users", "/users", &[("$select", SELECT), ("$top", "500")])?;
    let exempt = members(k, "List exempt members", "EXEMPT_GROUP_ID", "GROUP_ID_EXEMPT")?;
    let privileged = members(k, "List privileged members", "PRIVILEGED_GROUP_ID", "GROUP_ID_PRIVILEGED")?;
    let id = sheet(k);
    let history = k.sheet_rows("Read history", &id, "History")?;
    let exemptions = k.sheet_rows("Read exemptions", &id, "Exemptions")?;
    Ok(json!({ "now": now, "users": users.iter().map(account).collect::<Vec<_>>(), "exemptIds": exempt, "privilegedIds": privileged,
        "exemptions": list(&exemptions).iter().filter(|e| !text(&e["userPrincipalName"]).is_empty()).map(|e| pick(e, &["userPrincipalName", "until"])).collect::<Vec<_>>(),
        "log": list(&history).iter().filter(|h| !text(&h["userId"]).is_empty()).map(|h| pick(h, &["userId", "stage", "at"])).collect::<Vec<_>>(), "settings": cfg }))
}

// Decide

/// A successful sign-in if Graph has one, else any recorded attempt, else the day the account was made.
fn last_seen(u: &Value) -> &Value {
    if !text(&u["lastSuccess"]).is_empty() { return &u["lastSuccess"]; }
    ["lastNonInteractive", "lastInteractive"].iter().map(|k| &u[*k]).filter(|v| !text(v).is_empty()).max_by_key(|v| text(v)).unwrap_or(&u["created"])
}

struct Sorted { warn: Vec<Value>, disable: Vec<Value>, records: Vec<Value>, notes: Vec<String> }

fn sort_accounts(data: &Value, latest: &HashMap<&str, &Value>) -> Result<Sorted> {
    let (now, cfg) = (text(&data["now"]), &data["settings"]);
    let number = |key: &str| cfg[key].as_i64().ok_or_else(|| format!("{key} is not a number"));
    let mut out = Sorted { warn: vec![], disable: vec![], records: vec![], notes: vec![] };
    let record = |u: &Value, stage: &str| json!({ "userId": u["id"], "userPrincipalName": u["upn"], "stage": stage, "at": now });
    let mut users: Vec<&Value> = list(&data["users"]).iter().collect();
    users.sort_by_key(|u| text(&u["upn"]));
    for u in users {
        let last = latest.get(text(&u["id"]));
        let (stage, upn) = (last.map_or("", |l| text(&l["stage"])), text(&u["upn"]));
        let since = match last { Some(l) => days(&l["at"], now)?, None => 0 };
        if u["enabled"] != true {
            if stage == "disabled" && since >= number("deleteReviewDays")? {
                out.records.push(record(u, "flagged"));
                out.notes.push(format!("Review for deletion: {upn}, disabled {since} days ago."));
            }
            continue;
        }
        if stage == "disabled" || stage == "flagged" {
            out.records.push(record(u, "restored"));
            out.notes.push(format!("Re-enabled by someone: {upn}. Left alone for {} days.", cfg["restoreGraceDays"]));
            continue;
        }
        if stage == "restored" && since < number("restoreGraceDays")? { continue; }
        let name = upn.to_lowercase();
        let exempt = list(&data["exemptIds"]).contains(&u["id"])
            || list(&data["exemptions"]).iter().any(|e| text(&e["userPrincipalName"]).to_lowercase() == name && text(&e["until"]) >= &now[..10])
            || list(&cfg["servicePrefixes"]).iter().any(|p| name.starts_with(text(p)));
        if exempt { continue; }
        let idle = days(last_seen(u), now)?;
        if idle < number(if u["guest"] == true { "guestDays" } else { "memberDays" })? {
            if stage == "warned" { out.records.push(record(u, "active")); }
            continue;
        }
        if list(&data["privilegedIds"]).contains(&u["id"]) {
            out.notes.push(format!("Privileged and idle {idle} days, not touched: {upn}."));
        } else if u["synced"] == true {
            out.notes.push(format!("Idle {idle} days but synced from on-premises, disable it there: {upn}."));
        } else if stage != "warned" {
            let disable_on = (parse(now)? + Duration::days(number("graceDays")?)).format("%Y-%m-%d");
            let mail = if text(&u["mail"]).is_empty() { upn } else { text(&u["mail"]) };
            out.warn.push(json!({ "id": u["id"], "userPrincipalName": upn, "mail": mail, "idle": idle,
                "text": format!("The account {upn} has not been used for {idle} days. Sign in before {disable_on} to keep it. After that it is disabled, not deleted, and IT can turn it back on.") }));
        } else if since >= number("graceDays")? {
            out.disable.push(json!({ "id": u["id"], "userPrincipalName": upn, "idle": idle }));
        }
    }
    Ok(out)
}

fn run(data: Value) -> Result<Value> {
    let (now, cfg) = (text(&data["now"]), &data["settings"]);
    let number = |key: &str| cfg[key].as_i64().ok_or_else(|| format!("{key} is not a number"));
    let enabled: Vec<&Value> = list(&data["users"]).iter().filter(|u| u["enabled"] == true).collect();
    let (mut settled, mut covered) = (0i64, 0i64);
    for u in &enabled {
        if days(&u["created"], now)? >= number("newAccountDays")? {
            settled += 1;
            covered += i64::from(["lastSuccess", "lastInteractive", "lastNonInteractive"].iter().any(|k| !text(&u[*k]).is_empty()));
        }
    }
    // Missing sign-in data looks exactly like everybody being dormant.
    if settled == 0 || covered * 100 < settled * number("minSignInCoverage")? {
        let stop = format!("Sign-in data covers {covered} of {settled} accounts, under {}%. Nothing was changed. Check the licence and the AuditLog.Read.All permission.", cfg["minSignInCoverage"]);
        return Ok(json!({ "stop": stop, "warn": [], "disable": [], "records": [], "report": "", "approvalText": "", "summary": stop }));
    }

    let mut log: Vec<&Value> = list(&data["log"]).iter().collect();
    log.sort_by_key(|h| text(&h["at"]));
    let latest: HashMap<&str, &Value> = log.into_iter().map(|h| (text(&h["userId"]), h)).collect();
    let mut out = sort_accounts(&data, &latest)?;

    // A large batch is more likely a data fault than a sudden wave of dormancy.
    let count = out.disable.len() as i64;
    if count > number("maxDisableFloor")? && count * 100 > enabled.len() as i64 * number("maxDisablePct")? {
        out.notes.push(format!("Held: {count} of {} enabled accounts would be disabled, over {}%. None were. Check the data, then raise the limit for one run if it is right.", enabled.len(), cfg["maxDisablePct"]));
        out.disable.clear();
    }
    let mut approval = String::new();
    if !out.disable.is_empty() {
        let mut lines = vec![format!("Disable {} account(s) warned at least {} days ago and still unused?", out.disable.len(), cfg["graceDays"])];
        lines.extend(out.disable.iter().map(|d| format!("- {} (idle {} days)", text(&d["userPrincipalName"]), d["idle"])));
        approval = lines.join("\n");
    }
    let summary = format!("{} enabled account(s): {} to warn, {} to disable, {} note(s).", enabled.len(), out.warn.len(), out.disable.len(), out.notes.len());
    Ok(json!({ "stop": "", "warn": out.warn, "disable": out.disable, "records": out.records, "report": out.notes.join("\n"), "approvalText": approval, "summary": summary }))
}

// Act

fn history(k: &mut Kit, step: &str, rows: &[Value]) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "History", &COLUMNS, rows)?;
    Ok(())
}

fn warn(k: &mut Kit, out: &Value, now: &str) -> Result<()> {
    let sender = encode(&k.setting("SENDER_MAILBOX", "it-helpdesk@example.com")).replace("%40", "@");
    for (i, w) in list(&out["warn"]).iter().enumerate() {
        let url = format!("{GRAPH}/users/{}/manager", encode(text(&w["id"])));
        let manager = k.fetch("Look up their manager", "GET", &url, Req { query: &[("$select", "mail")], auth: Some(AUTH), item: Some(i), soft: true, ..Default::default() })?;
        let cc = if text(&manager["mail"]).is_empty() { json!([]) } else { json!([{ "emailAddress": { "address": manager["mail"] } }]) };
        let body = json!({ "message": { "subject": "Your account will be disabled unless you sign in", "body": { "contentType": "Text", "content": w["text"] },
            "toRecipients": [{ "emailAddress": { "address": w["mail"] } }], "ccRecipients": cc }, "saveToSentItems": true });
        k.send("Send the warning", "POST", &format!("{GRAPH}/users/{sender}/sendMail"), Req { body: Some(body), auth: Some(AUTH), ..Default::default() })?;
        history(k, "Record warning", &[json!({ "userId": w["id"], "userPrincipalName": w["userPrincipalName"], "stage": "warned", "at": now })])?;
    }
    Ok(())
}

fn disable(k: &mut Kit, out: &Value, now: &str) -> Result<()> {
    let room = channel(k);
    if !k.approval("Ask to disable", &room, text(&out["approvalText"]))? {
        k.slack("Note the refusal", &room, "Disable request declined. The accounts stay enabled and will be asked about again next week.")?;
        return Ok(());
    }
    for d in list(&out["disable"]) {
        let user = format!("{GRAPH}/users/{}", encode(text(&d["id"])));
        k.send("Disable the account", "PATCH", &user, Req { body: Some(json!({ "accountEnabled": false })), auth: Some(AUTH), ..Default::default() })?;
        k.send("End their sessions", "POST", &format!("{user}/revokeSignInSessions"), Req { auth: Some(AUTH), ..Default::default() })?;
        history(k, "Record disable", &[json!({ "userId": d["id"], "userPrincipalName": d["userPrincipalName"], "stage": "disabled", "at": now })])?;
    }
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let room = channel(k);
    if !text(&out["stop"]).is_empty() {
        k.slack("Say why nothing happened", &room, text(&out["stop"]))?;
        return Ok(());
    }
    warn(k, out, text(&data["now"]))?;
    // State changes and the report do not wait for the approval.
    if !list(&out["records"]).is_empty() { history(k, "Record state", list(&out["records"]))?; }
    if !text(&out["report"]).is_empty() { k.slack("Report to IT", &room, &format!("{}\n{}", text(&out["summary"]), text(&out["report"])))?; }
    if !list(&out["disable"]).is_empty() { disable(k, out, text(&data["now"]))?; }
    Ok(())
}

adesk::automation!(build_input, run, act);
