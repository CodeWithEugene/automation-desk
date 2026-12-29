//! Cluster support tickets into known issues. See ../README.md.
use adesk::chrono::{DateTime, Duration};
use adesk::{json, Kit, Req, Result, Value};
use std::collections::{BTreeMap, BTreeSet};

const STOP: &str = "the and for that this with you your are was not but have has had from they them can cannot our out get got when what all any been just hello please thanks thank team help issue problem since today there their its will would could about after before into also still very some more";
const AUTH: Option<&str> = Some("basic:ZENDESK_USER:ZENDESK_API_TOKEN");
const COLUMNS: [&str; 4] = ["kind", "ids", "size", "at"];

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn n(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }
fn arr(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn ts(t: &str) -> f64 { DateTime::parse_from_rfc3339(t).map(|d| d.timestamp_millis() as f64 / 1000.0).unwrap_or(f64::NAN) }
fn zendesk(k: &Kit) -> String { k.setting("ZENDESK_URL", "https://example.zendesk.com") }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }
fn joined(ids: &[Value], sep: &str) -> String { ids.iter().map(Value::to_string).collect::<Vec<_>>().join(sep) }

// Collect

fn slim(t: &Value) -> Value { json!({ "id": t["id"], "subject": s(&t["subject"]), "description": s(&t["description"]).chars().take(2000).collect::<String>() }) }

fn build_input(k: &mut Kit) -> Result<Value> {
    let mut cfg = json!({});
    for (name, env, value) in [("windowHours", "WINDOW_HOURS", json!(6)), ("strongMatch", "STRONG_MATCH", json!(0.5)), ("weakMatch", "WEAK_MATCH", json!(0.3)), ("sameIssue", "SAME_ISSUE", json!(0.4)),
        ("minRequesters", "MIN_REQUESTERS", json!(4)), ("majorRequesters", "MAJOR_REQUESTERS", json!(10)), ("surgePerHour", "SURGE_PER_HOUR", json!(5)), ("surgeQuietHours", "SURGE_QUIET_HOURS", json!(4)),
        ("askAgainHours", "ASK_AGAIN_HOURS", json!(24))] { cfg[name] = k.setting_json(env, value)?; }
    let search = zendesk(k) + "/api/v2/search";
    let problems = k.fetch("Read open problems", "GET", &search, Req { query: &[("query", "type:ticket ticket_type:problem status<solved")], auth: AUTH, ..Default::default() })?;
    let now = k.now();
    let since = (DateTime::parse_from_rfc3339(&now)? - Duration::hours(n(&cfg["windowHours"]) as i64)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let created = format!("type:ticket status<solved created>{since}");
    let query = [("query", created.as_str()), ("sort_by", "created_at"), ("sort_order", "desc")];
    let recent = k.fetch("Read recent tickets", "GET", &search, Req { query: &query, auth: AUTH, ..Default::default() })?;
    let memory = k.sheet_rows("Read earlier questions", &sheet(k), "Clusters")?;
    let tickets: Vec<Value> = arr(&recent["results"]).iter().map(|t| {
        let mut out = slim(t);
        for (to, from) in [("requesterId", "requester_id"), ("createdAt", "created_at"), ("type", "type"), ("problemId", "problem_id")] { out[to] = t[from].clone(); }
        out
    }).collect();
    let memory: Vec<Value> = arr(&memory).iter().filter(|m| !s(&m["kind"]).is_empty()).map(|m| {
        let text = m["ids"].as_str().map(String::from).unwrap_or_else(|| m["ids"].to_string());
        let ids: Vec<i64> = text.split(' ').filter_map(|i| i.parse().ok()).collect();
        json!({ "kind": m["kind"], "ids": ids, "size": m["size"], "at": m["at"] })
    }).collect();
    Ok(json!({ "now": now, "tickets": tickets, "problems": arr(&problems["results"]).iter().map(slim).collect::<Vec<_>>(), "memory": memory, "settings": cfg }))
}

// Decide

fn tokens(t: &Value) -> BTreeSet<String> {
    format!("{} {}", s(&t["subject"]), s(&t["description"])).to_lowercase().split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|w| w.len() >= 3 && !STOP.split(' ').any(|x| x == *w)).map(String::from).collect()
}

/// Shared words as a share of the shorter text. Under 3 shared words is chance.
fn similarity(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let shared = a.intersection(b).count();
    if shared < 3 { 0.0 } else { shared as f64 / a.len().min(b.len()) as f64 }
}

