//! Pulse survey digest with small-group anonymity. See ../README.md.
use adesk::{json, Kit, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};

const HISTORY_COLUMNS: [&str; 4] = ["wave", "unit", "favourablePct", "enps"];
const ACTION_COLUMNS: [&str; 6] = ["wave", "team", "owner", "favourablePct", "change", "status"];
const RUN_COLUMNS: [&str; 3] = ["wave", "status", "loggedAt"];
const SYSTEM: &str = "You group anonymous staff survey comments into themes. Use only the comments given. For each theme, give a short label and copy exact substrings from the comments that support it, one per comment. Never guess who wrote a comment or name a person or team.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, wave: String, closes_on: String, teams: Vec<Team>, responses: Vec<Response>, comments: Vec<String>, themes: Option<Vec<Theme>>, themes_error: Option<String>, history: Vec<History>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Team { team: String, department: String, manager_email: String, invited: i64 }

#[derive(Deserialize)]
struct Response { team: Option<String>, scores: Vec<Option<i64>>, enps: Option<i64> }

#[derive(Deserialize)]
struct Theme { theme: String, #[serde(default)] quotes: Vec<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History { wave: String, unit: String, favourable_pct: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { min_group: i64, comment_min: usize, theme_min: usize, target_rate_pct: i64, drop_points: i64 }

struct Unit<'a> { team: &'a Team, rows: Vec<&'a Response>, n: i64, shown: bool }

fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }

fn plain(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }

// Collect

/// Remove contact details, long numbers and known names before a comment leaves the sheet.
fn scrub(text: &str, names: &HashSet<String>) -> String {
    text.split_whitespace().map(|word| {
        let lower = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        let core = lower.split(['\'', '’']).next().unwrap_or("");
        if word.contains('@') { "[contact]" }
        else if word.chars().filter(char::is_ascii_digit).count() >= 3 { "[number]" }
        else if names.contains(core) { "[name]" }
        else { word }
    }).collect::<Vec<_>>().join(" ")
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let mut settings = json!({});
    for (key, env, default) in [("minGroup", "MIN_GROUP", 5), ("commentMin", "COMMENT_MIN", 8), ("themeMin", "THEME_MIN", 3), ("targetRatePct", "TARGET_RATE_PCT", 60), ("dropPoints", "DROP_POINTS", 10)] {
        settings[key] = k.setting_json(env, json!(default))?;
    }
    let id = sheet(k);
    let runs = k.sheet_rows("Read past runs", &id, "Runs")?;
    let plan = list(&runs, "Runs")?.iter().filter(|r| r["status"] == "planned").max_by_key(|r| plain(&r["wave"])).ok_or("Add a row with status planned, a wave and closesOn to the Runs tab")?;
    let (wave, closes) = (plain(&plan["wave"]), plain(&plan["closesOn"]));
    if list(&runs, "Runs")?.iter().any(|r| r["wave"] == *wave && r["status"] == "published") { k.stop(&format!("{wave} is already published")); }
    let rows = k.sheet_rows("Read responses", &id, "Responses")?;
    let teams = k.sheet_rows("Read teams", &id, "Teams")?;
    let people = k.sheet_rows("Read staff names", &id, "People")?;
    let history = k.sheet_rows("Read history", &id, "History")?;

    let mut latest: Vec<(String, &Value)> = vec![];
    for (i, r) in list(&rows, "Responses")?.iter().filter(|r| r["wave"] == *wave).enumerate() {
        let token = plain(&r["token"]);
        let key = if token.is_empty() { format!("row{i}") } else { token };
        match latest.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => if plain(&r["submittedAt"]) >= plain(&slot.1["submittedAt"]) { slot.1 = r; },
            None => latest.push((key, r)),
        }
    }
    let names: HashSet<String> = list(&people, "People")?.iter().flat_map(|p| plain(&p["name"]).split_whitespace().filter(|w| w.chars().count() > 1).map(str::to_lowercase).collect::<Vec<_>>()).collect();
    let mut comments: Vec<String> = latest.iter().map(|(_, r)| scrub(&plain(&r["comment"]), &names)).filter(|c| !c.is_empty()).collect();
    comments.sort();

    let (mut themes, mut error) = (json!([]), Value::Null);
    if now.get(..10).unwrap_or("") > closes.as_str() && comments.len() as u64 >= settings["commentMin"].as_u64().unwrap_or(0) {
        let schema = json!({ "type": "object", "additionalProperties": false, "required": ["themes"], "properties": { "themes": { "type": "array", "items": {
            "type": "object", "additionalProperties": false, "required": ["theme", "quotes"], "properties": { "theme": { "type": "string" }, "quotes": { "type": "array", "items": { "type": "string" } } } } } } });
        let answer = k.claude("Find themes", SYSTEM, &format!("Comments:\n{}", serde_json::to_string(&comments)?), schema, None)?;
        themes = answer["themes"].clone();
        error = answer["error"].clone();
    }
    let whole = |v: &Value| v.as_i64().map_or(Value::Null, |n| json!(n));
    Ok(json!({ "now": now, "wave": wave, "closesOn": closes,
        "teams": list(&teams, "Teams")?.iter().filter(|t| !plain(&t["team"]).is_empty()).map(|t| json!({ "team": t["team"], "department": t["department"], "managerEmail": t["managerEmail"], "invited": t["invited"] })).collect::<Vec<_>>(),
        "responses": latest.iter().map(|(_, r)| json!({ "team": r["team"], "scores": [whole(&r["q1"]), whole(&r["q2"]), whole(&r["q3"])], "enps": whole(&r["enps"]) })).collect::<Vec<_>>(),
        "comments": comments, "themes": themes, "themesError": error,
        "history": list(&history, "History")?.iter().filter(|h| !plain(&h["wave"]).is_empty()).map(|h| json!({ "wave": h["wave"], "unit": h["unit"], "favourablePct": h["favourablePct"] })).collect::<Vec<_>>(),
        "settings": settings }))
}

