//! Work out sales commission on cash received, and send statements once finance agrees. See ../README.md.
use adesk::chrono::{DateTime, Datelike, Days, Months, NaiveDate};
use adesk::{json, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

const STRIPE: &str = "https://api.stripe.com/v1";
const AUTH: Option<&str> = Some("bearer:STRIPE_API_KEY");
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const SAVED_SQL: &str = r#"SELECT entry_id FROM commission_ledger WHERE kind = 'statement' AND period = $1::text LIMIT 1"#;
const LEDGER_SQL: &str = r#"SELECT entry_id AS "entryId", kind, rep_id AS "repId", deal_id AS "dealId", amount::int AS amount, basis::int AS basis, to_char(on_date, 'YYYY-MM-DD') AS "on", details
FROM commission_ledger
WHERE deal_id IN (SELECT jsonb_array_elements_text($1::jsonb)) OR (kind = 'rate' AND on_date >= $2::date) OR (kind = 'statement' AND on_date >= $2::date - 365)
ORDER BY on_date, entry_id"#;
const SAVE_SQL: &str = r#"INSERT INTO commission_ledger (entry_id, kind, period, rep_id, deal_id, amount, basis, on_date, details)
SELECT "entryId", kind, period, "repId", "dealId", amount, basis, "on", details
FROM jsonb_to_recordset($1::jsonb) AS r("entryId" text, kind text, period text, "repId" text, "dealId" text, amount bigint, basis bigint, "on" date, details jsonb)
ON CONFLICT (entry_id) DO NOTHING RETURNING entry_id"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { period: String, from: String, quarter_start: String, plans: Vec<PlanRow>, deals: Vec<Deal>, ledger: Vec<Entry>, events: Vec<Event>, rules: Rules }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanRow { rep_id: String, name: String, email: String, quota: f64, tiers: String }

/// Quota in cents. Each tier is (percent of quota where it starts, rate in percent).
struct Plan<'a> { name: &'a str, email: &'a str, quota: f64, tiers: Vec<(f64, f64)> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Deal { id: String, name: String, amount: f64, currency: String, closed_on: String, owner_id: Option<String>, split: String }

/// `amount` is commission. `basis` is the credit, the cash or the earnings behind it. All in cents.
#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Entry { entry_id: String, kind: String, rep_id: String, deal_id: Option<String>, amount: i64, basis: i64, on: String, details: Details }

#[derive(Deserialize, Serialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
struct Details {
    #[serde(skip_serializing_if = "Option::is_none")] name: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] contract: Option<i64>, #[serde(skip_serializing_if = "Option::is_none")] closed_on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] carried_in: Option<i64>, #[serde(skip_serializing_if = "Option::is_none")] carried_out: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event { id: String, kind: String, deal_id: Option<String>, on: String, cash: i64, currency: String, number: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules { currency: String, clawback_days: i64, unusual_factor: f64 }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Statement { entry_id: String, rep_id: String, name: String, email: String, earned: i64, carried_in: i64, payable: i64, carried_out: i64, attainment: i64, unusual: bool, subject: String, text: String }

fn text<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap_or_default() }
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>> { v[key].as_array().ok_or_else(|| format!("{key} is not a list").into()) }
fn word(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }) }
fn filled(v: &Value) -> Option<&str> { v.as_str().filter(|s| !s.is_empty()) }
fn cents(v: &Value) -> i64 { v.as_i64().unwrap_or(0) }
fn number_or_zero(v: &Value) -> Result<f64> { let w = word(v); Ok(if w.is_empty() { 0.0 } else { w.parse()? }) }
fn stamp(d: NaiveDate) -> i64 { d.signed_duration_since(NaiveDate::default()).num_days() * 86_400 }
fn day_at(seconds: &Value) -> Result<String> { Ok(DateTime::from_timestamp(cents(seconds), 0).ok_or("bad time")?.date_naive().to_string()) }
fn days_between(a: &str, b: &str) -> Result<i64> { Ok(b.parse::<NaiveDate>()?.signed_duration_since(a.parse::<NaiveDate>()?).num_days()) }
fn safe(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn whole(n: f64) -> i64 { (n + 0.5).floor() as i64 }

// Collect

/// Every page of a Stripe list.
fn pages(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)]) -> Result<Vec<Value>> {
    let (mut rows, mut after, mut n) = (vec![], String::new(), 0);
    loop {
        let mut query = [query, &[("limit", "100")]].concat();
        if !after.is_empty() { query.push(("starting_after", &after)); }
        let page = k.fetch(step, "GET", &format!("{STRIPE}/{path}"), Req { query: &query, auth: AUTH, item: Some(n), ..Default::default() })?;
        rows.extend(list(&page, "data")?.iter().cloned());
        n += 1;
        if page["has_more"] != true { return Ok(rows); }
        after = rows.last().map_or("", |r| text(r, "id")).into();
    }
}

