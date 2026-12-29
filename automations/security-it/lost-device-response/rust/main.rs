//! Lost or stolen device response. See ../README.md.
use adesk::chrono::{DateTime, Duration, FixedOffset};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const GRAPH: &str = "https://graph.microsoft.com/v1.0/deviceManagement/managedDevices";
const GRAPH_AUTH: &str = "bearer:GRAPH_ACCESS_TOKEN";
const OKTA_AUTH: &str = "header:authorization:OKTA_AUTHORIZATION";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, report: Report, devices: Vec<Device>, mdm_answered: bool, okta_id: Option<String>, sensitive: bool, settings: Settings }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report { reporter: String, device: String, what: String, last_seen: String, place: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device { id: String, name: String, serial: String, os: String, model: String, owner: String, encrypted: bool, compliance: String, last_sync: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { hold_hours: i64 }

fn text(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), other => other.to_string() } }
fn stamp(v: &str) -> Option<DateTime<FixedOffset>> { DateTime::parse_from_rfc3339(v).ok() }

// Collect

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Loss report webhook")?;
    let now = k.now();
    let (reporter, what, last_seen) = (text(&body["reporter"]).to_lowercase(), text(&body["what"]).to_lowercase(), text(&body["lastSeen"]));
    let place: String = text(&body["place"]).chars().take(200).collect();
    let email = reporter.split_once('@').is_some_and(|(a, b)| {
        let ok = |s: &str, extra: &[u8]| !s.is_empty() && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || extra.contains(&c));
        ok(a, b"._+-") && ok(b, b".-")
    });
    if !(email && (what == "lost" || what == "stolen") && stamp(&last_seen).is_some()) {
        let channel = k.setting("SECURITY_CHANNEL", "#security");
        k.slack("Flag bad report", &channel, ":warning: A lost device report was incomplete and was not processed. Contact the sender directly.")?;
        k.stop("Unusable report");
    }
    let filter = format!("userPrincipalName eq '{reporter}'");
    let graph = k.fetch("List managed devices", "GET", GRAPH, Req { query: &[("$filter", &filter)], auth: Some(GRAPH_AUTH), soft: true, ..Default::default() })?;
    let url = format!("{}/api/v1/users/{}", k.setting("OKTA_URL", "https://example.okta.com"), reporter.replace('@', "%40").replace('+', "%2B"));
    let okta = k.fetch("Find Okta user", "GET", &url, Req { auth: Some(OKTA_AUTH), soft: true, ..Default::default() })?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let register = k.sheet_rows("Read data register", &sheet, "Register")?;
    let entry = register.as_array().into_iter().flatten().find(|r| text(&r["email"]).to_lowercase() == reporter);
    let sensitive = entry.is_none_or(|e| text(&e["dataClass"]).to_lowercase() == "restricted");
    let or = |v: &Value, d: &str| v.as_str().filter(|s| !s.is_empty()).unwrap_or(d).to_string();
    let devices: Vec<Value> = graph["value"].as_array().into_iter().flatten().map(|d| json!({ "id": d["id"], "name": or(&d["deviceName"], ""), "serial": or(&d["serialNumber"], ""),
        "os": or(&d["operatingSystem"], ""), "model": or(&d["model"], ""), "owner": or(&d["managedDeviceOwnerType"], "unknown"), "encrypted": d["isEncrypted"] == true,
        "compliance": or(&d["complianceState"], "unknown"), "lastSync": or(&d["lastSyncDateTime"], "") })).collect();
    Ok(json!({ "now": now, "report": { "reporter": reporter, "device": text(&body["device"]), "what": what, "lastSeen": last_seen, "place": place }, "devices": devices,
        "mdmAnswered": graph.get("error").is_none(), "oktaId": okta["id"], "sensitive": sensitive, "settings": { "holdHours": k.setting_json("HOLD_HOURS", json!(24))? } }))
}

// Decide

