//! Stripe payouts matched to the bank and booked in QuickBooks. See ../README.md.
use adesk::chrono::{DateTime, Days, NaiveDate};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Deserializer};
use std::collections::{BTreeSet, HashMap, HashSet};

const STRIPE: &str = "https://api.stripe.com/v1";
const STRIPE_AUTH: Option<&str> = Some("bearer:STRIPE_API_KEY");
const QBO_AUTH: Option<&str> = Some("bearer:QUICKBOOKS_ACCESS_TOKEN");
const NO_CENTS: [&str; 15] = ["bif", "clp", "djf", "gnf", "jpy", "kmf", "krw", "mga", "pyg", "rwf", "vnd", "vuv", "xaf", "xof", "xpf"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { #[serde(deserialize_with = "iso")] today: NaiveDate, home_currency: String, payouts: Vec<Payout>, bank_lines: Vec<BankLine>, ledger: Vec<Sale>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payout {
    id: String, amount: i64, currency: String, status: String, #[serde(deserialize_with = "iso")] arrival_date: NaiveDate, reconciliation: String,
    failure_code: Option<String>, trace_id: Option<String>, record: Option<Record>, lines: Vec<Line>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record { state: String, detail: Option<String>, journal_id: Option<String> }

/// One Stripe balance transaction. Amounts are in the smallest unit of the currency.
#[derive(Deserialize)]
struct Line { category: String, amount: i64, fee: i64, net: i64, currency: String, source: Option<String> }

#[derive(Deserialize)]
struct BankLine { id: String, #[serde(deserialize_with = "iso")] date: NaiveDate, amount: f64, currency: String, description: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sale { charge_id: String, amount: i64 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { bank_window_days: i64, wait_days: i64, accounts: Accounts }

#[derive(Deserialize)]
struct Accounts { bank: String, clearing: String, fees: String, refunds: String, disputes: String }

#[derive(Default)]
struct Totals { sales: i64, refunds: i64, disputes: i64, fees: i64, net: i64, unknown: BTreeSet<String> }

enum Verdict<'a> { Wait, Stop(String), Match { bank: &'a BankLine, total: Totals, reasons: Vec<String>, post: bool } }

fn iso<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<NaiveDate, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) }
fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn company(k: &Kit) -> String { format!("https://quickbooks.api.intuit.com/v3/company/{}", k.setting("QUICKBOOKS_COMPANY_ID", "YOUR_COMPANY_ID")) }
fn has_failed(status: &str) -> bool { ["failed", "canceled"].contains(&status) }

// Collect

/// Open means: not booked yet, not refused, or booked and failed afterwards.
fn choose(listed: &[Value], records: &Value) -> Result<Vec<Value>> {
    let mut payouts = vec![];
    for p in listed {
        let record = records.as_array().into_iter().flatten().find(|r| r["payout_id"] == p["id"]);
        let state = record.map_or("", |r| text(&r["state"]));
        if ["rejected", "reversed"].contains(&state) || (state == "posted" && !has_failed(text(&p["status"]))) { continue; }
        let arrival = DateTime::from_timestamp(p["arrival_date"].as_i64().ok_or("payout without arrival_date")?, 0).ok_or("bad arrival_date")?.date_naive().to_string();
        payouts.push(json!({ "id": p["id"], "amount": p["amount"], "currency": p["currency"], "status": p["status"], "arrivalDate": arrival, "reconciliation": p["reconciliation_status"],
            "failureCode": p["failure_code"], "traceId": p["trace_id"]["value"], "record": record.map(|r| json!({ "state": r["state"], "detail": r["detail"], "journalId": r["journal_id"] })) }));
    }
    payouts.sort_by_key(|p| format!("{}{}", text(&p["arrivalDate"]), text(&p["id"])));
    Ok(payouts)
}

