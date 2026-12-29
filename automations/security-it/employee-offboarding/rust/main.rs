//! Offboard a leaver: inventory, approve, act at the right time, then prove it. See ../README.md.
use adesk::chrono::{DateTime, Utc};
use adesk::{encode, json, Kit, Req, Result, Value};
use serde::Deserialize;

const GOOGLE: &str = "https://admin.googleapis.com/admin/directory/v1/users/";
const TRANSFER: &str = "https://admin.googleapis.com/admin/datatransfer/v1";
const OAUTH: &str = "bearer:GOOGLE_ADMIN_TOKEN";
const OKTA_AUTH: &str = "header:Authorization:OKTA_AUTH_HEADER";
const AUDIT: [&str; 4] = ["email", "outcome", "detail", "loggedAt"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, request: Request, hr: Option<Hr>, okta: Okta, roles: Vec<String>, apps: Vec<String>, google: Google, manager: Option<Manager>, owned: Vec<Owned>, assets: Vec<Asset>, read_errors: Vec<String>, settings: Settings }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request { email: String, r#type: String, effective_at: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hr { status: String, r#type: String, effective_at: String, manager_email: Option<String>, github_login: Option<String> }
#[derive(Deserialize)]
struct Okta { id: Option<String>, status: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Google { exists: bool, suspended: bool, is_admin: bool }
#[derive(Deserialize)]
struct Manager { id: String, suspended: bool }
#[derive(Deserialize)]
struct Owned { item: String, kind: String, successor: Option<String> }
#[derive(Deserialize)]
struct Asset { asset: String, tag: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { manual_apps: Vec<String>, fallback_owner: String, fallback_owner_id: String }

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn channel(k: &Kit, kind: &str) -> String {
    let default = match kind { "HR" => "#people-ops", "IT" => "#it-offboarding", _ => "#security" };
    k.setting(&format!("{kind}_CHANNEL"), default)
}
fn fallback(k: &Kit) -> String { k.setting("FALLBACK_OWNER", "it-archive@example.com") }
fn okta_url(k: &Kit, email: &str) -> String { format!("{}/api/v1/users/{}", k.setting("OKTA_URL", "https://example.okta.com"), encode(email)) }
fn google_url(email: &str) -> String { format!("{GOOGLE}{}", encode(email)) }
fn soft(auth: &str) -> Req<'_> { Req { auth: Some(auth), soft: true, ..Default::default() } }
fn auth(auth: &str, body: Option<Value>) -> Req<'_> { Req { auth: Some(auth), body, ..Default::default() } }

fn rows(k: &mut Kit, step: &str, tab: &str) -> Result<Vec<Value>> {
    let id = sheet(k);
    Ok(k.sheet_rows(step, &id, tab)?.as_array().ok_or_else(|| format!("{tab} is not a list"))?.clone())
}
fn mine<'a>(rows: &'a [Value], field: &'a str, email: &'a str) -> impl Iterator<Item = &'a Value> { rows.iter().filter(move |r| text(&r[field]).to_lowercase() == email) }

// Collect

/// An address at the company domain, and a timestamp like 2027-01-15T17:00:00Z.
fn usable_request(email: &str, kind: &str, effective: &str, domain: &str) -> bool {
    let shape = effective.len() == 20 && effective.bytes().zip("dddd-dd-ddTdd:dd:ddZ".bytes()).all(|(c, p)| if p == b'd' { c.is_ascii_digit() } else { c == p });
    let address = email.split_once('@').is_some_and(|(local, d)| d == domain && !local.is_empty() && local.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._+-".contains(c)));
    address && shape && ["voluntary", "involuntary"].contains(&kind)
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("HR leaver webhook")?;
    let now = k.now();
    let email = text(&body["email"]).trim().to_lowercase();
    let (kind, effective) = (text(&body["type"]).to_string(), text(&body["effectiveAt"]).to_string());
    if !usable_request(&email, &kind, &effective, &k.setting("COMPANY_DOMAIN", "example.com")) {
        let c = channel(k, "HR");
        k.slack("Reject the request", &c, ":warning: An offboarding request was refused. It needs a company address, type voluntary or involuntary, and effectiveAt like 2027-01-15T17:00:00Z.")?;
        k.stop("Unusable request");
    }

    let leavers = rows(k, "Read HR record", "Leavers")?;
    let hr = mine(&leavers, "email", &email).next().cloned();
    let url = okta_url(k, &email);
    let okta = k.fetch("Okta account", "GET", &url, soft(OKTA_AUTH))?;
    let apps = k.fetch("Okta applications", "GET", &format!("{url}/appLinks"), soft(OKTA_AUTH))?;
    let roles_url = okta_url(k, okta["id"].as_str().unwrap_or("None")) + "/roles";
    let roles = k.fetch("Okta admin roles", "GET", &roles_url, soft(OKTA_AUTH))?;
    let google = k.fetch("Google account", "GET", &google_url(&email), soft(OAUTH))?;
    let manager_email = Some(hr.as_ref().map(|h| text(&h["managerEmail"]).to_lowercase()).unwrap_or_default()).filter(|m| !m.is_empty()).unwrap_or_else(|| fallback(k));
    let manager = k.fetch("Manager account", "GET", &google_url(&manager_email), soft(OAUTH))?;
    let owned = rows(k, "Read owned items", "Owned")?;
    let assets = rows(k, "Read hardware", "Assets")?;
    let errors: Vec<&str> = [("Okta account", &okta), ("Okta applications", &apps), ("Okta admin roles", &roles), ("Google account", &google)].iter().filter(|(_, r)| !r["error"].is_null()).map(|(n, _)| *n).collect();
    let column = |list: &Value, name: &str| list.as_array().into_iter().flatten().map(|r| text(&r[name]).to_string()).filter(|v| !v.is_empty()).collect::<Vec<_>>();
    let or_null = |v: &Value| if text(v).is_empty() { Value::Null } else { v.clone() };
    Ok(json!({ "now": now, "request": { "email": email, "type": kind, "effectiveAt": effective },
        "hr": hr.map(|h| json!({ "status": h["status"], "type": h["type"], "effectiveAt": h["effectiveAt"], "managerEmail": h["managerEmail"], "githubLogin": or_null(&h["githubLogin"]) })),
        "okta": { "id": okta["id"], "status": okta["status"] }, "roles": column(&roles, "type"), "apps": column(&apps, "label"),
        "google": { "exists": !text(&google["id"]).is_empty(), "id": google["id"], "suspended": google["suspended"] == true, "isAdmin": google["isAdmin"] == true || google["isDelegatedAdmin"] == true },
        "manager": if text(&manager["id"]).is_empty() { Value::Null } else { json!({ "id": manager["id"], "suspended": manager["suspended"] == true }) },
        "owned": mine(&owned, "owner", &email).map(|o| json!({ "item": o["item"], "kind": o["kind"], "successor": or_null(&o["successor"]) })).collect::<Vec<_>>(),
        "assets": mine(&assets, "email", &email).map(|a| json!({ "asset": a["asset"], "tag": a["tag"] })).collect::<Vec<_>>(), "readErrors": errors,
        "settings": { "manualApps": k.setting_json("MANUAL_APPS", json!(["Figma", "Notion", "Zoom"]))?, "fallbackOwner": fallback(k),
            "fallbackOwnerId": k.setting("FALLBACK_OWNER_ID", "100000000000000000000") } }))
}

// Decide

fn run(data: Value) -> Result<Value> {
    let Input { now, request, hr, okta, roles, apps, google, manager, owned, assets, read_errors, settings } = serde_json::from_value(data)?;
    let email = request.email.to_lowercase();
    let (mut blockers, mut warnings) = (vec![], vec![]);
    match &hr {
        None => blockers.push("HR has no leaver record for this address".to_string()),
        Some(h) => {
            if h.status != "confirmed" { blockers.push(format!("The HR record is {}", if h.status.is_empty() { "not confirmed" } else { &h.status })); }
            if h.effective_at != request.effective_at || h.r#type != request.r#type { blockers.push("The request does not match the HR record".into()); }
        }
    }
    if !read_errors.is_empty() { blockers.push(format!("Could not read: {}. An unread account is not an absent one", read_errors.join(", "))); }

    let privileged = google.is_admin || !roles.is_empty();
    // Transferring to someone who is leaving or suspended would strand the files again.
    let manager_email = hr.as_ref().and_then(|h| h.manager_email.as_deref()).unwrap_or_default().to_lowercase();
    let usable = manager.as_ref().filter(|m| hr.is_some() && !m.suspended && manager_email != email);
    let successor = if usable.is_some() { manager_email } else { settings.fallback_owner.to_lowercase() };
    let successor_id = usable.map_or(settings.fallback_owner_id.clone(), |m| m.id.clone());
    if usable.is_none() { warnings.push(format!("No usable manager, so {successor} receives the files and owned items")); }
    if privileged {
        let mut names = roles.clone();
        if google.is_admin { names.push("Google admin".into()); }
        warnings.push(format!("Privileged account ({}): a security approver decides", names.join(", ")));
    }

    let status_now = okta.status.as_deref().filter(|s| !s.is_empty());
    let okta_action = match status_now { Some("ACTIVE") => "suspend", Some("SUSPENDED" | "DEPROVISIONED") | None => "none", Some(_) => "deactivate" };
    let clear = okta.id.as_deref().is_some_and(|i| !i.is_empty()) && status_now != Some("DEPROVISIONED");
    let suspend_google = google.exists && !google.suspended;
    let github = hr.as_ref().and_then(|h| h.github_login.as_deref()).filter(|g| !g.is_empty());

    let listed: Vec<String> = settings.manual_apps.iter().map(|a| a.to_lowercase()).collect();
    let mut manual: Vec<String> = apps.iter().filter(|a| listed.contains(&a.to_lowercase())).map(|a| format!("Remove the local account in {a}; single sign-on does not delete it")).collect();
    for o in &owned {
        let named = o.successor.as_deref().unwrap_or_default().to_lowercase();
        let kind = o.kind.to_lowercase();
        let rotate = if ["key", "token", "secret", "password", "service account"].iter().any(|w| kind.contains(w)) { " and rotate it" } else { "" };
        let to = if !named.is_empty() && named != email { &named } else { &successor };
        manual.push(format!("Hand {} \"{}\" to {to}{rotate}", o.kind, o.item));
    }
    manual.extend(assets.iter().map(|a| format!("Collect {} ({})", a.asset, a.tag)));

    let urgent = request.r#type == "involuntary";
    let run_at = if urgent { now } else { request.effective_at };
    let status = if blockers.is_empty() { "ready" } else { "blocked" };
    let mut plan = vec![];
    if okta_action != "none" { plan.push(format!("{okta_action} Okta")); }
    if clear { plan.push("clear sessions and tokens".into()); }
    if suspend_google { plan.push("suspend Google".into()); }
    if google.exists { plan.push("sign out Google".into()); plan.push(format!("move Drive to {successor}")); }
    if let Some(login) = github { plan.push(format!("remove {login} from GitHub")); }
    let lines = if status == "blocked" {
        std::iter::once(format!("Offboarding {} is BLOCKED.", request.email)).chain(blockers.iter().map(|b| format!("- {b}"))).collect::<Vec<_>>()
    } else {
        let mut all = vec![format!("Offboard {} ({}) at {run_at}.", request.email, request.r#type), format!("Automatic: {}", if plan.is_empty() { "nothing".to_string() } else { plan.join("; ") })];
        all.extend(manual.iter().map(|m| format!("By hand: {m}")));
        all.extend(warnings.iter().map(|w| format!("Note: {w}")));
        all
    };
    let actions = json!({ "okta": okta_action, "clearSessions": clear, "suspendGoogle": suspend_google, "signOutGoogle": google.exists, "transferDrive": google.exists, "removeGithub": github.is_some() });
    Ok(json!({ "status": status, "urgent": urgent, "privileged": privileged, "runAt": run_at, "successor": successor, "successorId": successor_id,
        "actions": actions, "manual": manual, "warnings": warnings, "blockers": blockers, "message": lines.join("\n") }))
}

// Act

fn log(k: &mut Kit, step: &str, outcome: &str, data: &Value, out: &Value) -> Result<()> {
    let row = json!({ "email": data["request"]["email"], "outcome": outcome, "detail": out["message"], "loggedAt": data["now"] });
    let id = sheet(k);
    k.sheet_append(step, &id, "Audit", &AUDIT, &[row])?;
    Ok(())
}

fn close_accounts(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let email = text(&data["request"]["email"]);
    let (actions, okta, google) = (&out["actions"], okta_url(k, email), google_url(email));
    if actions["okta"] == "suspend" { k.send("Suspend Okta", "POST", &format!("{okta}/lifecycle/suspend"), auth(OKTA_AUTH, None))?; }
    if actions["okta"] == "deactivate" { k.send("Deactivate Okta", "POST", &format!("{okta}/lifecycle/deactivate"), auth(OKTA_AUTH, None))?; }
    if actions["clearSessions"] == true { k.send("Clear Okta sessions", "DELETE", &format!("{}/sessions?oauthTokens=true", okta_url(k, data["okta"]["id"].as_str().unwrap_or("None"))), auth(OKTA_AUTH, None))?; }
    if actions["suspendGoogle"] == true { k.send("Suspend Google", "PUT", &google, auth(OAUTH, Some(json!({ "suspended": true }))))?; }
    if actions["signOutGoogle"] == true {
        k.send("Sign out Google", "POST", &format!("{google}/signOut"), auth(OAUTH, None))?;
        let found = k.fetch("Find Drive application", "GET", &format!("{TRANSFER}/applications"), auth(OAUTH, None))?;
        let drive = found["applications"].as_array().into_iter().flatten().find(|a| a["name"] == "Drive and Docs").map(|a| a["id"].clone()).ok_or("Drive application not listed")?;
        let body = json!({ "oldOwnerUserId": data["google"]["id"], "newOwnerUserId": out["successorId"],
            "applicationDataTransfers": [{ "applicationId": drive, "applicationTransferParams": [{ "key": "PRIVACY_LEVEL", "value": ["PRIVATE", "SHARED"] }] }] });
        k.send("Transfer Drive", "POST", &format!("{TRANSFER}/transfers"), auth(OAUTH, Some(body)))?;
    }
    if actions["removeGithub"] == true {
        let url = format!("https://api.github.com/orgs/{}/memberships/{}", k.setting("GITHUB_ORG", "example-org"), encode(text(&data["hr"]["githubLogin"])));
        k.send("Remove from GitHub", "DELETE", &url, auth("bearer:GITHUB_TOKEN", None))?;
    }
    Ok(())
}

/// Trust what the systems say now, not the fact that the calls returned.
fn prove(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let email = text(&data["request"]["email"]);
    let url = okta_url(k, email);
    let okta = k.fetch("Check Okta after", "GET", &url, soft(OKTA_AUTH))?;
    let google = k.fetch("Check Google after", "GET", &google_url(email), soft(OAUTH))?;
    let mut still = vec![];
    if !text(&data["okta"]["id"]).is_empty() && !["SUSPENDED", "DEPROVISIONED"].contains(&text(&okta["status"])) {
        still.push(format!("Okta still shows {}", okta["status"].as_str().unwrap_or("an error")));
    }
    if data["google"]["exists"] == true && google["suspended"] != true { still.push("Google is not confirmed suspended".into()); }
    let manual: Vec<&str> = out["manual"].as_array().into_iter().flatten().map(text).collect();
    let head = if still.is_empty() { format!(":white_check_mark: Offboarding {email} verified. {} item(s) left to do by hand.", manual.len()) }
        else { format!(":rotating_light: Offboarding {email} is NOT complete: {}", still.join("; ")) };
    let description = std::iter::once(head.as_str()).chain(manual).collect::<Vec<_>>().join("\n");
    let jira = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
        "summary": format!("Offboarding follow-up: {email}"), "description": description } });
    k.send("Open follow-up ticket", "POST", &jira, auth("basic:JIRA_EMAIL:JIRA_API_TOKEN", Some(body)))?;
    let c = channel(k, "IT");
    k.slack("Report result", &c, &head)?;
    log(k, "Log result", if still.is_empty() { "completed" } else { "incomplete" }, data, out)
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let email = text(&data["request"]["email"]);
    if out["status"] == "blocked" {
        let c = channel(k, "HR");
        k.slack("Report the block", &c, text(&out["message"]))?;
        return log(k, "Log blocked", "blocked", data, out);
    }
    let c = channel(k, if out["privileged"] == true { "SECURITY" } else { "IT" });
    if !k.approval("Approve the plan", &c, &format!("{}\n\nRun this plan?", text(&out["message"])))? {
        let hr = channel(k, "HR");
        k.slack("Report refusal", &hr, &format!(":no_entry: The offboarding plan for {email} was not approved. Nothing was changed."))?;
        return log(k, "Log refusal", "declined", data, out);
    }
    if k.live {
        let wait = DateTime::parse_from_rfc3339(text(&out["runAt"]))?.with_timezone(&Utc) - Utc::now();
        if let Ok(wait) = wait.to_std() { std::thread::sleep(wait); }
    }
    let again = rows(k, "Read HR record again", "Leavers")?;
    let unchanged = mine(&again, "email", email).next().is_some_and(|r| r["status"] == "confirmed" && r["effectiveAt"] == data["request"]["effectiveAt"]);
    if !unchanged {
        let hr = channel(k, "HR");
        k.slack("Report withdrawal", &hr, &format!(":pause_button: The HR record for {email} changed while waiting. Nothing was done."))?;
        return log(k, "Log withdrawal", "withdrawn", data, out);
    }
    close_accounts(k, data, out)?;
    prove(k, data, out)
}

adesk::automation!(build_input, run, act);