fn matching<'a>(devices: &'a [Device], hint: &str) -> Option<&'a Device> {
    let h = hint.to_lowercase();
    if h.is_empty() { return if devices.len() == 1 { devices.first() } else { None }; }
    let tests: [&dyn Fn(&Device) -> bool; 3] = [&|d| d.serial.to_lowercase() == h, &|d| d.name.to_lowercase() == h, &|d| d.os.to_lowercase() == h || d.model.to_lowercase().contains(&h)];
    for test in tests {
        let hits: Vec<&Device> = devices.iter().filter(|d| test(d)).collect();
        if !hits.is_empty() { return if hits.len() == 1 { Some(hits[0]) } else { None }; }
    }
    None
}

fn run(value: Value) -> Result<Value> {
    let Input { now, report, devices, mdm_answered, okta_id, sensitive, settings } = serde_json::from_value(value)?;
    let device = matching(&devices, &report.device);
    let at = stamp(&now).ok_or("bad now")?;
    let hours = (at - stamp(&report.last_seen).ok_or("bad lastSeen")?).num_seconds().div_euclid(3600);
    let stolen = report.what == "stolen";
    let mut why: Vec<String> = vec![];
    let mut exposure = "low";
    let mut raise = |level: &'static str, reason: String| { why.push(reason); if level == "high" || exposure == "low" { exposure = level; } };
    match device {
        None => raise("high", if mdm_answered { "the device could not be identified" } else { "Intune did not answer" }.into()),
        Some(d) => {
            if !d.encrypted { raise("high", "the disk is not reported as encrypted".into()); }
            if stolen && sensitive { raise("high", "stolen from someone who handles restricted data".into()); }
            if stolen { raise("medium", "reported stolen".into()); }
            if sensitive { raise("medium", "the owner handles restricted data".into()); }
            if d.compliance != "compliant" { raise("medium", format!("compliance state is {}", d.compliance)); }
            if hours >= 24 { raise("medium", format!("missing for {hours} hours")); }
        }
    }
    let removal = match device { Some(d) if exposure != "low" => if d.owner == "company" { "wipe" } else { "retire" }, _ => "none" };
    let hold = if device.is_some_and(|d| stolen || !d.encrypted) { 0 } else { settings.hold_hours };
    let lockable = device.filter(|d| ["ios", "android", "macos"].contains(&d.os.to_lowercase().as_str()));
    let serial = device.map_or("", |d| d.serial.as_str());
    let label = device.map_or("unidentified device".into(), |d| format!("{} {}", if d.model.is_empty() { &d.os } else { &d.model }, d.serial));
    let title = format!("{} {label} ({})", report.what, report.reporter);
    let listed = devices.iter().map(|d| format!("{} {}", d.name, d.serial)).collect::<Vec<_>>().join(", ");
    let last = match device {
        Some(d) => format!("Owner type {}, last sync {}", d.owner, if d.last_sync.is_empty() { "unknown" } else { &d.last_sync }),
        None => format!("Enrolled devices for this person: {}", if listed.is_empty() { "none" } else { &listed }),
    };
    let reasons_text = if why.is_empty() { "encrypted, compliant and recently seen".to_string() } else { why.join("; ") };
    let case = format!(":iphone: {title}\nExposure {exposure}: {reasons_text}\nLast seen {} at {}\n{last}", report.last_seen, if report.place.is_empty() { "an unknown place" } else { &report.place });
    let review = device.map_or(sensitive, |d| !d.encrypted);
    let deadline = (at.to_utc() + Duration::hours(72)).format("%Y-%m-%d %H:%M").to_string();
    let steps = [lockable.map(|_| "lock the device"), okta_id.as_ref().filter(|s| !s.is_empty()).map(|_| "sign the user out of all sessions")].into_iter().flatten().collect::<Vec<_>>().join(" and ");
    let id = device.map_or("", |d| d.id.as_str());
    let action = if removal == "wipe" { "Wipe the whole device" } else { "Retire it (removes company data only)" };
    let police = if stolen { "Please report the theft to the police and send us the reference. " } else { "" };
    let none = removal == "none";
    Ok(json!({ "exposure": exposure, "reasons": why, "title": title, "caseText": case, "serial": serial, "removal": removal, "holdHours": hold,
        "lockUrl": lockable.map_or(String::new(), |d| format!("{GRAPH}/{}/remoteLock", d.id)),
        "removeUrl": if none { String::new() } else { format!("{GRAPH}/{id}/{removal}") },
        "containQuestion": format!("{title}. Exposure {exposure}. Approve containment: {}?", if steps.is_empty() { "nothing can be done automatically, act by hand" } else { &steps }),
        "removeQuestion": if none { String::new() } else { format!("{label} is still missing. {action}? This cannot be undone.") },
        "reporterText": format!("We have your report about the {} device ({label}). Security will contact you. {police}You may be signed out of company applications. If you find the device, tell us before you use it.", report.what),
        "privacyText": if review { format!("{title}: assess whether personal data is at risk. If this is a notifiable breach under GDPR, the authority should be told by {deadline} UTC (72 hours from this report).") } else { String::new() } }))
}