/// The entries behind each payout, page by page.
fn contents(k: &mut Kit, payouts: &mut [Value]) -> Result<()> {
    let mut call = 0;
    for p in payouts.iter_mut().filter(|p| p["status"] == "paid" && p["reconciliation"] == "completed") {
        let (mut lines, mut after) = (vec![], String::new());
        loop {
            let mut query = vec![("payout", text(&p["id"])), ("limit", "100")];
            if !after.is_empty() { query.push(("starting_after", &after)); }
            let page = k.fetch("Fetch payout contents", "GET", &format!("{STRIPE}/balance_transactions"), Req { query: &query, auth: STRIPE_AUTH, item: Some(call), ..Default::default() })?;
            call += 1;
            let rows = list(&page["data"], "balance transactions")?;
            lines.extend(rows.iter().filter(|t| t["type"] != "payout")
                .map(|t| json!({ "category": t["reporting_category"], "amount": t["amount"], "fee": t["fee"], "net": t["net"], "currency": t["currency"], "source": t["source"] })));
            if page["has_more"] != true { break; }
            after = rows.last().map_or("", |t| text(&t["id"])).to_string();
        }
        p["lines"] = lines.into();
    }
    Ok(())
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, lookback) = (k.now(), k.setting_json("LOOKBACK_DAYS", json!(21))?.as_u64().ok_or("LOOKBACK_DAYS must be a number")?);
    let today: NaiveDate = now.get(..10).ok_or("no date")?.parse()?;
    let since = (today - Days::new(lookback)).and_hms_opt(0, 0, 0).ok_or("bad date")?.and_utc().timestamp().to_string();
    let listed = k.fetch("List recent payouts", "GET", &format!("{STRIPE}/payouts"), Req { query: &[("arrival_date[gte]", &since), ("limit", "100")], auth: STRIPE_AUTH, ..Default::default() })?;
    let records = k.sql_rows("Read earlier results", "SELECT payout_id, state, detail, journal_id FROM payout_checks", &[])?;
    let mut payouts = choose(list(&listed["data"], "payouts")?, &records)?;
    if payouts.is_empty() {
        k.sql_write("Log quiet day", "INSERT INTO payout_runs (ran_at, posted, asked, stopped, waiting) VALUES ($1::timestamptz, 0, 0, 0, 0) RETURNING id", &[json!(now)])?;
        k.stop("No open payouts");
    }
    for p in &mut payouts { p["lines"] = json!([]); }

    let bank = k.sql_rows("Read bank lines", "SELECT id, booked_on::text AS date, amount::float8 AS amount, lower(currency) AS currency, description FROM bank_lines WHERE booked_on >= $1::date AND id NOT IN (SELECT bank_line_id FROM payout_checks WHERE bank_line_id IS NOT NULL)", &[json!((today - Days::new(lookback + 1)).to_string())])?;
    contents(k, &mut payouts)?;
    let mut ledger = vec![];
    if payouts.iter().any(|p| p["status"] == "paid" && p["reconciliation"] == "completed") {
        let charges: Vec<&Value> = payouts.iter().flat_map(|p| p["lines"].as_array().into_iter().flatten()).filter(|t| t["category"] == "charge").map(|t| &t["source"]).collect();
        let rows = k.sql_rows("Read sales ledger", "SELECT charge_id, amount_minor::int AS amount FROM sales_ledger WHERE charge_id IN (SELECT jsonb_array_elements_text($1::jsonb))", &[json!(charges)])?;
        ledger = list(&rows, "sales ledger")?.iter().filter(|s| s["charge_id"].is_string()).map(|s| json!({ "chargeId": s["charge_id"], "amount": s["amount"] })).collect();
    }
    let bank: Vec<&Value> = list(&bank, "bank lines")?.iter().filter(|b| b["id"].is_string()).collect();
    Ok(json!({ "now": now, "today": today.to_string(), "homeCurrency": k.setting("HOME_CURRENCY", "usd"), "payouts": payouts, "bankLines": bank, "ledger": ledger,
        "settings": { "bankWindowDays": k.setting_json("BANK_WINDOW_DAYS", json!(5))?, "waitDays": k.setting_json("WAIT_DAYS", json!(3))?,
            "accounts": k.setting_json("ACCOUNTS", json!({ "bank": "35", "clearing": "92", "fees": "93", "refunds": "94", "disputes": "95" }))? } }))
}

// Decide

fn decimals(currency: &str) -> u32 { if NO_CENTS.contains(&currency) { 0 } else { 2 } }

/// 123456 in usd becomes USD 1,234.56.
fn show(minor: i64, currency: &str) -> String {
    let (places, unit) = (decimals(currency), 10u64.pow(decimals(currency)));
    let digits = (minor.unsigned_abs() / unit).to_string();
    let whole: String = digits.char_indices().map(|(i, c)| if i > 0 && (digits.len() - i) % 3 == 0 { format!(",{c}") } else { c.to_string() }).collect();
    let cents = if places == 0 { String::new() } else { format!(".{:02}", minor.unsigned_abs() % unit) };
    format!("{} {}{whole}{cents}", currency.to_uppercase(), if minor < 0 { "-" } else { "" })
}