fn run(data: Value) -> Result<Value> {
    let (now, cfg) = (s(&data["now"]), &data["settings"]);
    let limit = |key: &str| n(&cfg[key]);
    let age = |t: &Value| (ts(now) - ts(s(t))) / 3600.0;
    let ids_in = |kind: &str, hours: f64| -> Vec<Value> { arr(&data["memory"]).iter().filter(|m| m["kind"] == kind && age(&m["at"]) < hours).flat_map(|m| arr(&m["ids"]).to_vec()).collect() };
    let mut loose: Vec<&Value> = arr(&data["tickets"]).iter().filter(|t| t["type"] != "problem" && t["type"] != "incident" && n(&t["problemId"]) == 0.0 && age(&t["createdAt"]) <= limit("windowHours")).collect();
    loose.sort_by(|a, b| s(&a["createdAt"]).cmp(s(&b["createdAt"])).then(n(&a["id"]).total_cmp(&n(&b["id"]))));
    let known: Vec<(&Value, BTreeSet<String>)> = arr(&data["problems"]).iter().map(|p| (p, tokens(p))).collect();

    let (mut strong, mut weak, mut unknown) = (vec![], vec![], vec![]);
    for t in &loose {
        let words = tokens(t);
        let mut best: Option<(&Value, f64)> = None;
        for (p, theirs) in &known {
            let score = similarity(&words, theirs);
            if score > best.map_or(0.0, |b| b.1) { best = Some((*p, score)); }
        }
        match best {
            Some((p, score)) if score >= limit("strongMatch") => strong.push((*t, p)),
            Some((p, score)) if score >= limit("weakMatch") => weak.push((*t, p)),
            _ => unknown.push((*t, words)),
        }
    }

    let matched = |p: &Value| -> Vec<&Value> { strong.iter().filter(|m| m.1["id"] == p["id"]).map(|m| m.0).collect() };
    let asked = ids_in("link", limit("askAgainHours"));
    let mut groups: Vec<(&Value, Vec<Value>)> = known.iter().map(|(p, _)| (*p, matched(p).iter().map(|t| t["id"].clone()).filter(|id| !asked.contains(id)).collect::<Vec<_>>())).filter(|g| !g.1.is_empty()).collect();
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(n(&a.0["id"]).total_cmp(&n(&b.0["id"]))));
    let link = groups.first().map(|(p, ids)| json!({ "problemId": p["id"], "subject": p["subject"], "ids": ids }));

    let surged = ids_in("surge", limit("surgeQuietHours"));
    let surges: Vec<Value> = known.iter().filter_map(|(p, _)| {
        let fresh: Vec<&Value> = matched(p).into_iter().filter(|t| age(&t["createdAt"]) <= 1.0).collect();
        (fresh.len() as f64 >= limit("surgePerHour") && !fresh.iter().any(|t| surged.contains(&t["id"]))).then(|| json!({ "problemId": p["id"],
            "ids": fresh.iter().map(|t| t["id"].clone()).collect::<Vec<_>>(), "text": format!("{} new tickets in the last hour match known problem {} \"{}\".", fresh.len(), p["id"], s(&p["subject"])) }))
    }).collect();

    let suggested = ids_in("suggest", limit("askAgainHours"));
    let maybe: Vec<&(&Value, &Value)> = weak.iter().filter(|m| !suggested.contains(&m.0["id"])).collect();
    let suggestions = (!maybe.is_empty()).then(|| {
        let lines = maybe.iter().map(|(t, p)| format!("- ticket {} \"{}\" may belong to problem {}", t["id"], s(&t["subject"]), p["id"])).collect::<Vec<_>>().join("\n");
        json!({ "ids": maybe.iter().map(|m| m.0["id"].clone()).collect::<Vec<_>>(), "text": format!("Possible matches, check by hand:\n{lines}") })
    });

    // Each group keeps the words of its first ticket, so it cannot drift from one topic to another.
    let mut clusters: Vec<(BTreeSet<String>, Vec<&Value>)> = vec![];
    for (t, words) in &unknown {
        match clusters.iter_mut().find(|c| similarity(words, &c.0) >= limit("sameIssue")) {
            Some(home) => home.1.push(t),
            None => clusters.push((words.clone(), vec![t])),
        }
    }
    let declined: Vec<&Value> = arr(&data["memory"]).iter().filter(|m| m["kind"] == "new" && age(&m["at"]) < limit("askAgainHours")).collect();
    let mut ready: Vec<(usize, Vec<&Value>)> = clusters.into_iter().filter_map(|(_, members)| {
        let people = members.iter().map(|t| t["requesterId"].to_string()).collect::<BTreeSet<_>>().len();
        let seen = declined.iter().any(|m| members.iter().any(|t| arr(&m["ids"]).contains(&t["id"])) && (members.len() as f64) < n(&m["size"]) * 1.5);
        (people as f64 >= limit("minRequesters") && !seen).then_some((people, members))
    }).collect();
    ready.sort_by(|a, b| b.0.cmp(&a.0).then(n(&a.1[0]["id"]).total_cmp(&n(&b.1[0]["id"]))));
    let cluster = ready.first().map(|(people, members)| {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for w in members.iter().flat_map(|t| tokens(t)) { *counts.entry(w).or_default() += 1; }
        let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let top = ranked.iter().take(5).map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ");
        let examples = members.iter().take(5).map(|t| format!("- {}: {}", t["id"], s(&t["subject"]))).collect::<Vec<_>>().join("\n");
        json!({ "ids": members.iter().map(|t| t["id"].clone()).collect::<Vec<_>>(), "size": members.len(), "people": people, "major": *people as f64 >= limit("majorRequesters"),
            "subject": format!("{} reports: {}", members.len(), s(&members[0]["subject"])),
            "body": format!("{people} customers reported this since {}. Common words: {top}.\n{examples}", s(&members[0]["createdAt"])) })
    });
    Ok(json!({ "link": link, "surges": surges, "suggestions": suggestions, "cluster": cluster,
        "counts": { "looked": loose.len(), "strong": strong.len(), "weak": weak.len(), "unknown": unknown.len() } }))
}