// Decide

fn pct(part: i64, total: i64) -> Option<i64> { (total != 0).then(|| (100.0 * part as f64 / total as f64 + f64::EPSILON + 0.5).floor() as i64) }

/// Favourable share, eNPS and participation for one group.
fn figures(rows: &[&Response], invited: i64, min: i64) -> (Option<i64>, Option<i64>, Option<i64>) {
    let answers: Vec<i64> = rows.iter().flat_map(|r| r.scores.iter().flatten().copied()).filter(|v| (1..=5).contains(v)).collect();
    let enps: Vec<i64> = rows.iter().filter_map(|r| r.enps).filter(|v| (0..=10).contains(v)).collect();
    let count = |list: &[i64], f: fn(i64) -> bool| list.iter().filter(|v| f(**v)).count() as i64;
    let net = count(&enps, |v| v >= 9) - count(&enps, |v| v <= 6);
    let score = if enps.len() as i64 >= min { pct(net, enps.len() as i64) } else { None };
    (pct(count(&answers, |v| v >= 4), answers.len() as i64), score, pct(rows.len() as i64, invited))
}

/// Hide one more group when the hidden ones add up to fewer than the minimum, so that total minus shown reveals nobody.
fn protect(groups: Vec<(i64, &str, &mut bool)>, min: i64) {
    let mut hidden: i64 = groups.iter().filter(|g| !*g.2).map(|g| g.0).sum();
    let mut shown: Vec<(i64, &str, &mut bool)> = groups.into_iter().filter(|g| *g.2).collect();
    shown.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
    for (n, _, flag) in shown {
        if hidden == 0 || hidden >= min { break; }
        *flag = false;
        hidden += n;
    }
}

fn signed(v: i64) -> String { if v > 0 { format!("+{v}") } else { v.to_string() } }

fn line(r: &Value) -> String {
    let name = r["name"].as_str().unwrap_or("");
    if r["shown"] != true { return format!("{name}: not shown, too few responses"); }
    let change = r["change"].as_i64().map(|c| format!(" ({})", signed(c))).unwrap_or_default();
    let enps = r["enps"].as_i64().map_or("n/a".into(), |v| v.to_string());
    format!("{name}: {}% favourable{change}, eNPS {enps}, {}% answered", r["favourablePct"], r["participationPct"])
}