/// Payments and credits in cents, without tax.
fn money_events(k: &mut Kit, lookback: u64, to: NaiveDate) -> Result<Vec<Value>> {
    let until = stamp(to).to_string();
    let invoices = pages(k, "List paid invoices", "invoices", &[("status", "paid"), ("created[gte]", &(stamp(to) - 365 * 86_400).to_string()), ("created[lt]", &until)])?;
    let credits = pages(k, "List credit notes", "credit_notes", &[("created[gte]", &(stamp(to) - 90 * 86_400).to_string()), ("created[lt]", &until), ("expand[]", "data.invoice")])?;
    let event = |x: &Value, invoice: &Value, kind: &str, paid: &str, at: &Value| -> Result<Value> {
        let (total, deal) = (cents(&x["total"]), word(&invoice["metadata"]["deal_id"]));
        let untaxed = whole(x[paid].as_f64().unwrap_or(0.0) * x["total_excluding_tax"].as_i64().unwrap_or(total) as f64 / total as f64);
        Ok(json!({ "id": x["id"], "kind": kind, "dealId": Some(deal.trim()).filter(|d| !d.is_empty()), "on": day_at(at)?, "cash": untaxed, "currency": text(x, "currency").to_uppercase(), "number": filled(&x["number"]).unwrap_or(text(x, "id")) }))
    };
    let mut events = vec![];
    for v in &invoices {
        let paid_at = &v["status_transitions"]["paid_at"];
        if cents(&v["amount_paid"]) > 0 && cents(paid_at) > 0 { events.push(event(v, v, "payment", "amount_paid", paid_at)?); }
    }
    for c in &credits { // a credit before payment only lowers the invoice, so there is no commission to take back
        if c["status"] == "issued" && cents(&c["post_payment_amount"]) > 0 { events.push(event(c, &c["invoice"], "clawback", "post_payment_amount", &c["created"])?); }
    }
    let (earliest, to) = ((to - Days::new(lookback)).to_string(), to.to_string());
    events.retain(|e| text(e, "on") >= earliest.as_str() && text(e, "on") < to.as_str());
    Ok(events)
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let rules = k.setting_json("RULES", json!({ "currency": "USD", "clawbackDays": 365, "lookbackDays": 90, "unusualFactor": 2.5 }))?;
    let to = now.get(..10).ok_or("bad time")?.parse::<NaiveDate>()?.with_day(1).ok_or("bad time")?;
    let from = to - Months::new(1);
    let quarter = from - Months::new(from.month0() % 3);
    let period = from.format("%Y-%m").to_string();
    let saved = k.sql_rows("Look for saved statements", SAVED_SQL, &[json!(period)])?;
    if saved.as_array().is_some_and(|r| !r.is_empty()) {
        let channel = k.setting("CHANNEL", "#finance");
        k.slack("Say it is saved", &channel, &format!("Commission for {period} is already saved, so nothing was calculated."))?;
        k.stop(&format!("Commission for {period} is already saved"));
    }
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let plans = k.sheet_rows("Read plans", &sheet, "Plans")?;
    let body = json!({ "filterGroups": [{ "filters": [
            { "propertyName": "hs_is_closed_won", "operator": "EQ", "value": "true" },
            { "propertyName": "closedate", "operator": "GTE", "value": (stamp(quarter) * 1000).to_string() }, { "propertyName": "closedate", "operator": "LT", "value": (stamp(to) * 1000).to_string() }] }],
        "sorts": [{ "propertyName": "closedate", "direction": "ASCENDING" }],
        "properties": ["dealname", "amount", "deal_currency_code", "closedate", "hubspot_owner_id", "commission_split"], "limit": 200 });
    let page = k.fetch("Find won deals", "POST", "https://api.hubapi.com/crm/objects/2026-09/deals/search", Req { body: Some(body), auth: Some("bearer:HUBSPOT_ACCESS_TOKEN"), ..Default::default() })?;
    if page["paging"]["next"].is_object() { return Err("More than 200 won deals in this quarter. Add paging before you pay commission.".into()); }
    let deals = list(&page, "results")?.iter().map(|d| {
        let (p, id) = (&d["properties"], word(&d["id"]));
        Ok(json!({ "id": id, "name": filled(&p["dealname"]).map(String::from).unwrap_or(format!("Deal {id}")), "amount": number_or_zero(&p["amount"])?, "currency": filled(&p["deal_currency_code"]).unwrap_or(text(&rules, "currency")),
            "closedOn": text(p, "closedate").get(..10), "ownerId": filled(&p["hubspot_owner_id"]), "split": text(p, "commission_split").trim() }))
    }).collect::<Result<Vec<_>>>()?;
    let events = money_events(k, rules["lookbackDays"].as_u64().ok_or("lookbackDays")?, to)?;
    let mut ids: Vec<&str> = vec![];
    for id in deals.iter().map(|d| text(d, "id")).chain(events.iter().filter_map(|e| e["dealId"].as_str())) { if !ids.contains(&id) { ids.push(id); } }
    let ledger = k.sql_rows("Read ledger", LEDGER_SQL, &[json!(json!(ids).to_string()), json!(quarter.to_string())])?;
    let plans = plans.as_array().into_iter().flatten().filter(|p| !word(&p["repId"]).is_empty())
        .map(|p| Ok(json!({ "repId": word(&p["repId"]), "name": p["name"], "email": word(&p["email"]).trim(), "quota": number_or_zero(&p["quota"])?, "tiers": word(&p["tiers"]) }))).collect::<Result<Vec<_>>>()?;
    Ok(json!({ "now": now, "period": period, "from": from.to_string(), "to": to.to_string(), "quarterStart": quarter.to_string(), "deals": deals, "events": events, "plans": plans, "ledger": ledger, "rules": rules }))
}