// Act

fn jira(k: &mut Kit, step: &str, summary: &str, description: &str) -> Result<()> {
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") }, "summary": summary, "description": description } });
    k.send(step, "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn command(k: &mut Kit, step: &str, method: &str, url: &str, auth: &str) -> Result<()> {
    k.send(step, method, url, Req { auth: Some(auth), ..Default::default() })?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let s = |key: &str| out[key].as_str().unwrap_or_default();
    let security = k.setting("SECURITY_CHANNEL", "#security");
    k.slack("Post case", &security, s("caseText"))?;
    k.gmail("Tell reporter", input["report"]["reporter"].as_str().unwrap_or_default(), "Your lost device report", s("reporterText"))?;
    jira(k, "Open incident", s("title"), s("caseText"))?;
    if !s("privacyText").is_empty() {
        jira(k, "Open privacy task", &format!("Privacy assessment: {}", s("title")), s("privacyText"))?;
        let channel = k.setting("PRIVACY_CHANNEL", "#privacy");
        k.slack("Tell privacy lead", &channel, s("privacyText"))?;
    }
    if !k.approval("Ask to contain", &security, s("containQuestion"))? {
        k.slack("Warn nothing contained", &security, &format!(":rotating_light: No decision or refused: nothing was locked or signed out for {}.", s("title")))?;
        return Ok(());
    }
    if !s("lockUrl").is_empty() { command(k, "Lock device", "POST", s("lockUrl"), GRAPH_AUTH)?; }
    if let Some(id) = input["oktaId"].as_str() {
        let url = format!("{}/api/v1/users/{id}/sessions?oauthTokens=true", k.setting("OKTA_URL", "https://example.okta.com"));
        command(k, "Revoke sessions", "DELETE", &url, OKTA_AUTH)?;
    }
    if s("removal") == "none" { return Ok(()); }
    if k.live { std::thread::sleep(std::time::Duration::from_secs(out["holdHours"].as_u64().unwrap_or(0) * 3600)); }
    let since = stamp(input["report"]["lastSeen"].as_str().unwrap_or_default()).ok_or("bad lastSeen")?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let rows = k.sheet_rows("Read found list", &sheet, "Found")?;
    let serial = s("serial");
    let found = rows.as_array().into_iter().flatten().any(|r| !text(&r["serial"]).is_empty() && text(&r["serial"]).to_uppercase() == serial.to_uppercase() && stamp(&text(&r["foundAt"])).is_some_and(|t| t >= since));
    if found {
        k.slack("Note device recovered", &security, &format!("Device {serial} is on the found list. No data was removed. Unlock it and check it."))?;
    } else if !k.approval("Ask to remove data", &security, s("removeQuestion"))? {
        k.slack("Note data kept", &security, &format!("No data was removed from {serial}. The incident stays open."))?;
    } else {
        command(k, "Remove data", "POST", s("removeUrl"), GRAPH_AUTH)?;
        k.slack("Confirm removal sent", &security, &format!("Intune accepted the {} command for {serial}. It runs when the device next connects.", s("removal")))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