fn run(data: Value) -> Result<Value> {
    let Input { now, wave, closes_on, teams, responses, comments, themes, themes_error, history, settings: cfg } = serde_json::from_value(data)?;
    let min = cfg.min_group;
    let mut out = json!({ "status": "open", "wave": wave, "reminders": [], "company": null, "departments": [], "teams": [], "themes": [], "themesNote": null, "digest": null, "managerNotes": [], "actions": [], "history": [] });
    let mut units: Vec<Unit> = teams.iter().map(|team| {
        let rows: Vec<&Response> = responses.iter().filter(|r| r.team.as_deref() == Some(&team.team)).collect();
        let n = rows.len() as i64;
        Unit { team, rows, n, shown: n >= min }
    }).collect();

    if now.get(..10).unwrap_or("") <= closes_on.as_str() {
        // Only participation is mentioned, and never for a team small enough for a manager to count who is left.
        out["reminders"] = units.iter().filter(|u| u.team.invited >= min && u.n * 100 < cfg.target_rate_pct * u.team.invited).map(|u| json!({
            "team": u.team.team, "to": u.team.manager_email, "subject": format!("Pulse survey {wave}: please remind your team"),
            "text": format!("The survey closes on {closes_on}. Participation in {} is below {}%. Please remind everyone, and do not ask who has answered.", u.team.team, cfg.target_rate_pct) })).collect();
        return Ok(out);
    }

    let known: Vec<&Response> = units.iter().flat_map(|u| u.rows.iter().copied()).collect();
    if (known.len() as i64) < min { out["status"] = json!("hold"); return Ok(out); }
    out["status"] = json!("review");

    let names: BTreeSet<&str> = teams.iter().map(|t| t.department.as_str()).collect();
    for name in &names {
        protect(units.iter_mut().filter(|u| u.team.department == *name).map(|u| (u.n, u.team.team.as_str(), &mut u.shown)).collect(), min);
    }
    let size = |name: &str| units.iter().filter(|u| u.team.department == name).map(|u| u.n).sum::<i64>();
    let mut departments: Vec<(i64, &str, bool)> = names.iter().map(|n| (size(n), *n, size(n) >= min)).collect();
    protect(departments.iter_mut().map(|d| (d.0, d.1, &mut d.2)).collect(), min);
    for u in units.iter_mut() {
        if departments.iter().any(|d| d.1 == u.team.department && !d.2) { u.shown = false; }
    }

    let earlier: Vec<&History> = history.iter().filter(|h| h.wave < wave).collect();
    let last = earlier.iter().map(|h| h.wave.as_str()).max();
    let mut stored: Vec<Value> = vec![];
    let mut report = |unit: String, name: &str, rows: &[&Response], invited: i64, shown: bool| -> Value {
        if !shown { return json!({ "name": name, "shown": false, "favourablePct": null, "enps": null, "participationPct": null, "change": null }); }
        let (favourable, enps, participation) = figures(rows, invited, min);
        stored.push(json!({ "wave": wave, "unit": unit, "favourablePct": favourable, "enps": enps }));
        let change = earlier.iter().find(|h| Some(h.wave.as_str()) == last && h.unit == unit).zip(favourable).map(|(h, f)| f - h.favourable_pct);
        json!({ "name": name, "shown": true, "favourablePct": favourable, "enps": enps, "participationPct": participation, "change": change })
    };

    let company = report("company".into(), "Company", &known, teams.iter().map(|t| t.invited).sum(), true);
    let by_department: Vec<Value> = departments.iter().map(|d| {
        let members: Vec<&Unit> = units.iter().filter(|u| u.team.department == d.1).collect();
        let rows: Vec<&Response> = members.iter().flat_map(|u| u.rows.iter().copied()).collect();
        report(format!("department:{}", d.1), d.1, &rows, members.iter().map(|u| u.team.invited).sum(), d.2)
    }).collect();
    units.sort_by(|a, b| a.team.team.cmp(&b.team.team));
    let by_team: Vec<Value> = units.iter().map(|u| report(format!("team:{}", u.team.team), &u.team.team, &u.rows, u.team.invited, u.shown)).collect();

    // A theme is kept only when its quotes really occur in enough different comments. Quotes are never published.
    let mut note: Option<String> = None;
    let mut kept: Vec<(usize, String)> = vec![];
    if comments.len() < cfg.comment_min { note = Some(format!("Fewer than {} comments, so no themes were drawn.", cfg.comment_min)); }
    else if let (None, Some(themes)) = (themes_error.filter(|e| !e.is_empty()), themes) {
        for t in themes {
            let found = comments.iter().filter(|c| t.quotes.iter().any(|q| q.encode_utf16().count() >= 12 && c.contains(q.as_str()))).count();
            if found >= cfg.theme_min && t.theme.encode_utf16().count() <= 60 && !t.theme.contains("[name]") { kept.push((found, t.theme)); }
        }
        kept.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        kept.truncate(5);
    } else { note = Some("Comment themes could not be produced. Read the comments yourself before approving.".into()); }

    let mut digest = vec![format!("Pulse survey {wave}"), line(&company), String::new(), "By department".into()];
    digest.extend(by_department.iter().map(line));
    digest.extend([String::new(), "Comment themes".into()]);
    if kept.is_empty() { digest.push(note.clone().unwrap_or("No theme reached the minimum.".into())); }
    digest.extend(kept.iter().map(|(n, t)| format!("{t} ({n} comments)")));

    let (mut notes, mut actions) = (vec![], vec![]);
    for (u, r) in units.iter().zip(&by_team) {
        let shown = r["shown"] == true;
        let text = if shown { format!("{}\n\nTalk the result through with your team and pick one thing to change.", line(r)) }
            else { format!("There are not enough responses to show {} without pointing at individuals. Department and company results will be shared instead.", u.team.team) };
        notes.push(json!({ "team": u.team.team, "to": u.team.manager_email, "subject": format!("Pulse survey {wave}: {}", u.team.team), "text": text }));
        if let Some(change) = r["change"].as_i64().filter(|c| shown && *c <= -cfg.drop_points) {
            actions.push(json!({ "wave": wave, "team": u.team.team, "owner": u.team.manager_email, "favourablePct": r["favourablePct"], "change": change, "status": "open" }));
        }
    }
    out["company"] = company;
    out["departments"] = json!(by_department);
    out["teams"] = json!(by_team);
    out["themes"] = kept.iter().map(|(n, t)| json!({ "theme": t, "comments": n })).collect();
    out["themesNote"] = json!(note);
    out["digest"] = json!(digest.join("\n"));
    out["managerNotes"] = json!(notes);
    out["actions"] = json!(actions);
    out["history"] = json!(stored);
    Ok(out)
}