// Decide

fn digits(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) }
fn number(s: &str) -> Option<f64> {
    let good = match s.split_once('.') { Some((a, b)) => digits(a) && digits(b), None => digits(s) };
    if good { s.parse().ok() } else { None }
}

/// "0:8, 100:10" means 8% from the start and 10% above 100% of quota.
fn read_tiers(text: &str) -> Option<Vec<(f64, f64)>> {
    let tiers = text.split(',').map(|t| t.trim().split_once(':').and_then(|(a, b)| Some((number(a)?, number(b)?)))).collect::<Option<Vec<_>>>()?;
    (tiers[0].0 == 0.0 && tiers.windows(2).all(|w| w[0].0 < w[1].0)).then_some(tiers)
}

/// "101:75, 102:25" gives each person's share. An empty split gives everything to the owner.
fn read_split(d: &Deal) -> std::result::Result<Vec<(String, f64)>, String> {
    if d.split.is_empty() { return d.owner_id.clone().map(|o| vec![(o, 100.0)]).ok_or("it has no owner and no split".into()); }
    let read = |p: &str| p.trim().split_once(':').and_then(|(id, pct)| if digits(id) { Some((id.to_string(), number(pct)?)) } else { None });
    let shares = d.split.split(',').map(read).collect::<Option<Vec<_>>>().ok_or_else(|| format!("the split \"{}\" cannot be read", d.split))?;
    if shares.iter().map(|s| &s.0).collect::<HashSet<_>>().len() != shares.len() { return Err("the split names somebody twice".into()); }
    let sum = shares.iter().fold(0.0, |n, s| n + s.1);
    if (sum - 100.0).abs() < 0.001 { Ok(shares) } else { Err(format!("the split adds up to {}%, not 100%", whole(sum * 100.0) as f64 / 100.0)) }
}