/// Gross amounts per bucket. Fees taken from single payments and fees billed on their own go together.
fn add_up(lines: &[Line]) -> Totals {
    let mut t = Totals::default();
    for l in lines {
        t.net += l.net;
        t.fees += l.fee;
        match l.category.as_str() {
            "charge" => t.sales += l.amount,
            "refund" | "partial_capture_reversal" | "refund_failure" => t.refunds += l.amount,
            "dispute" | "dispute_reversal" => t.disputes += l.amount,
            "fee" => t.fees -= l.amount,
            other => { t.unknown.insert(other.into()); }
        }
    }
    t
}

/// The bank line, and whether it names Stripe or carries the payout's trace number.
fn find_in_bank<'a>(p: &Payout, lines: &'a [BankLine], used: &HashSet<&str>, window: i64) -> (Option<&'a BankLine>, bool) {
    let factor = 10f64.powi(decimals(&p.currency) as i32);
    let mut fits: Vec<&BankLine> = lines.iter().filter(|b| !used.contains(b.id.as_str()) && b.currency == p.currency && round(b.amount * factor, 0) as i64 == p.amount && (-1..=window).contains(&(b.date - p.arrival_date).num_days())).collect();
    fits.sort_by_key(|b| (b.date, &b.id));
    let traced = fits.iter().find(|b| p.trace_id.as_ref().is_some_and(|t| !t.is_empty() && b.description.contains(t.as_str())));
    let sure = traced.or_else(|| fits.iter().find(|b| b.description.to_lowercase().contains("stripe")));
    (sure.or(fits.first()).copied(), sure.is_some())
}

fn ledger_reasons(p: &Payout, ledger: &[Sale]) -> Vec<String> {
    let booked: HashMap<&str, i64> = ledger.iter().map(|s| (s.charge_id.as_str(), s.amount)).collect();
    let (mut missing, mut wrong, mut worth) = (vec![], vec![], 0);
    for l in p.lines.iter().filter(|l| l.category == "charge") {
        let source = l.source.as_deref().unwrap_or("");
        match booked.get(source) {
            None => { missing.push(source); worth += l.amount; }
            Some(amount) if *amount != l.amount => wrong.push(source),
            _ => {}
        }
    }
    let names = |rows: &[&str]| rows[..rows.len().min(5)].join(", ");
    let mut reasons = vec![];
    if !missing.is_empty() { reasons.push(format!("{} payment(s) worth {} are not in the sales ledger: {}", missing.len(), show(worth, &p.currency), names(&missing))); }
    if !wrong.is_empty() { reasons.push(format!("{} payment(s) have another amount in the sales ledger: {}", wrong.len(), names(&wrong))); }
    reasons
}

fn judge<'a>(p: &Payout, input: &'a Input, used: &mut HashSet<&'a str>) -> Verdict<'a> {
    let (cfg, cur, state) = (&input.settings, p.currency.as_str(), p.record.as_ref().map_or("", |r| r.state.as_str()));
    let age = (input.today - p.arrival_date).num_days();
    let stop = |s: &str| Verdict::Stop(s.into());
    if has_failed(&p.status) {
        let why = p.failure_code.as_ref().filter(|c| !c.is_empty()).map(|c| format!(" ({c})")).unwrap_or_default();
        let journal = p.record.as_ref().and_then(|r| r.journal_id.as_deref()).unwrap_or("");
        return Verdict::Stop(if state == "posted" { format!("{}{why} after it was booked. Reverse journal {journal}", p.status) } else { format!("{}{why}. The money is back in the Stripe balance", p.status) });
    }
    if p.status != "paid" { return Verdict::Wait; }
    if p.reconciliation == "not_applicable" { return stop("is a manual or instant payout. Stripe cannot list its payments, so match it by hand"); }
    if p.reconciliation != "completed" { return if age > cfg.wait_days { stop("still has no list of payments from Stripe") } else { Verdict::Wait }; }

    let total = add_up(&p.lines);
    if p.lines.iter().any(|l| l.currency != cur) { return stop("mixes currencies"); }
    if total.net != p.amount { return Verdict::Stop(format!("does not add up. Its payments come to {}, the payout is {}", show(total.net, cur), show(p.amount, cur))); }
    if !total.unknown.is_empty() { return Verdict::Stop(format!("has entries this flow does not book: {}", total.unknown.iter().map(String::as_str).collect::<Vec<_>>().join(", "))); }
    if cur != input.home_currency { return Verdict::Stop(format!("is in {}, not in the home currency", cur.to_uppercase())); }
    let (bank, sure) = find_in_bank(p, &input.bank_lines, used, cfg.bank_window_days);
    let Some(bank) = bank else { return if age > cfg.bank_window_days { Verdict::Stop(format!("of {} is not on the bank statement", show(p.amount, cur))) } else { Verdict::Wait } };
    let mut reasons = if sure { vec![] } else { vec![format!("the bank line \"{}\" does not name Stripe", bank.description)] };
    reasons.extend(ledger_reasons(p, &input.ledger));
    used.insert(&bank.id);
    Verdict::Match { bank, total, post: reasons.is_empty() || state == "approved", reasons }
}