// Act

fn remember(k: &mut Kit, step: &str, kind: &str, ids: &[Value], at: &Value) -> Result<()> {
    let id = sheet(k);
    k.sheet_append(step, &id, "Clusters", &COLUMNS, &[json!({ "kind": kind, "ids": joined(ids, " "), "size": ids.len(), "at": at })])?;
    Ok(())
}

fn bulk(k: &mut Kit, step: &str, ids: &[Value], problem: &Value) -> Result<Value> {
    let url = format!("{}/api/v2/tickets/update_many?ids={}", zendesk(k), joined(ids, ","));
    let body = json!({ "ticket": { "type": "incident", "problem_id": problem, "additional_tags": ["known-issue"] } });
    k.send(step, "PUT", &url, Req { body: Some(body), auth: AUTH, ..Default::default() })
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (support, leads, oncall) = (k.setting("SUPPORT_CHANNEL", "#support"), k.setting("LEAD_CHANNEL", "#support-leads"), k.setting("ONCALL_CHANNEL", "#on-call"));
    let (link, cluster, at) = (&out["link"], &out["cluster"], &data["now"]);
    for x in arr(&out["surges"]) {
        k.slack("Page the on-call channel", &oncall, &format!(":rotating_light: {}", s(&x["text"])))?;
        remember(k, "Remember surge", "surge", arr(&x["ids"]), at)?;
    }
    if !out["suggestions"].is_null() {
        k.slack("List doubtful matches", &support, s(&out["suggestions"]["text"]))?;
        remember(k, "Remember suggestions", "suggest", arr(&out["suggestions"]["ids"]), at)?;
    }
    if cluster["major"] == true { k.slack("Warn on-call now", &oncall, &format!(":rotating_light: Possible outage: {}", s(&cluster["subject"])))?; }
    // A live run stops at a question it has no answer for, so questions come after the alerts and are recorded once answered.
    if !link.is_null() {
        let ids = arr(&link["ids"]);
        let ok = k.approval("Ask to link them", &leads, &format!("Link {} ticket(s) to problem {} \"{}\"? Tickets: {}. Solving the problem later solves them too.", ids.len(), link["problemId"], s(&link["subject"]), joined(ids, ", ")))?;
        remember(k, "Remember link question", "link", ids, at)?;
        if ok {
            let job = bulk(k, "Link to the problem", ids, &link["problemId"])?["job_status"]["id"].clone();
            let url = format!("{}/api/v2/job_statuses/{}", zendesk(k), s(&job));
            let status = k.fetch("Confirm the link job", "GET", &url, Req { auth: AUTH, ..Default::default() })?;
            k.slack("Report the link", &support, &format!("Linking {} ticket(s) to problem {}: job {}.", ids.len(), link["problemId"], s(&status["job_status"]["status"])))?;
        }
    }
    if !cluster.is_null() {
        let subject = s(&cluster["subject"]);
        let ok = k.approval("Ask to open a problem", &leads, &format!("{subject}\n{}\n\nOpen a problem ticket and link these?", s(&cluster["body"])))?;
        remember(k, "Remember cluster question", "new", arr(&cluster["ids"]), at)?;
        if !ok {
            k.slack("Note the refusal", &leads, &format!("Not opened: {subject}. This group is asked about again only if it grows by half."))?;
            return Ok(());
        }
        let url = zendesk(k) + "/api/v2/tickets";
        let priority = if cluster["major"] == true { "urgent" } else { "high" };
        let body = json!({ "ticket": { "subject": subject, "type": "problem", "priority": priority, "tags": ["known-issue"], "comment": { "public": false, "body": cluster["body"] } } });
        let ticket = k.send("Create problem ticket", "POST", &url, Req { body: Some(body), auth: AUTH, ..Default::default() })?["ticket"]["id"].clone();
        bulk(k, "Link the cluster", arr(&cluster["ids"]), &ticket)?;
        k.slack("Tell the support team", &support, &format!("Known issue opened as problem {ticket}: {subject}. Link new reports to it."))?;
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