/// Each part of a deal earns the rate of the tier it falls in.
fn marginal(plan: &Plan, before: i64, credit: i64) -> (Vec<(f64, f64)>, i64) {
    let (mut parts, mut commission) = (vec![], 0.0);
    for (i, (start, rate)) in plan.tiers.iter().enumerate() {
        let (low, mut high) = ((before as f64).max(plan.quota * start / 100.0), (before + credit) as f64);
        if let Some(next) = plan.tiers.get(i + 1) { high = high.min(plan.quota * next.0 / 100.0); }
        if high > low { parts.push((*rate, high - low)); commission += (high - low) * rate / 100.0; }
    }
    (parts, whole(commission))
}

type News = (Entry, Vec<(f64, f64)>);

struct Run<'a> { data: &'a Input, plans: BTreeMap<&'a str, Plan<'a>>, rates: Vec<Entry>, booked: HashMap<String, i64>, problems: Vec<String> }

impl Run<'_> {
    fn money(&self, cents: i64) -> String { format!("{}{} {}.{:02}", if cents < 0 { "-" } else { "" }, self.data.rules.currency, cents.abs() / 100, cents.abs() % 100) }

    fn shares(&self, deal: &Deal, contract: i64) -> std::result::Result<Vec<(String, f64)>, String> {
        let currency = &self.data.rules.currency;
        if contract <= 0 { return Err("it has no amount".into()); }
        if deal.currency != *currency { return Err(format!("it is in {}, and the plans are in {currency}", deal.currency)); }
        let shares = read_split(deal)?;
        match shares.iter().find(|(id, _)| !self.plans.contains_key(id.as_str())) { Some((id, _)) => Err(format!("there is no usable plan for {id}")), None => Ok(shares) }
    }

    /// Fix the commission of each new deal, in the order in which the deals were won.
    fn fix_rates(&mut self) -> Vec<(String, Vec<News>)> {
        let mut fixed: Vec<(String, Vec<News>)> = vec![];
        let mut deals: Vec<&Deal> = self.data.deals.iter().collect();
        deals.sort_by(|a, b| (&a.closed_on, &a.id).cmp(&(&b.closed_on, &b.id)));
        for deal in deals {
            let contract = whole(deal.amount * 100.0);
            if let Some(old) = self.rates.iter().find(|r| r.deal_id.as_ref() == Some(&deal.id)) {
                let was = old.details.contract.unwrap_or(0);
                if was != contract { self.problems.push(format!("{}: the amount changed from {} to {} after the commission was fixed. The fixed commission stays", deal.name, self.money(was), self.money(contract))); }
                continue;
            }
            let shares = match self.shares(deal, contract) { Ok(s) => s, Err(why) => { self.problems.push(format!("{}: {why}. No commission was fixed", deal.name)); continue; } };
            for (rep, pct) in shares {
                let credit = whole(contract as f64 * pct / 100.0);
                let before = self.booked.get(&rep).copied().unwrap_or(0);
                let (parts, commission) = marginal(&self.plans[rep.as_str()], before, credit);
                self.booked.insert(rep.clone(), before + credit);
                let details = Details { name: Some(deal.name.clone()), contract: Some(contract), closed_on: Some(deal.closed_on.clone()), ..Default::default() };
                let row = Entry { entry_id: format!("rate:{}:{rep}", deal.id), kind: "rate".into(), rep_id: rep.clone(), deal_id: Some(deal.id.clone()), amount: commission, basis: credit, on: deal.closed_on.clone(), details };
                self.rates.push(row.clone());
                match fixed.iter_mut().find(|f| f.0 == rep) { Some((_, news)) => news.push((row, parts)), None => fixed.push((rep, vec![(row, parts)])) }
            }
        }
        fixed
    }

    /// Release commission as the customer pays, and take it back when a paid invoice is credited.
    fn release(&mut self) -> Result<Vec<Entry>> {
        let (data, mut moves, mut cash) = (self.data, vec![], HashMap::<(String, String), i64>::new());
        let done: HashSet<&str> = data.ledger.iter().map(|r| r.entry_id.as_str()).collect();
        for r in data.ledger.iter().filter(|r| r.kind == "payment" || r.kind == "clawback") { *cash.entry((r.deal_id.clone().unwrap_or_default(), r.rep_id.clone())).or_default() += r.basis; }
        let mut events: Vec<&Event> = data.events.iter().collect();
        events.sort_by(|a, b| (&a.on, &a.id).cmp(&(&b.on, &b.id)));
        for e in events {
            let (fresh, pays) = (e.on >= data.from, e.kind == "payment");
            let label = format!("{} {} of {}", if pays { "Invoice" } else { "Credit note" }, e.number, e.on);
            let owed: Vec<Entry> = self.rates.iter().filter(|r| e.deal_id.is_some() && r.deal_id == e.deal_id).cloned().collect();
            if owed.iter().any(|r| done.contains(format!("{}:{}", e.id, r.rep_id).as_str())) { continue; }
            let Some(deal) = &e.deal_id else {
                if fresh { self.problems.push(format!("{label}: it has no deal_id, so nobody gets commission")); }
                continue;
            };
            let Some(first) = owed.first() else { self.problems.push(format!("{label}: deal {deal} has no fixed commission yet")); continue; };
            if e.currency != data.rules.currency { self.problems.push(format!("{label}: it is in {}, and the plans are in {}", e.currency, data.rules.currency)); continue; }
            if !pays && days_between(first.details.closed_on.as_deref().unwrap_or_default(), &e.on)? > data.rules.clawback_days {
                if fresh { self.problems.push(format!("{label}: more than {} days after {} was won, so nothing is taken back", data.rules.clawback_days, first.details.name.as_deref().unwrap_or_default())); }
                continue;
            }
            for r in &owed {
                if !self.plans.contains_key(r.rep_id.as_str()) { self.problems.push(format!("{label}: there is no usable plan for {}", r.rep_id)); continue; }
                let sum = cash.entry((deal.clone(), r.rep_id.clone())).or_default();
                let (before, contract) = (*sum, r.details.contract.unwrap_or(0));
                *sum += if pays { e.cash } else { -e.cash };
                // Working from the running total keeps the sum of all parts equal to the whole commission.
                let released = |paid: i64| whole((r.amount * paid.max(0).min(contract)) as f64 / contract as f64);
                moves.push(Entry { entry_id: format!("{}:{}", e.id, r.rep_id), kind: e.kind.clone(), rep_id: r.rep_id.clone(), deal_id: r.deal_id.clone(), amount: released(*sum) - released(before), basis: *sum - before, on: e.on.clone(),
                    details: Details { name: r.details.name.clone(), number: Some(e.number.clone()), ..Default::default() } });
            }
        }
        Ok(moves)
    }

    /// One person's month, or None when there is nothing to say.
    fn statement(&self, rep: &str, plan: &Plan, moves: &[Entry], news: &[News], title: &str) -> Option<Statement> {
        let mine: Vec<&Entry> = moves.iter().filter(|m| m.rep_id == rep && m.amount != 0).collect();
        let mut past: Vec<&Entry> = self.data.ledger.iter().filter(|r| r.kind == "statement" && r.rep_id == rep).collect();
        past.sort_by(|a, b| b.on.cmp(&a.on));
        let carried = past.first().and_then(|p| p.details.carried_out).unwrap_or(0);
        if mine.is_empty() && news.is_empty() && carried == 0 { return None; }
        let earned: i64 = mine.iter().map(|m| m.amount).sum();
        let (payable, left) = ((earned + carried).max(0), (earned + carried).min(0));
        let recent = &past[..past.len().min(6)];
        let usual = if recent.len() >= 3 { recent.iter().map(|r| r.amount).sum::<i64>() as f64 / recent.len() as f64 } else { 0.0 };
        let total = self.booked.get(rep).copied().unwrap_or(0);
        let share = whole(total as f64 / plan.quota * 100.0);
        let money = |n| self.money(n);
        let mut text = vec![format!("Hello {},", plan.name), String::new(), format!("Your commission for {title} is {}.", money(payable))];
        let mut part = |head: &str, rows: Vec<String>| if !rows.is_empty() { text.extend([String::new(), head.into()]); text.extend(rows); };
        let line = |m: &&Entry| format!("- {}, {} {} of {}: {} without tax, {} commission", m.details.name.as_deref().unwrap_or_default(), if m.kind == "payment" { "invoice" } else { "credit note" }, m.details.number.as_deref().unwrap_or_default(), m.on, money(m.basis), money(m.amount));
        part("Customers paid:", mine.iter().filter(|m| m.kind == "payment").map(line).collect());
        part("Taken back, because an invoice was credited:", mine.iter().filter(|m| m.kind == "clawback").map(line).collect());
        part("New deals. This commission is paid when the customer pays:", news.iter().map(|(row, parts)| {
            let sizes: Vec<String> = parts.iter().map(|(rate, size)| format!("{rate}% of {}", money(whole(*size)))).collect();
            format!("- {}: {} ({})", row.details.name.as_deref().unwrap_or_default(), money(row.amount), sizes.join(" and "))
        }).collect());
        if carried != 0 { text.extend([String::new(), format!("Carried over from last month: {}", money(carried))]); }
        if left != 0 { text.extend([String::new(), format!("Carried over to next month: {}", money(left))]); }
        text.extend([String::new(), format!("Your deals this quarter: {}, which is {share}% of your quota of {}.", money(total), money(plan.quota as i64))]);
        if let Some((start, rate)) = plan.tiers.iter().find(|t| plan.quota * t.0 / 100.0 > total as f64) { text.push(format!("After {} more, you earn {rate}%.", money(whole(plan.quota * start / 100.0 - total as f64)))); }
        text.extend([String::new(), "Is something wrong? Reply to this email within ten days.".into()]);
        Some(Statement { entry_id: format!("statement:{}:{rep}", self.data.period), rep_id: rep.into(), name: plan.name.into(), email: plan.email.into(), earned, carried_in: carried, payable, carried_out: left,
            attainment: share, unusual: usual > 0.0 && payable as f64 > usual * self.data.rules.unusual_factor, subject: format!("Your commission for {title}: {}", money(payable)), text: text.join("\n") })
    }
}