/// Debits are positive. The payout clears gross sales out of the Stripe clearing account.
fn journal(p: &Payout, bank: &BankLine, t: &Totals, a: &Accounts) -> Value {
    let sides = [("Payout received", &a.bank, p.amount), ("Stripe fees", &a.fees, t.fees), ("Refunds", &a.refunds, -t.refunds), ("Disputes", &a.disputes, -t.disputes), ("Gross sales", &a.clearing, -t.sales)];
    let unit = 10f64.powi(decimals(&p.currency) as i32);
    let lines: Vec<Value> = sides.iter().filter(|s| s.2 != 0).map(|(name, account, minor)| json!({ "Description": name, "Amount": minor.abs() as f64 / unit, "DetailType": "JournalEntryLineDetail",
        "JournalEntryLineDetail": { "PostingType": if *minor > 0 { "Debit" } else { "Credit" }, "AccountRef": { "value": account } } })).collect();
    json!({ "DocNumber": format!("ST-{}", &p.id[p.id.len().saturating_sub(17)..]), "TxnDate": bank.date.to_string(), "PrivateNote": format!("Stripe payout {}, bank line {}", p.id, bank.id), "Line": lines })
}

fn run(data: Value) -> Result<Value> {
    let input: Input = serde_json::from_value(data)?;
    let (mut post, mut ask, mut stop, mut wait, mut known) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut booked, mut asked, mut stops, mut used) = (vec![], vec![], vec![], HashSet::new());
    for p in &input.payouts {
        // The same finding is reported once. It comes back when it changes.
        let seen = |detail: &str| p.record.as_ref().is_some_and(|r| r.detail.as_deref() == Some(detail) && ["asked", "flagged"].contains(&r.state.as_str()));
        match judge(p, &input, &mut used) {
            Verdict::Wait => wait.push(&p.id),
            Verdict::Stop(detail) if seen(&detail) => known.push(&p.id),
            Verdict::Stop(detail) => {
                stops.push(format!("- {} {detail}.", p.id));
                stop.push(json!({ "payoutId": p.id, "detail": detail }));
            }
            Verdict::Match { reasons, post: false, .. } if seen(&reasons.join("; ")) => known.push(&p.id),
            Verdict::Match { bank, total: t, reasons, post: ready } => {
                let money = |minor| show(minor, &p.currency);
                let line = format!("- {}: {} on {}. Sales {}, refunds {}, disputes {}, fees {}", p.id, money(p.amount), bank.date, money(t.sales), money(t.refunds), money(t.disputes), money(t.fees));
                if ready {
                    post.push(json!({ "payoutId": p.id, "bankLineId": bank.id, "journal": journal(p, bank, &t, &input.settings.accounts) }));
                    booked.push(line + if reasons.is_empty() { "" } else { " (approved by a person)" });
                } else {
                    let detail = reasons.join("; ");
                    asked.push(format!("{line}\n  Problem: {detail}"));
                    ask.push(json!({ "payoutId": p.id, "detail": detail }));
                }
            }
        }
    }
    Ok(json!({ "post": post, "ask": ask, "stop": stop, "wait": wait, "known": known,
        "postText": format!("Stripe payouts booked in QuickBooks:\n{}", booked.join("\n")),
        "askText": format!("These payouts add up, but the books do not agree with them:\n{}\n\nBook them anyway? The clearing account will keep the difference.", asked.join("\n")),
        "stopText": format!("Stripe payouts that need a person:\n{}", stops.join("\n")) }))
}

// Act

