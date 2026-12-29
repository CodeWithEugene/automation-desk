//! Exchange rates into QuickBooks for every calendar day. See ../README.md.
use adesk::chrono::{Datelike, Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

const QBO_AUTH: Option<&str> = Some("bearer:QUICKBOOKS_ACCESS_TOKEN");
const CLOSING_COLUMNS: [&str; 5] = ["asOf", "currency", "rate", "publishedOn", "provider"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { #[serde(deserialize_with = "iso")] today: NaiveDate, home_currency: String, currencies: Vec<Currency>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Currency {
    code: String, provider: String, max_move_pct: f64, peg_rate: Option<f64>, #[serde(deserialize_with = "iso")] from: NaiveDate, last_rate: Option<f64>,
    answer: Option<Answer>, published: Vec<Published>, second_rate: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer { #[serde(deserialize_with = "iso")] published_on: NaiveDate, decision: String }

#[derive(Deserialize)]
struct Published { #[serde(deserialize_with = "iso")] date: NaiveDate, rate: f64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { lookback_days: i64, max_age_days: i64, max_source_gap_pct: f64, max_peg_drift_pct: f64 }

fn iso<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<NaiveDate, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) }

struct Row { as_of: NaiveDate, rate: f64, published_on: NaiveDate, month_end: bool }

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn number(v: &Value) -> Option<f64> { v.as_f64().or_else(|| v.as_str()?.parse().ok()) }
fn day(s: &str) -> Result<NaiveDate> { Ok(NaiveDate::parse_from_str(s, "%Y-%m-%d")?) }
fn pct(n: f64) -> String { format!("{:.1}%", round(n, 1)) }
fn company(k: &Kit) -> String { format!("https://quickbooks.api.intuit.com/v3/company/{}", k.setting("QUICKBOOKS_COMPANY_ID", "YOUR_COMPANY_ID")) }
fn sheet(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

// Collect

/// Only the bank named in the policy, under the date that bank gave. A date can appear again on later rows.
fn published_rates(rows: &[Value], code: &Value, provider: &Value) -> Vec<Value> {
    let mut by_date = BTreeMap::new();
    for r in rows.iter().filter(|r| r["quote"] == *code) {
        for p in r["providers"].as_array().into_iter().flatten().filter(|p| p["key"] == *provider) { by_date.insert(text(&p["date"]), &p["rate"]); }
    }
    by_date.into_iter().map(|(date, rate)| json!({ "date": date, "rate": rate })).collect()
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let today = day(now.get(..10).ok_or("no date")?)?;
    let (lookback, backfill) = (k.setting_json("LOOKBACK_DAYS", json!(10))?.as_u64().unwrap_or(10), k.setting_json("BACKFILL_DAYS", json!(31))?.as_u64().unwrap_or(31));

    // One window per currency: from the day after the last synced rate, but never inside closed books.
    let id = sheet(k);
    let policy = k.sheet_rows("Read currency policy", &id, "Currencies")?;
    let url = company(k) + "/preferences";
    let prefs = k.fetch("Read QuickBooks preferences", "GET", &url, Req { auth: QBO_AUTH, ..Default::default() })?["Preferences"].take();
    let synced = k.sql_rows("Read last synced rates", "SELECT DISTINCT ON (currency) currency, as_of::text AS as_of, rate::float8 AS rate FROM fx_rates ORDER BY currency, as_of DESC", &[])?;
    let answers = k.sql_rows("Read earlier answers", "SELECT DISTINCT ON (currency) currency, published_on::text AS published_on, decision FROM fx_reviews ORDER BY currency, published_on DESC", &[])?;
    let home = text(&prefs["CurrencyPrefs"]["HomeCurrency"]["value"]).to_string();
    let closed = prefs["AccountingInfoPrefs"]["BookCloseDate"].as_str().map(day).transpose()?;
    let mut currencies = vec![];
    for c in list(&policy, "Currencies")?.iter().filter(|c| c["code"] != "" && c["code"] != *home) {
        let find = |rows: &Value| rows.as_array().into_iter().flatten().find(|r| r["currency"] == c["code"]).cloned();
        let (last, answer) = (find(&synced), find(&answers));
        let mut from = match &last { Some(l) => day(text(&l["as_of"]))? + Days::new(1), None => today };
        if let Some(closed) = closed { from = from.max(closed + Days::new(1)); }
        from = from.max(today - Days::new(backfill));
        if from > today { continue; }
        currencies.push(json!({ "code": c["code"], "provider": c["provider"], "maxMovePct": number(&c["maxMovePct"]), "pegRate": number(&c["pegRate"]), "from": from.to_string(),
            "lastRate": last.map(|l| l["rate"].clone()), "answer": answer.map(|a| json!({ "publishedOn": a["published_on"], "decision": a["decision"] })) }));
    }
    let reason = if prefs["CurrencyPrefs"]["MultiCurrencyEnabled"] != true { "Multicurrency is off in QuickBooks" } else if currencies.is_empty() { "Every currency is up to date" } else { "" };
    if !reason.is_empty() {
        k.sql_write("Log idle run", "INSERT INTO fx_runs (ran_at, written, note) VALUES ($1::timestamptz, 0, $2) RETURNING id", &[json!(now), json!(reason)])?;
        k.stop(reason);
    }

    let codes = currencies.iter().map(|c| text(&c["code"])).collect::<Vec<_>>().join(",");
    let mut providers: Vec<&str> = vec![];
    for c in &currencies { if !providers.contains(&text(&c["provider"])) { providers.push(text(&c["provider"])); } }
    let (providers, start, end) = (providers.join(","), (today - Days::new(lookback + backfill)).to_string(), today.to_string());
    let query = [("base", &*home), ("quotes", &*codes), ("providers", &*providers), ("expand", "providers"), ("from", &*start), ("to", &*end)];
    let rows = k.fetch("Fetch central bank rates", "GET", "https://api.frankfurter.dev/v2/rates", Req { query: &query, ..Default::default() })?;
    let second = k.fetch("Fetch second source", "GET", &format!("https://open.er-api.com/v6/latest/{home}"), Req { soft: true, ..Default::default() })?;
    for c in &mut currencies {
        c["published"] = published_rates(list(&rows, "rates")?, &c["code"], &c["provider"]).into();
        c["secondRate"] = if second["result"] == "success" { second["rates"][text(&c["code"])].clone() } else { Value::Null };
    }
    Ok(json!({ "now": now, "today": end, "homeCurrency": home, "currencies": currencies, "settings": {
        "lookbackDays": lookback, "maxAgeDays": k.setting_json("MAX_AGE_DAYS", json!(4))?, "maxSourceGapPct": k.setting_json("MAX_SOURCE_GAP_PCT", json!(1))?, "maxPegDriftPct": k.setting_json("MAX_PEG_DRIFT_PCT", json!(0.5))? } }))
}

// Decide

/// Rows, doubts and the publication date, or the problem that makes the currency unusable.
/// QuickBooks wants home currency per 1 foreign unit, so the published quote is inverted.
fn inspect(c: &Currency, today: NaiveDate, cfg: &Settings) -> std::result::Result<(Vec<Row>, Vec<String>, NaiveDate), String> {
    let mut published: Vec<&Published> = c.published.iter().filter(|p| p.rate > 0.0 && p.date <= today).collect();
    published.sort_by_key(|p| p.date);
    let latest = published.last().ok_or_else(|| format!("{} has no rate in the last {} days", c.provider, cfg.lookback_days))?;
    let mut rows: Vec<Row> = vec![];
    for day in c.from.iter_days().take_while(|d| *d <= today) {
        let p = published.iter().rfind(|p| p.date <= day).ok_or_else(|| format!("{} has no rate on or before {day}", c.provider))?;
        let age = (day - p.date).num_days();
        if age > cfg.max_age_days { return Err(format!("the last {} rate is from {}, {age} days before {day} (limit {})", c.provider, p.date, cfg.max_age_days)); }
        rows.push(Row { as_of: day, rate: round(1.0 / p.rate, 8), published_on: p.date, month_end: (day + Days::new(1)).day() == 1 });
    }

    let (mut reasons, mut before) = (vec![], c.last_rate.filter(|r| *r != 0.0));
    for r in &rows {
        if let Some(b) = before {
            // Near 1 a flipped quote cannot be told from a normal one, so only the movement limit applies there.
            if (r.rate * b - 1.0).abs() < 0.05 && (r.rate / b - 1.0).abs() > 0.25 { return Err(format!("the rate for {} looks inverted ({:.8} after {b:.8})", r.as_of, r.rate)); }
            let change = (r.rate / b - 1.0).abs() * 100.0;
            if round(change, 1) > c.max_move_pct { reasons.push(format!("moved {} on {} (limit {})", pct(change), r.as_of, pct(c.max_move_pct))); }
        }
        before = Some(r.rate);
    }
    if let Some(peg) = c.peg_rate.filter(|p| *p != 0.0) {
        let drift = (latest.rate / peg - 1.0).abs() * 100.0;
        if round(drift, 1) > cfg.max_peg_drift_pct { reasons.push(format!("is {} away from its peg of {peg} (limit {})", pct(drift), pct(cfg.max_peg_drift_pct))); }
    }
    match c.second_rate.filter(|r| *r != 0.0) {
        None => reasons.push("has no second source to compare with".into()),
        Some(second) => {
            let gap = (latest.rate / second - 1.0).abs() * 100.0;
            if round(gap, 1) > cfg.max_source_gap_pct { reasons.push(format!("differs {} from the second source (limit {})", pct(gap), pct(cfg.max_source_gap_pct))); }
        }
    }
    Ok((rows, reasons, latest.date))
}

fn run(data: Value) -> Result<Value> {
    let Input { today, home_currency: home, currencies, settings } = serde_json::from_value(data)?;
    let (mut ready, mut review, mut blocked, mut waiting) = (vec![], vec![], vec![], vec![]);
    let (mut lines, mut held, mut bad) = (vec![], vec![], vec![]);
    for c in &currencies {
        let (rows, reasons, published_on) = match inspect(c, today, &settings) {
            Ok(r) => r,
            Err(problem) => {
                bad.push(format!("- {}: {problem}", c.code));
                blocked.push(json!({ "currency": c.code, "problem": problem }));
                continue;
            }
        };
        let last = rows.last().ok_or("no days to fill")?;
        let answer = c.answer.as_ref().filter(|a| a.published_on == published_on).map(|a| a.decision.as_str());
        if !reasons.is_empty() && answer != Some("approved") {
            if answer.is_some() { waiting.push(&c.code); continue; } // asked already, or refused: wait for a new publication
            let reasons = reasons.join("; ");
            held.push(format!("- {} at {:.8} {home}, published {published_on}: {reasons}", c.code, last.rate));
            review.push(json!({ "currency": c.code, "publishedOn": published_on.to_string(), "rate": last.rate, "reasons": reasons }));
            continue;
        }
        lines.push(format!("{}: {:.8} {home}, {} day(s) to {}, {} rate of {}{}", c.code, last.rate, rows.len(), last.as_of, c.provider, last.published_on, if reasons.is_empty() { "" } else { " (approved by a person)" }));
        ready.extend(rows.iter().map(|r| json!({ "asOf": r.as_of.to_string(), "currency": c.code, "rate": r.rate, "publishedOn": r.published_on.to_string(), "provider": c.provider, "monthEnd": r.month_end })));
    }
    let closing: Vec<&Value> = ready.iter().filter(|r| r["monthEnd"] == true).collect();
    Ok(json!({ "ready": ready, "review": review, "blocked": blocked, "waiting": waiting, "closing": closing,
        "readyText": format!("Exchange rates sent to QuickBooks ({home} per 1 unit)\n{}", lines.join("\n")),
        "reviewText": format!("These exchange rates are held:\n{}\n\nUse them in QuickBooks?", held.join("\n")),
        "blockedText": format!("Exchange rates that could not be used:\n{}\nQuickBooks keeps its own rate for these days until this is fixed.", bad.join("\n")) }))
}

// Act

fn write_rates(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (ready, url) = (list(&out["ready"], "ready")?, company(k) + "/exchangerate");
    for (i, r) in ready.iter().enumerate() {
        // QuickBooks refuses an update without the current SyncToken.
        let query = [("sourcecurrencycode", text(&r["currency"])), ("asofdate", text(&r["asOf"]))];
        let current = k.fetch("Read QuickBooks rate", "GET", &url, Req { query: &query, auth: QBO_AUTH, item: Some(i), ..Default::default() })?["ExchangeRate"].take();
        let gap = current["Rate"].as_f64().ok_or("QuickBooks gave no rate")? - r["rate"].as_f64().unwrap_or(0.0);
        if current["AsOfDate"] == r["asOf"] && gap.abs() < 1e-8 { continue; }
        let body = json!({ "SyncToken": current["SyncToken"], "AsOfDate": r["asOf"], "SourceCurrencyCode": r["currency"], "TargetCurrencyCode": input["homeCurrency"], "Rate": r["rate"] });
        k.send("Update QuickBooks rate", "POST", &url, Req { body: Some(body), auth: QBO_AUTH, ..Default::default() })?;
    }
    // Written last. After a crash the same days are done again.
    k.sql_write("Remember synced rates", r#"INSERT INTO fx_rates (currency, as_of, rate, published_on, provider)
        SELECT currency, "asOf", rate, "publishedOn", provider FROM jsonb_to_recordset($1::jsonb) AS r(currency text, "asOf" date, rate numeric, "publishedOn" date, provider text)
        ON CONFLICT (currency, as_of) DO UPDATE SET rate = EXCLUDED.rate, published_on = EXCLUDED.published_on, provider = EXCLUDED.provider
        RETURNING currency"#, &[out["ready"].clone()])?;
    let (channel, id) = (k.setting("FINANCE_CHANNEL", "#finance"), sheet(k));
    k.slack("Tell finance", &channel, text(&out["readyText"]))?;
    k.sql_write("Log this run", "INSERT INTO fx_runs (ran_at, written, note) VALUES ($1::timestamptz, $2, $3) RETURNING id", &[input["now"].clone(), json!(ready.len()), json!("Rates written")])?;
    k.sheet_append("Append closing rates", &id, "Closing rates", &CLOSING_COLUMNS, list(&out["closing"], "closing")?)?;
    Ok(())
}

/// One warning per currency and day, however often the job runs.
fn raise_problems(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let claimed = k.sql_write("Claim new problems", r#"INSERT INTO fx_problems (currency, day, problem)
        SELECT currency, $2::date, problem FROM jsonb_to_recordset($1::jsonb) AS r(currency text, problem text)
        ON CONFLICT (currency, day) DO NOTHING RETURNING currency"#, &[out["blocked"].clone(), input["today"].clone()])?;
    let fresh: Vec<&str> = claimed.as_array().into_iter().flatten().filter_map(|r| r["currency"].as_str()).collect();
    if fresh.is_empty() { return Ok(()); }
    let channel = k.setting("FINANCE_CHANNEL", "#finance");
    k.slack("Warn finance", &channel, &format!(":warning: {}", text(&out["blockedText"])))?;
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
        "summary": format!("Exchange rate missing or wrong: {}", fresh.join(", ")), "description": out["blockedText"] } });
    k.send("Open rate issue", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn ask(k: &mut Kit, out: &Value) -> Result<()> {
    // A live run stops at the question, so it is recorded together with the answer. n8n records it first and then waits.
    let channel = k.setting("FINANCE_CHANNEL", "#finance");
    let yes = k.approval("Ask the controller", &channel, text(&out["reviewText"]))?;
    k.sql_write("Record the question", r#"INSERT INTO fx_reviews (currency, published_on, rate, reasons, decision)
        SELECT currency, "publishedOn", rate, reasons, 'asked' FROM jsonb_to_recordset($1::jsonb) AS r(currency text, "publishedOn" date, rate numeric, reasons text)
        ON CONFLICT (currency, published_on) DO NOTHING RETURNING currency"#, &[out["review"].clone()])?;
    k.sql_write("Save the answer", r#"UPDATE fx_reviews f SET decision = $2, decided_at = now()
        FROM jsonb_to_recordset($1::jsonb) AS r(currency text, "publishedOn" date)
        WHERE f.currency = r.currency AND f.published_on = r."publishedOn" RETURNING f.currency"#, &[out["review"].clone(), json!(if yes { "approved" } else { "rejected" })])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let any = |key: &str| out[key].as_array().is_some_and(|l| !l.is_empty());
    if any("ready") { write_rates(k, input, out)?; }
    if any("blocked") { raise_problems(k, input, out)?; }
    if any("review") { ask(k, out)?; } // last, because the live run stops here until somebody answers
    Ok(())
}

adesk::automation!(build_input, run, act);