fn run(data: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(data)?;
    let title = format!("{} {}", MONTHS[data.period[5..].parse::<usize>()? - 1], &data.period[..4]);
    let mut r = Run { data: &data, plans: BTreeMap::new(), rates: data.ledger.iter().filter(|r| r.kind == "rate").cloned().collect(), booked: HashMap::new(), problems: vec![] };
    for p in &data.plans {
        match read_tiers(&p.tiers) {
            Some(tiers) if p.quota > 0.0 && !p.email.is_empty() => { r.plans.insert(&p.rep_id, Plan { name: &p.name, email: &p.email, quota: whole(p.quota * 100.0) as f64, tiers }); }
            _ => r.problems.push(format!("{}: the plan needs an email, a quota and tiers such as \"0:8, 100:10\"", p.name)),
        }
    }
    for x in r.rates.iter().filter(|x| x.details.closed_on.as_ref() >= Some(&data.quarter_start)) { *r.booked.entry(x.rep_id.clone()).or_default() += x.basis; }
    let fixed = r.fix_rates();
    let moves = r.release()?;
    let news = |rep: &str| fixed.iter().find(|f| f.0 == rep).map_or(&[][..], |f| &f.1);
    let statements: Vec<Statement> = r.plans.iter().filter_map(|(rep, plan)| r.statement(rep, plan, &moves, news(rep), &title)).collect();

    let back: i64 = -moves.iter().filter(|m| m.kind == "clawback").map(|m| m.amount).sum::<i64>();
    let total: i64 = statements.iter().map(|s| s.payable).sum();
    let n = r.problems.len();
    let many = if n == 1 { "1 thing needs".into() } else { format!("{n} things need") };
    let mut approval = vec![];
    if !statements.is_empty() {
        approval.push(format!("*Commission for {title}: {}*", r.money(total)));
        for s in &statements {
            let mut line = format!("• {}: {}, at {}% of quota", safe(&s.name), r.money(s.payable), s.attainment);
            if s.carried_in != 0 { line += &format!(", after {} carried over", r.money(s.carried_in)); }
            if s.carried_out != 0 { line += &format!(", with {} left to carry over", r.money(s.carried_out)); }
            line.push('.');
            if s.unusual { line += &format!(" *Check this one: more than {} times the usual amount.*", data.rules.unusual_factor); }
            approval.push(line);
        }
        if back != 0 { approval.push(format!("Taken back for credited invoices: {}.", r.money(back))); }
        if n > 0 { approval.push(format!("{many} correction and {} not in these amounts.", if n == 1 { "is" } else { "are" })); }
        approval.extend([String::new(), "Save the month and email the statements? This does not pay any money.".into()]);
    }
    let mut problem_text = vec![];
    if n > 0 {
        problem_text.push(format!("*Commission for {title}: {many} correction*"));
        problem_text.extend(r.problems.iter().map(|p| format!("• {}.", safe(p))));
        problem_text.push("Corrected deals and invoices are picked up in the next run.".into());
    }
    let mut rows: Vec<Entry> = fixed.iter().flat_map(|f| f.1.iter().map(|n| n.0.clone())).chain(moves).collect();
    rows.extend(statements.iter().map(|s| Entry { entry_id: s.entry_id.clone(), kind: "statement".into(), rep_id: s.rep_id.clone(), deal_id: None, amount: s.payable, basis: s.earned, on: data.from.clone(),
        details: Details { carried_in: Some(s.carried_in), carried_out: Some(s.carried_out), ..Default::default() } }));
    let entries = rows.iter().map(|e| { let mut v = serde_json::to_value(e)?; v["period"] = json!(data.period); Ok(v) }).collect::<Result<Vec<_>>>()?;
    Ok(json!({ "statements": statements, "total": total, "problems": r.problems, "entries": entries, "approval": approval.join("\n"), "problemText": problem_text.join("\n") }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let (channel, period, statements) = (k.setting("CHANNEL", "#finance"), text(input, "period"), list(out, "statements")?);
    if !text(out, "problemText").is_empty() { let deals = k.setting("DEAL_CHANNEL", "#sales-ops"); k.slack("Report corrections", &deals, text(out, "problemText"))?; }
    if statements.is_empty() { k.slack("Say there is nothing", &channel, &format!("No commission for {period}."))?; return Ok(()); }
    if !k.approval("Ask finance", &channel, text(out, "approval"))? {
        k.slack("Say nothing was saved", &channel, &format!("Commission for {period} was not approved. Nothing was saved or sent. Correct the deals or plans, then run this workflow again."))?;
        return Ok(());
    }
    let saved = k.sql_write("Save the month", SAVE_SQL, &[json!(out["entries"].to_string())])?;
    let saved: HashSet<&str> = saved.as_array().into_iter().flatten().map(|r| text(r, "entry_id")).collect();
    let new: Vec<&Value> = statements.iter().filter(|s| saved.contains(text(s, "entryId"))).collect(); // a second run saves nothing and sends nothing
    for s in &new { k.gmail("Email each statement", text(s, "email"), text(s, "subject"), text(s, "text"))?; }
    let rows: Vec<Value> = new.iter().filter(|s| cents(&s["payable"]) > 0)
        .map(|s| json!({ "period": period, "repId": s["repId"], "name": s["name"], "amount": cents(&s["payable"]) as f64 / 100.0, "currency": input["rules"]["currency"] })).collect();
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    k.sheet_append("Add to payroll sheet", &sheet, "Payouts", &["period", "repId", "name", "amount", "currency"], &rows)?;
    Ok(())
}

adesk::automation!(build_input, run, act);