fn book(k: &mut Kit, out: &Value, channel: &str) -> Result<()> {
    let mut rows = vec![];
    for (i, p) in list(&out["post"], "post")?.iter().enumerate() {
        // A crash after booking must not book twice.
        let query = format!("select Id, DocNumber from JournalEntry where DocNumber = '{}'", text(&p["journal"]["DocNumber"]));
        let (search, create) = (company(k) + "/query", company(k) + "/journalentry");
        let found = k.fetch("Look for the journal", "GET", &search, Req { query: &[("query", &query)], auth: QBO_AUTH, item: Some(i), ..Default::default() })?;
        let mut id = found["QueryResponse"]["JournalEntry"][0]["Id"].clone();
        if id.is_null() {
            let made = k.send("Create journal", "POST", &create, Req { body: Some(p["journal"].clone()), auth: QBO_AUTH, ..Default::default() })?;
            let made = if made.is_array() { made } else { json!([made]) };
            id = made.as_array().into_iter().flatten().map(|m| &m["JournalEntry"]).find(|j| j["DocNumber"] == p["journal"]["DocNumber"]).map_or(Value::Null, |j| j["Id"].clone());
        }
        rows.push(json!({ "payoutId": p["payoutId"], "bankLineId": p["bankLineId"], "journalId": id }));
    }
    k.sql_write("Remember booked payouts", r#"INSERT INTO payout_checks (payout_id, state, bank_line_id, journal_id, updated_at)
        SELECT "payoutId", 'posted', "bankLineId", "journalId", now() FROM jsonb_to_recordset($1::jsonb) AS r("payoutId" text, "bankLineId" text, "journalId" text)
        ON CONFLICT (payout_id) DO UPDATE SET state = 'posted', bank_line_id = EXCLUDED.bank_line_id, journal_id = EXCLUDED.journal_id, updated_at = now() RETURNING payout_id"#, &[json!(rows)])?;
    k.slack("Tell finance", channel, text(&out["postText"]))?;
    Ok(())
}

fn hand_over(k: &mut Kit, out: &Value, channel: &str) -> Result<()> {
    k.sql_write("Record findings", r#"INSERT INTO payout_checks (payout_id, state, detail, updated_at)
        SELECT "payoutId", 'flagged', detail, now() FROM jsonb_to_recordset($1::jsonb) AS r("payoutId" text, detail text)
        ON CONFLICT (payout_id) DO UPDATE SET state = CASE WHEN payout_checks.state = 'posted' THEN 'reversed' ELSE 'flagged' END, detail = EXCLUDED.detail, updated_at = now() RETURNING payout_id"#, &[out["stop"].clone()])?;
    k.slack("Warn finance", channel, &format!(":warning: {}", text(&out["stopText"])))?;
    let ids: Vec<&str> = list(&out["stop"], "stop")?.iter().map(|s| text(&s["payoutId"])).collect();
    let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
        "summary": format!("Stripe payout to check: {}", ids.join(", ")), "description": out["stopText"] } });
    k.send("Open payout issue", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn ask_accountant(k: &mut Kit, out: &Value, channel: &str) -> Result<()> {
    // A live run stops at the question, so it is recorded together with the answer. n8n records it first and then waits.
    let yes = k.approval("Ask the accountant", channel, text(&out["askText"]))?;
    k.sql_write("Record questions", r#"INSERT INTO payout_checks (payout_id, state, detail, updated_at)
        SELECT "payoutId", 'asked', detail, now() FROM jsonb_to_recordset($1::jsonb) AS r("payoutId" text, detail text)
        ON CONFLICT (payout_id) DO UPDATE SET state = 'asked', detail = EXCLUDED.detail, updated_at = now() RETURNING payout_id"#, &[out["ask"].clone()])?;
    k.sql_write("Save the answer", "UPDATE payout_checks SET state = $2, updated_at = now() WHERE state = 'asked' AND payout_id IN (SELECT jsonb_array_elements($1::jsonb) ->> 'payoutId') RETURNING payout_id",
        &[out["ask"].clone(), json!(if yes { "approved" } else { "rejected" })])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#finance");
    let count = |key: &str| out[key].as_array().map_or(0, Vec::len);
    k.sql_write("Log this run", "INSERT INTO payout_runs (ran_at, posted, asked, stopped, waiting) VALUES ($1::timestamptz, $2, $3, $4, $5) RETURNING id",
        &[input["now"].clone(), json!(count("post")), json!(count("ask")), json!(count("stop")), json!(count("wait"))])?;
    if count("post") > 0 { book(k, out, &channel)?; }
    if count("stop") > 0 { hand_over(k, out, &channel)?; }
    if count("ask") > 0 { ask_accountant(k, out, &channel)?; } // last, because the live run stops here until somebody answers
    Ok(())
}

adesk::automation!(build_input, run, act);
