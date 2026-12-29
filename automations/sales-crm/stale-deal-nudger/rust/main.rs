//! Remind reps about deals without customer contact, step by step. See ../README.md.
use adesk::chrono::{DateTime, Duration, NaiveDate, Utc};
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;
use std::collections::HashMap;

const DAY: i64 = 86_400_000;
const API: &str = "https://api.pipedrive.com/api/v2";
const AUTH: Option<&str> = Some("header:x-api-token:PIPEDRIVE_API_TOKEN");
const COLUMNS: [&str; 6] = ["loggedAt", "dealId", "kind", "step", "ownerId", "outcome"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { now: String, deals: Vec<Deal>, stages: Vec<Stage>, reps: Vec<Rep>, nudges: Vec<Nudge>, snoozes: Vec<Snooze>, won_days: Vec<i64>, list_cut: bool, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Deal {
    id: i64, title: String, value: f64, currency: String, owner_id: i64, stage_id: i64, added_at: String, stage_changed_at: Option<String>, last_mail_at: Option<String>, last_contact_at: Option<String>,
    close_date: Option<String>, next_activity_date: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stage { id: i64, name: String, limit_days: Option<i64> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rep { owner_id: i64, name: String, slack_id: String, manager_slack_id: String, away_until: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nudge { logged_at: String, deal_id: i64, kind: String, step: i64, outcome: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snooze { deal_id: i64, until: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    web_url: String, page_size: i64, utc_offset_minutes: i64, default_limit_days: i64, park_days: i64, gap_days: Vec<i64>, date_repeat_days: i64, max_snooze_days: i64, keep_days: i64, max_per_rep: usize,
    min_won: usize, cycle_factor: i64, rates: HashMap<String, f64>,
}

struct Due<'a> { deal: &'a Deal, rep: Option<usize>, quiet: bool, step: i64, quiet_days: i64, why: Vec<String>, weight: f64, line: String }

fn ms(iso: &str) -> Result<i64> { Ok(DateTime::parse_from_rfc3339(iso)?.timestamp_millis()) }
fn text(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn whole(v: &Value) -> Result<i64> { Ok(text(v).trim().parse()?) }
fn rows(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn slack_safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn count(n: i64, word: &str) -> String { format!("{n} {word}{}", if n == 1 { "" } else { "s" }) }
fn filled(v: &Value) -> Value { if text(v).is_empty() { Value::Null } else { v.clone() } }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

fn grouped(n: f64) -> String {
    let digits = ((n + 0.5).floor() as i64).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    out
}

// Collect

/// Pipedrive writes some times without a zone. They are UTC.
fn iso(v: &Value) -> Option<String> {
    let t = text(v);
    if t.is_empty() { return None; }
    Some(if DateTime::parse_from_rfc3339(&t).is_ok() { t } else { format!("{}Z", t.replacen(' ', "T", 1)) })
}

/// Field edits do not count as contact. Activities are read only for deals that look quiet or late.
fn shortlist(now: &str, deals: &Value, stages: &[Value], rules: &Value, most: usize) -> Result<Vec<Value>> {
    let mut out = vec![];
    for d in rows(deals) {
        let mut mail: Option<String> = None;
        for t in [iso(&d["last_incoming_mail_time"]), iso(&d["last_outgoing_mail_time"])].into_iter().flatten() {
            if match &mail { Some(m) => ms(&t)? > ms(m)?, None => true } { mail = Some(t); }
        }
        let (added, moved, close) = (iso(&d["add_time"]).ok_or("a deal has no add_time")?, iso(&d["stage_change_time"]), text(&d["expected_close_date"]));
        let limit = stages.iter().find(|s| s["id"] == d["stage_id"]).and_then(|s| s["limitDays"].as_i64()).filter(|n| *n != 0).or(rules["defaultLimitDays"].as_i64()).unwrap_or(14);
        let mut last = ms(&added)?;
        for t in [&moved, &mail].into_iter().flatten() { last = last.max(ms(t)?); }
        if ms(now)? - last > (limit - 1) * DAY || (!close.is_empty() && close.as_str() <= &now[..10]) {
            out.push(json!({ "id": d["id"], "title": d["title"], "value": if d["value"].is_null() { json!(0) } else { d["value"].clone() }, "currency": d["currency"], "ownerId": d["owner_id"], "stageId": d["stage_id"], "addedAt": added,
                "stageChangedAt": moved, "lastMailAt": mail, "closeDate": filled(&d["expected_close_date"]), "nextActivityDate": filled(&d["next_activity_date"]) }));
        }
    }
    out.truncate(most);
    Ok(out)
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, id) = (k.now(), sheet(k));
    let rules = k.setting_json("RULES", json!({ "webUrl": "https://example.pipedrive.com", "pageSize": 500, "utcOffsetMinutes": 180, "defaultLimitDays": 14, "parkDays": 30, "gapDays": [3, 4, 7, 7], "dateRepeatDays": 7, "maxSnoozeDays": 30,
        "keepDays": 30, "maxPerRep": 5, "minWon": 10, "cycleFactor": 2, "rates": { "USD": 1, "EUR": 1.1, "KES": 0.0077 } }))?;
    let reps = k.sheet_rows("Read reps", &id, "Reps")?;
    let nudges = k.sheet_rows("Read reminders", &id, "Reminders")?;
    let snoozes = k.sheet_rows("Read snoozes", &id, "Snooze")?;
    let mut get = |step: &str, path: &str, query: &[(&str, &str)], item: Option<usize>| k.fetch(step, "GET", &format!("{API}/{path}"), Req { query, auth: AUTH, item, ..Default::default() });
    let size = text(&rules["pageSize"]);
    let found = get("Get open deals", "deals", &[("status", "open"), ("sort_by", "update_time"), ("sort_direction", "asc"), ("include_fields", "next_activity_date,last_incoming_mail_time,last_outgoing_mail_time"), ("limit", &size)], None)?;
    let stages: Vec<Value> = rows(&get("Get stages", "stages", &[("limit", "500")], None)?["data"]).iter()
        .map(|s| json!({ "id": s["id"], "name": s["name"], "limitDays": if s["is_deal_rot_enabled"] == true { s["days_to_rotten"].clone() } else { Value::Null } })).collect();
    let won = get("Get won deals", "deals", &[("status", "won"), ("sort_by", "update_time"), ("sort_direction", "desc"), ("limit", "200")], None)?;
    let most = k.setting_json("MAX_CHECKS", json!(100))?.as_u64().unwrap_or(100) as usize;
    let mut deals = shortlist(&now, &found["data"], &stages, &rules, most)?;
    if deals.is_empty() { k.stop("No quiet or late deals"); }
    let kinds = k.setting_json("CONTACT_TYPES", json!(["call", "meeting", "email", "lunch"]))?;
    for (i, d) in deals.iter_mut().enumerate() {
        let deal = text(&d["id"]);
        let query = [("deal_id", deal.as_str()), ("done", "true"), ("sort_by", "due_date"), ("sort_direction", "desc"), ("limit", "20")];
        let done = k.fetch("Get finished activities", "GET", &format!("{API}/activities"), Req { query: &query, auth: AUTH, item: Some(i), ..Default::default() })?;
        let mut last: Option<String> = None;
        for a in rows(&done["data"]).iter().filter(|a| rows(&kinds).contains(&a["type"])) {
            let at = text(&a["marked_as_done_time"]);
            if !at.is_empty() && match &last { Some(l) => ms(&at)? > ms(l)?, None => true } { last = Some(at); }
        }
        d["lastContactAt"] = json!(last);
    }
    let (mut people, mut log, mut paused, mut won_days) = (vec![], vec![], vec![], vec![]);
    for r in rows(&reps).iter().filter(|r| !text(&r["ownerId"]).is_empty()) {
        people.push(json!({ "ownerId": whole(&r["ownerId"])?, "name": r["name"], "slackId": r["slackId"], "managerSlackId": r["managerSlackId"], "awayUntil": filled(&r["awayUntil"]) }));
    }
    for r in rows(&nudges).iter().filter(|r| !text(&r["dealId"]).is_empty()) {
        log.push(json!({ "loggedAt": r["loggedAt"], "dealId": whole(&r["dealId"])?, "kind": r["kind"], "step": whole(&r["step"])?, "outcome": r["outcome"] }));
    }
    for r in rows(&snoozes).iter().filter(|r| !text(&r["dealId"]).is_empty() && text(&r["until"]).len() == 10 && text(&r["until"]).parse::<NaiveDate>().is_ok()) {
        paused.push(json!({ "dealId": whole(&r["dealId"])?, "until": r["until"] }));
    }
    for d in rows(&won["data"]).iter().filter(|d| !text(&d["won_time"]).is_empty()) { won_days.push((ms(&text(&d["won_time"]))? - ms(&text(&d["add_time"]))?).div_euclid(DAY)); }
    Ok(json!({ "now": now, "stages": stages, "deals": deals, "reps": people, "nudges": log, "snoozes": paused, "wonDays": won_days, "listCut": !text(&found["additional_data"]["next_cursor"]).is_empty(), "settings": rules }))
}

// Decide

struct Clock { today: NaiveDate, offset: i64 }

impl Clock {
    fn day(t: &str, offset: i64) -> Result<NaiveDate> {
        Ok(if t.contains('T') { (DateTime::parse_from_rfc3339(t)?.with_timezone(&Utc) + Duration::minutes(offset)).date_naive() } else { t.parse()? })
    }
    /// Whole days since a time or a date; negative for a day ahead.
    fn since(&self, t: &str) -> Result<i64> { Ok((self.today - Self::day(t, self.offset)?).num_days()) }
}

/// The reminder that is due now, or None. Reminders start again from the first step after any contact.
fn next_step(log: &[&Nudge], quiet: bool, touched: &str, clock: &Clock, s: &Settings) -> Result<Option<i64>> {
    for n in log.iter().filter(|n| n.outcome == "kept") { if clock.since(&n.logged_at)? < s.keep_days { return Ok(None); } }
    if !quiet {
        for n in log.iter().filter(|n| n.kind == "date") { if clock.since(&n.logged_at)? < s.date_repeat_days { return Ok(None); } }
        return Ok(Some(1));
    }
    let (mut last, mut last_days) = (0, i64::MAX);
    for n in log.iter().filter(|n| n.kind == "quiet") {
        if ms(&n.logged_at)? <= ms(touched)? { continue; }
        let days = clock.since(&n.logged_at)?;
        if n.step > last { (last, last_days) = (n.step, days); } else if n.step == last { last_days = last_days.min(days); }
    }
    let wait = s.gap_days[(last.max(1) as usize).min(s.gap_days.len()) - 1];
    Ok(if last > 0 && last_days < wait { None } else { Some((last + 1).min(4)) })
}

fn run(data: Value) -> Result<Value> {
    let Input { now, deals, stages, reps, nudges, snoozes, mut won_days, list_cut, settings: s } = serde_json::from_value(data)?;
    let clock = Clock { today: Clock::day(&now, s.utc_offset_minutes)?, offset: s.utc_offset_minutes };
    won_days.sort_unstable();
    let mid = won_days.len() / 2;
    let usual = (won_days.len() >= s.min_won && !won_days.is_empty()).then(|| if won_days.len() % 2 == 1 { won_days[mid] } else { (won_days[mid - 1] + won_days[mid]).div_euclid(2) });

    let (mut due, mut notes): (Vec<Due>, Vec<String>) = (vec![], vec![]);
    for d in &deals {
        let stage = stages.iter().find(|x| x.id == d.stage_id);
        let limit = stage.and_then(|x| x.limit_days).filter(|n| *n != 0).unwrap_or(s.default_limit_days);
        let mut touched = &d.added_at;
        for t in [&d.stage_changed_at, &d.last_mail_at, &d.last_contact_at].into_iter().flatten() { if ms(t)? > ms(touched)? { touched = t; } }
        let quiet_days = clock.since(touched)?;
        let ahead = d.next_activity_date.as_deref().map(|t| clock.since(t)).transpose()?.map(|n| -n);
        let quiet = quiet_days > limit && !ahead.is_some_and(|n| (0..=s.park_days).contains(&n));
        let late = match &d.close_date { Some(t) => clock.since(t)? > 0, None => false };
        if !quiet && !late { continue; }

        let mut snoozed = false;
        for x in snoozes.iter().filter(|x| x.deal_id == d.id) {
            let left = -clock.since(&x.until)?;
            if left < 0 { continue; }
            snoozed = left <= s.max_snooze_days;
            if !snoozed { notes.push(format!("Snooze for deal {} until {} is ignored. The limit is {} days", d.id, x.until, s.max_snooze_days)); }
            break;
        }
        if snoozed { continue; }
        let log: Vec<&Nudge> = nudges.iter().filter(|n| n.deal_id == d.id).collect();
        let Some(step) = next_step(&log, quiet, touched, &clock, &s)? else { continue };

        let (age, mut why) = (clock.since(&d.added_at)?, vec![]);
        if quiet {
            why.push(format!("no customer contact for {} (limit {limit} in {})", count(quiet_days, "day"), stage.map_or("this stage", |x| &x.name)));
            why.push(match (ahead, &d.next_activity_date) {
                (Some(n), Some(date)) if n < 0 => format!("the planned activity of {date} is overdue"),
                (Some(n), _) => format!("the next activity is {n} days away"),
                _ => "nothing is planned".into(),
            });
        }
        if let (true, Some(date)) = (late, &d.close_date) { why.push(format!("the expected close date {date} has passed")); }
        if let Some(u) = usual.filter(|u| age > u * s.cycle_factor) { why.push(format!("open for {age} days, while won deals take {u}")); }
        let rate = s.rates.get(&d.currency).copied().unwrap_or(0.0);
        if rate == 0.0 { notes.push(format!("No exchange rate for {}, so deal {} is ranked last", d.currency, d.id)); }
        let line = format!("- <{}/deal/{}|{}> ({} {}): {}", s.web_url, d.id, slack_safe(&d.title), d.currency, grouped(d.value), slack_safe(&why.join("; ")));
        due.push(Due { deal: d, rep: reps.iter().position(|r| r.owner_id == d.owner_id), quiet, step, quiet_days, why, weight: d.value * rate * (quiet_days as f64 / limit as f64).min(3.0), line });
    }
    due.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.deal.id.cmp(&b.deal.id)));

    let (mut messages, mut tasks, mut log) = (vec![], vec![], vec![]);
    let record = |x: &Due| json!({ "loggedAt": now, "dealId": x.deal.id, "kind": if x.quiet { "quiet" } else { "date" }, "step": x.step, "ownerId": x.deal.owner_id, "outcome": "sent" });
    for (i, rep) in reps.iter().enumerate() {
        let mine: Vec<&Due> = due.iter().filter(|x| x.rep == Some(i) && x.step <= 2).collect();
        let chosen = &mine[..mine.len().min(s.max_per_rep)];
        if chosen.is_empty() { continue; }
        log.extend(chosen.iter().map(|x| record(x)));
        let away = match &rep.away_until { Some(t) if clock.since(t)? <= 0 => Some(t), _ => None };
        let (n, rest) = (chosen.len() as i64, (mine.len() - chosen.len()) as i64);
        let mut lines = vec![match away {
            Some(t) => format!("{} is away until {t}. Please find cover for {}:", slack_safe(&rep.name), count(n, "deal")),
            None => format!("Hello {}, {} {} a next step.", slack_safe(&rep.name), count(n, "deal"), if n == 1 { "needs" } else { "need" }),
        }];
        for (step, title) in [(1, "*First reminder*"), (2, "*Second reminder, your manager sees these next*")] {
            let part: Vec<String> = chosen.iter().filter(|x| x.step == step).map(|x| x.line.clone()).collect();
            if !part.is_empty() { lines.push(title.into()); lines.extend(part); }
        }
        if rest > 0 { lines.push(format!("{} will follow another day.", count(rest, "more deal"))); }
        lines.push("Contact the customer, plan an activity, or add the deal to the Snooze tab with a reason.".into());
        messages.push(json!({ "slackId": if away.is_some() { &rep.manager_slack_id } else { &rep.slack_id }, "text": lines.join("\n") }));
        tasks.extend(chosen.iter().filter(|x| x.quiet && x.step == 1).map(|x| json!({ "dealId": x.deal.id, "ownerId": x.deal.owner_id, "subject": format!("Plan the next step for {}", x.deal.title), "note": x.why.join("; "), "dueDate": clock.today.to_string() })));
    }
    let mut managers: Vec<&String> = vec![];
    for r in &reps { if !managers.contains(&&r.manager_slack_id) { managers.push(&r.manager_slack_id); } }
    for manager in managers {
        let late: Vec<(&Due, &Rep)> = due.iter().filter(|x| x.step == 3).filter_map(|x| x.rep.map(|i| (x, &reps[i]))).filter(|(_, r)| r.manager_slack_id == *manager).collect();
        if late.is_empty() { continue; }
        log.extend(late.iter().map(|(x, _)| record(x)));
        let mut lines = vec![format!("{} had two reminders and still no customer contact.", count(late.len() as i64, "deal"))];
        lines.extend(late.iter().map(|(x, r)| format!("{} ({})", x.line, slack_safe(&r.name))));
        lines.push("Without contact, you will be asked whether to close them.".into());
        messages.push(json!({ "slackId": manager, "text": lines.join("\n") }));
    }

    let orphans: Vec<String> = due.iter().filter(|x| x.rep.is_none()).map(|x| x.deal.id.to_string()).collect();
    if !orphans.is_empty() { notes.push(format!("The owner is not on the Reps tab for deal {}", orphans.join(", "))); }
    if list_cut { notes.push(format!("More than {} open deals. Only the ones updated longest ago were checked", s.page_size)); }
    // One question at a time, for the deal that has been quiet longest.
    let close = due.iter().filter(|x| x.step == 4).filter_map(|x| x.rep.map(|i| (x, &reps[i]))).min_by_key(|(x, _)| (-x.quiet_days, x.deal.id)).map(|(x, r)| json!({
        "dealId": x.deal.id, "ownerId": x.deal.owner_id, "title": x.deal.title, "stageChangedAt": x.deal.stage_changed_at, "managerSlackId": r.manager_slack_id, "repSlackId": r.slack_id,
        "question": format!("Close this deal as lost? {} and you were reminded, and nothing happened.\n{}", slack_safe(&r.name), x.line) }));
    let ops = (!notes.is_empty()).then(|| format!("Deal reminders need attention\n{}", notes.iter().map(|n| format!("- {}", slack_safe(n))).collect::<Vec<_>>().join("\n")));
    Ok(json!({ "messages": messages, "tasks": tasks, "log": log, "close": close, "opsMessage": ops }))
}

// Act

/// Asks after everything else is logged. A live run that stops here asks the same question when it is repeated.
fn close_deal(k: &mut Kit, c: &Value, now: &Value) -> Result<()> {
    let (id, tab, deal, manager, rep) = (text(&c["dealId"]), sheet(k), format!("{API}/deals/{}", c["dealId"]), text(&c["managerSlackId"]), text(&c["repSlackId"]));
    let row = |outcome: &str| [json!({ "loggedAt": now, "dealId": c["dealId"], "kind": "quiet", "step": 4, "ownerId": c["ownerId"], "outcome": outcome })];
    let approved = k.approval("Ask manager", &manager, &text(&c["question"]))?;
    k.sheet_append("Log question", &tab, "Reminders", &COLUMNS, &row("asked"))?;
    if !approved {
        let days = k.setting_json("RULES", json!({ "keepDays": 30 }))?["keepDays"].clone();
        k.sheet_append("Log kept", &tab, "Reminders", &COLUMNS, &row("kept"))?;
        k.slack("Tell the rep it stays", &rep, &format!("Deal {id} stays open. Reminders about it stop for {days} days."))?;
        return Ok(());
    }
    let live = k.fetch("Read deal again", "GET", &deal, Req { auth: AUTH, ..Default::default() })?;
    if live["data"]["status"] != "open" || filled(&live["data"]["stage_change_time"]) != c["stageChangedAt"] {
        k.slack("Say it moved", &manager, &format!("Deal {id} changed while you were deciding, so it was not closed."))?;
        return Ok(());
    }
    k.send("Mark as lost", "PATCH", &deal, Req { body: Some(json!({ "status": "lost", "lost_reason": "No customer contact after three reminders" })), auth: AUTH, ..Default::default() })?;
    k.sheet_append("Log closed", &tab, "Reminders", &COLUMNS, &row("lost"))?;
    k.slack("Tell the rep", &rep, &format!("Deal {id} was closed as lost by your manager after three reminders without customer contact. Reopen it in Pipedrive if that is wrong."))?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let id = sheet(k);
    for m in rows(&out["messages"]) { k.slack("Send reminder", &text(&m["slackId"]), &text(&m["text"]))?; }
    for t in rows(&out["tasks"]) {
        let body = json!({ "subject": t["subject"], "type": "task", "owner_id": t["ownerId"], "deal_id": t["dealId"], "due_date": t["dueDate"], "note": t["note"] });
        k.send("Create task", "POST", &format!("{API}/activities"), Req { body: Some(body), auth: AUTH, ..Default::default() })?;
    }
    k.sheet_append("Log reminders", &id, "Reminders", &COLUMNS, rows(&out["log"]))?;
    if let Some(m) = out["opsMessage"].as_str() { let channel = k.setting("OPS_CHANNEL", "#sales-ops"); k.slack("Tell operations", &channel, m)?; }
    if out["close"].is_object() { close_deal(k, &out["close"], &input["now"])?; }
    Ok(())
}

adesk::automation!(build_input, run, act);