// Act

fn log(k: &mut Kit, step: &str, status: &str, data: &Value, out: &Value) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "Runs", &RUN_COLUMNS, &[json!({ "wave": out["wave"], "status": status, "loggedAt": data["now"] })])?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("HR_CHANNEL", "#people-ops");
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    if out["status"] == "open" {
        for m in list(&out["reminders"], "reminders")? { k.gmail("Remind managers", &s(&m["to"]), &s(&m["subject"]), &s(&m["text"]))?; }
        return Ok(());
    }
    if out["status"] == "hold" {
        k.slack("Tell HR too few", &channel, &format!("Pulse survey {} closed with too few responses to publish anything without identifying people.", s(&out["wave"])))?;
        return log(k, "Log held wave", "held", data, out);
    }
    if !k.approval("Ask HR to release", &channel, &format!("{}\n\nRelease this to leadership and managers?", s(&out["digest"])))? {
        return log(k, "Log not released", "rejected", data, out);
    }
    for m in list(&out["managerNotes"], "managerNotes")? { k.gmail("Email manager results", &s(&m["to"]), &s(&m["subject"]), &s(&m["text"]))?; }
    let leadership = k.setting("LEADERSHIP_CHANNEL", "#leadership");
    k.slack("Post leadership digest", &leadership, &s(&out["digest"]))?;
    let id = sheet(k);
    k.sheet_append("Add team actions", &id, "Actions", &ACTION_COLUMNS, list(&out["actions"], "actions")?)?;
    k.sheet_append("Store wave figures", &id, "History", &HISTORY_COLUMNS, list(&out["history"], "history")?)?;
    log(k, "Log published wave", "published", data, out) // last, so a failed run is repeated
}

adesk::automation!(build_input, run, act);
