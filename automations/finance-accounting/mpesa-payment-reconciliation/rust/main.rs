//! Match M-PESA paybill payments to open QuickBooks invoices. See ../README.md.
use adesk::chrono::{NaiveDateTime, TimeDelta};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::Deserialize;

const MPESA: &str = "https://api.safaricom.co.ke";
const QBO_AUTH: Option<&str> = Some("bearer:QBO_ACCESS_TOKEN");
const SAVE: &str = "INSERT INTO mpesa_payments (trans_id, amount, reference, payer, paid_at, received_at, status, note, qbo_id)
    SELECT trans_id, amount, reference, payer, paid_at, now(), status, note, qbo_id FROM json_to_recordset($1::json)
    AS r(trans_id text, amount numeric, reference text, payer text, paid_at text, status text, note text, qbo_id text)
    ON CONFLICT (trans_id) DO UPDATE SET status = EXCLUDED.status, note = EXCLUDED.note, qbo_id = EXCLUDED.qbo_id RETURNING trans_id";

#[derive(Deserialize)]
struct Input { now: String, settings: Settings, payments: Vec<Payment>, known: Vec<String>, pulled: Vec<Payment>, invoices: Vec<Invoice>, customers: Vec<Customer>, booked: Vec<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { currency: String, unverified_after_minutes: i64, page_size: usize, deposit_account_id: String }

/// A stored callback has `received_at`; an entry of M-PESA's own list has `phone`.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Payment {
    trans_id: String, amount: f64, reference: String, payer: String, paid_at: String,
    #[serde(default)] phone: String,
    #[serde(default)] received_at: String,
    #[serde(default)] recovered: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invoice { id: String, number: String, customer_id: String, customer_name: String, balance: f64, due_date: String, email: String }

#[derive(Deserialize)]
struct Customer { id: String, name: String, phones: Vec<String>, email: String }

/// Positions in the ledger rather than references, because balances change while payments are applied.
struct Found<'a> { sure: bool, list: Vec<usize>, customer: Option<&'a Customer>, why: String }

/// A rerun with an answer handles exactly the payments somebody was asked about.
fn answering() -> bool { std::env::args().any(|a| a == "--approve" || a == "--reject") }
fn is_open(r: &Value) -> bool { r["status"] == if answering() { "asked" } else { "new" } }
fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> { v.as_array().ok_or_else(|| format!("{what} is not a list").into()) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
/// Text of a value that may arrive as a number.
fn loose(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.trim().into(), other => other.to_string() } }
fn qbo(k: &Kit) -> String { k.setting("QBO_COMPANY_URL", "https://quickbooks.api.intuit.com/v3/company/YOUR_COMPANY_ID") }
fn moment(s: &str) -> Result<NaiveDateTime> { Ok(NaiveDateTime::parse_from_str(s.get(..19).ok_or("no time")?, "%Y-%m-%dT%H:%M:%S")?) }

// Collect

/// Reaches back to the last known payment, so nothing in between is missed. M-PESA times are Nairobi time without an offset.
fn plan_pull(now: &str, rows: &[Value], current: &str) -> Result<(String, String, String)> {
    let clock = |r: &Value| NaiveDateTime::parse_from_str(text(&r["paid_at"]), "%Y%m%d%H%M%S");
    let nairobi = moment(now)? + TimeDelta::hours(3);
    let floor = nairobi - TimeDelta::hours(47);
    let earlier = rows.iter().filter(|r| r["trans_id"] != current).map(clock).collect::<std::result::Result<Vec<_>, _>>()?;
    let mut start = floor;
    if let Some(latest) = earlier.into_iter().max() {
        let open = rows.iter().filter(|r| is_open(r)).map(clock).collect::<std::result::Result<Vec<_>, _>>()?;
        start = floor.max(open.into_iter().chain([latest]).min().unwrap_or(latest) - TimeDelta::minutes(10));
    }
    let show = |t: NaiveDateTime| t.format("%Y-%m-%d %H:%M:%S").to_string();
    Ok((show(start), show(nairobi), show(nairobi - TimeDelta::days(7))[..10].into()))
}

fn records(k: &mut Kit, step: &str, entity: &str, query: &str) -> Result<Vec<Value>> {
    let url = qbo(k) + "/query";
    let reply = k.fetch(step, "GET", &url, Req { query: &[("query", query)], auth: QBO_AUTH, ..Default::default() })?;
    let data = reply["QueryResponse"][entity].as_array().cloned().unwrap_or_default();
    if data.len() >= 1000 { return Err(format!("{step} returned 1000 records or more. Narrow the query before trusting a match").into()); }
    Ok(data)
}

fn phones(c: &Value) -> Vec<&str> { ["PrimaryPhone", "Mobile", "AlternatePhone"].iter().map(|f| text(&c[*f]["FreeFormNumber"])).filter(|n| !n.is_empty()).collect() }

fn build_input(k: &mut Kit) -> Result<Value> {
    let short_code = k.setting("MPESA_SHORTCODE", "600638");
    let b = k.event("Payment confirmation")?;
    // Anyone can call a public address, so the shape is checked first.
    let (id, paid_at, amount) = (loose(&b["TransID"]), loose(&b["TransTime"]), loose(&b["TransAmount"]).parse::<f64>().unwrap_or(0.0));
    let id_ok = id.len() == 10 && id.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let time_ok = paid_at.len() == 14 && paid_at.bytes().all(|c| c.is_ascii_digit());
    if !(id_ok && time_ok && amount > 0.0 && loose(&b["BusinessShortCode"]) == short_code) { k.stop("Refused: not a payment to this paybill"); }
    let payer = ["FirstName", "MiddleName", "LastName"].iter().map(|f| loose(&b[*f])).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" ");
    let stored = k.sql_write("Store payment", "INSERT INTO mpesa_payments (trans_id, amount, reference, payer, paid_at, received_at, status) VALUES ($1, $2::numeric, $3, $4, $5, now(), 'new') ON CONFLICT (trans_id) DO NOTHING RETURNING trans_id",
        &[json!(id), json!(amount), json!(loose(&b["BillRefNumber"])), json!(payer), json!(paid_at)])?;
    if stored.as_array().is_none_or(Vec::is_empty) && !answering() { k.stop("Already stored. If its run failed, the next payment picks it up"); }
    let now = k.now();
    let rows = k.sql_rows("Load recent payments", r#"SELECT trans_id, amount::float8 AS amount, reference, payer, paid_at,
        to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS received_at, status
        FROM mpesa_payments WHERE received_at > now() - interval '47 hours' ORDER BY paid_at"#, &[])?;
    let rows = list(&rows, "payments")?;
    let (start, end, since) = plan_pull(&now, rows, &id)?;
    let token = k.fetch("Get M-PESA token", "GET", &format!("{MPESA}/oauth/v1/generate"), Req { query: &[("grant_type", "client_credentials")], auth: Some("basic:MPESA_CONSUMER_KEY:MPESA_CONSUMER_SECRET"), ..Default::default() })?;
    let bearer = format!("Bearer {}", text(&token["access_token"]));
    let reply = k.fetch("Pull transactions", "POST", &format!("{MPESA}/pulltransactions/v1/query"), Req { headers: &[("authorization", &bearer)],
        body: Some(json!({ "ShortCode": short_code, "StartDate": start, "EndDate": end, "OffSetValue": "0" })), ..Default::default() })?;

    let mut pulled = vec![];
    for t in reply["Response"].as_array().into_iter().flatten().filter_map(Value::as_array).flatten() { // the list is nested twice, and is text when empty
        let digits: String = text(&t["trxDate"]).chars().filter(char::is_ascii_digit).take(14).collect();
        pulled.push(json!({ "transId": t["transactionId"], "amount": loose(&t["amount"]).parse::<f64>()?, "reference": loose(&t["billreference"]), "phone": loose(&t["msisdn"]), "payer": text(&t["sender"]), "paidAt": digits }));
    }
    let invoices: Vec<Value> = records(k, "Read open invoices", "Invoice", "select * from Invoice where Balance > '0' maxresults 1000")?.iter().map(|i| json!({ "id": i["Id"], "number": text(&i["DocNumber"]),
        "customerId": i["CustomerRef"]["value"], "customerName": text(&i["CustomerRef"]["name"]), "balance": i["Balance"], "dueDate": text(&i["DueDate"]), "email": text(&i["BillEmail"]["Address"]) })).collect();
    let customers: Vec<Value> = records(k, "Read customers", "Customer", "select * from Customer where Active = true maxresults 1000")?.iter().map(|c| json!({ "id": c["Id"], "name": c["DisplayName"],
        "phones": phones(c), "email": text(&c["PrimaryEmailAddr"]["Address"]) })).collect();
    let booked: Vec<Value> = records(k, "Read booked payments", "Payment", &format!("select * from Payment where TxnDate >= '{since}' maxresults 1000"))?.iter().map(|p| p["PaymentRefNum"].clone()).filter(|n| !text(n).is_empty()).collect();
    let open: Vec<Value> = rows.iter().filter(|r| is_open(r)).map(|r| json!({ "transId": r["trans_id"], "amount": r["amount"], "reference": r["reference"], "payer": r["payer"], "paidAt": r["paid_at"], "receivedAt": r["received_at"] })).collect();
    let mut known: Vec<&Value> = rows.iter().map(|r| &r["trans_id"]).collect();
    if answering() { known.extend(pulled.iter().map(|p| &p["transId"])); }
    Ok(json!({
        "now": now, "settings": k.setting_json("MATCH_RULES", json!({ "currency": "KES", "unverifiedAfterMinutes": 120, "pageSize": 100, "depositAccountId": "35" }))?,
        "payments": open, "known": known, "pulled": pulled, "invoices": invoices, "customers": customers, "booked": booked,
    }))
}

// Decide

fn plain(s: &str) -> String { s.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect() }

/// Last run of digits without leading zeros: "INV-2026-01042" and "inv 1042" both give "1042".
fn serial(s: &str) -> &str { s.split(|c: char| !c.is_ascii_digit()).rfind(|p| !p.is_empty()).unwrap_or_default().trim_start_matches('0') }

fn phone_key(s: &str) -> String {
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    if d.len() >= 9 && !s.contains('*') { d[d.len() - 9..].into() } else { String::new() }
}

/// One wrong, missing, extra or swapped digit.
fn one_slip(a: &str, b: &str) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    if x.len() == y.len() {
        let off: Vec<usize> = (0..x.len()).filter(|&i| x[i] != y[i]).collect();
        return match off[..] { [_] => true, [i, j] => j == i + 1 && x[i] == y[j] && x[j] == y[i], _ => false };
    }
    let (long, short) = if x.len() > y.len() { (x, y) } else { (y, x) };
    long.len() == short.len() + 1 && (0..long.len()).any(|i| long[..i] == short[..i] && long[i + 1..] == short[i..])
}

/// A sure match may be booked at once; anything else needs a person.
fn identify<'a>(p: &Payment, ledger: &[Invoice], customers: &'a [Customer]) -> Option<Found<'a>> {
    let open: Vec<usize> = (0..ledger.len()).filter(|&i| ledger[i].balance > 0.0).collect();
    let keep = |test: &dyn Fn(&Invoice) -> bool| open.iter().copied().filter(|&i| test(&ledger[i])).collect::<Vec<usize>>();
    let by_phone = |key: String| -> Option<&'a Customer> {
        if key.is_empty() { return None; }
        let mut hits = customers.iter().filter(|c| c.phones.iter().any(|n| phone_key(n) == key));
        hits.next().filter(|_| hits.next().is_none())
    };
    let (reference, digits, payer) = (plain(&p.reference), serial(&p.reference), by_phone(phone_key(&p.phone)));
    let long = digits.len() >= 3;
    let mut hit = keep(&|i| !reference.is_empty() && plain(&i.number) == reference);
    if hit.len() != 1 && long { hit = keep(&|i| serial(&i.number) == digits); }
    if let [i] = hit[..] { return Some(Found { sure: true, why: format!("The account number is invoice {}", ledger[i].number), list: hit, customer: None }); }

    let amount_fits = |i: &Invoice| i.balance == p.amount;
    let phone_fits = |i: &Invoice| payer.is_some_and(|c| c.id == i.customer_id);
    let near = |i: &Invoice| long && one_slip(serial(&i.number), digits);
    let both = keep(&|i| near(i) && amount_fits(i) && phone_fits(i));
    if let [i] = both[..] { return Some(Found { sure: true, why: format!("The account number is one digit off invoice {}, and phone and amount agree", ledger[i].number), list: both, customer: None }); }
    let either = keep(&|i| near(i) && (amount_fits(i) || phone_fits(i)));
    if let [i] = either[..] {
        let fact = if amount_fits(&ledger[i]) { "amount" } else { "phone" };
        return Some(Found { sure: false, why: format!("The account number is one digit off invoice {}, and only the {fact} agrees", ledger[i].number), list: either, customer: None });
    }

    if let Some(customer) = by_phone(phone_key(&p.reference)).or(payer) {
        let mut mine = keep(&|i| i.customer_id == customer.id);
        mine.sort_by_key(|&i| format!("{}{}", ledger[i].due_date, ledger[i].number));
        let same: Vec<usize> = mine.iter().copied().filter(|&i| amount_fits(&ledger[i])).collect();
        let phone = format!("The phone belongs to {}", customer.name);
        let total = round(mine.iter().map(|&i| ledger[i].balance).sum(), 2);
        let (sure, list, why) = if let [i] = same[..] { (true, same, format!("{phone} and the amount is exactly invoice {}", ledger[i].number)) }
            else if mine.len() > 1 && total == p.amount { let n = mine.len(); (true, mine, format!("{phone} and the amount clears all {n} open invoices")) }
            else if !mine.is_empty() { (false, mine, format!("{phone}, but no invoice number or exact amount fits. Oldest invoice first")) }
            else { (false, vec![], format!("{phone}, who has no open invoice. Keep it as credit")) };
        return Some(Found { sure, list, customer: Some(customer), why });
    }
    let same = keep(&amount_fits);
    let [i] = same[..] else { return None };
    Some(Found { sure: false, why: format!("Only the amount fits, invoice {} of {}", ledger[i].number, ledger[i].customer_name), list: same, customer: None })
}

fn decide(p: &Payment, data: &Input, ledger: &mut [Invoice]) -> Result<Value> {
    let cur = &data.settings.currency;
    let money = format!("{cur} {}", p.amount);
    let source = format!("{}: {money} from {}, account \"{}\"", p.trans_id, if p.payer.is_empty() { "unknown payer" } else { &p.payer }, p.reference);
    let make = |outcome: &str, why: &str| json!({
        "transId": p.trans_id, "outcome": outcome, "recovered": p.recovered, "why": why, "lines": [], "credit": 0, "email": "", "receipt": "", "payment": null, "text": format!("{source}. {why}."),
        "row": { "trans_id": p.trans_id, "amount": p.amount, "reference": p.reference, "payer": p.payer, "paid_at": p.paid_at,
            "status": match outcome { "apply" => "settled", "suggest" => "asked", other => other }, "note": why, "qbo_id": "" } });
    let Some(real) = data.pulled.iter().find(|x| x.trans_id == p.trans_id) else {
        let minutes = (moment(&data.now)? - moment(&p.received_at)?).num_seconds().div_euclid(60);
        return Ok(if minutes >= data.settings.unverified_after_minutes { make("suspect", &format!("M-PESA does not list it after {minutes} minutes. Do not release goods against it")) } else { make("pending", "M-PESA does not list it yet") });
    };
    if real.amount != p.amount { return Ok(make("mismatch", &format!("M-PESA lists {cur} {} for this receipt. Nothing was booked", real.amount))); }
    if data.booked.contains(&p.trans_id) { return Ok(make("booked", "It is already in QuickBooks")); }
    let Some(found) = identify(p, ledger, &data.customers) else { return Ok(make("suspense", "No open invoice or customer fits")) };

    let (mut left, mut lines, mut plan, mut receipt) = (p.amount, vec![], vec![], vec![]);
    for &i in &found.list {
        if left <= 0.0 { break; }
        let inv = &mut ledger[i];
        let amount = inv.balance.min(left);
        inv.balance = round(inv.balance - amount, 2);
        left = round(left - amount, 2);
        lines.push(json!({ "invoiceId": inv.id, "number": inv.number, "amount": amount, "stillDue": inv.balance }));
        plan.push(format!("{amount} to invoice {}", inv.number));
        receipt.push(format!("Invoice {}: {amount} applied, {} still due.", inv.number, inv.balance));
    }
    if left > 0.0 { plan.push(format!("{left} as credit")); receipt.push(format!("{left} is kept as credit on your account.")); }
    let first = found.list.first().map(|&i| &ledger[i]);
    let customer_id = found.customer.map(|c| &c.id).or(first.map(|i| &i.customer_id)).ok_or("a match without a customer")?;
    let customer = data.customers.iter().find(|c| c.id == *customer_id);
    let name = customer.map(|c| &c.name).or(first.map(|i| &i.customer_name)).ok_or("a customer without a name")?;
    let email = first.map(|i| &*i.email).filter(|e| !e.is_empty()).or(customer.map(|c| &*c.email)).unwrap_or_default();
    let date = format!("{}-{}-{}", &p.paid_at[..4], &p.paid_at[4..6], &p.paid_at[6..8]);
    receipt.insert(0, format!("We received {money} by M-PESA on {date}, receipt {}.", p.trans_id));

    let mut out = make(if found.sure { "apply" } else { "suggest" }, &found.why);
    out["payment"] = json!({ "TotalAmt": p.amount, "TxnDate": date, "PaymentRefNum": p.trans_id, "PrivateNote": format!("M-PESA, account \"{}\". {}.", p.reference, found.why),
        "CustomerRef": { "value": customer_id }, "DepositToAccountRef": { "value": data.settings.deposit_account_id },
        "Line": lines.iter().map(|l| json!({ "Amount": l["amount"], "LinkedTxn": [{ "TxnId": l["invoiceId"], "TxnType": "Invoice" }] })).collect::<Vec<_>>() });
    out["text"] = json!(format!("{source}. {}. Plan for {name}: {}.", found.why, plan.join(", ")));
    out["lines"] = json!(lines);
    out["credit"] = json!(left);
    out["email"] = json!(email);
    out["receipt"] = json!(receipt.join("\n"));
    Ok(out)
}

fn run(data: Value) -> Result<Value> {
    let mut data: Input = serde_json::from_value(data)?;
    let mut ledger = std::mem::take(&mut data.invoices); // balances fall as payments are applied
    let mut queue: Vec<Payment> = data.payments.iter().map(|p| {
        let real = data.pulled.iter().find(|x| x.trans_id == p.trans_id);
        let payer = if p.payer.is_empty() { real.map(|r| r.payer.clone()).unwrap_or_default() } else { p.payer.clone() };
        Payment { phone: real.map(|r| r.phone.clone()).unwrap_or_default(), payer, ..p.clone() }
    }).collect();
    queue.extend(data.pulled.iter().filter(|x| !data.known.contains(&x.trans_id)).map(|x| Payment { received_at: data.now.clone(), recovered: true, ..x.clone() }));
    queue.sort_by_key(|p| format!("{}{}", p.paid_at, p.trans_id));
    let decisions = queue.iter().map(|p| decide(p, &data, &mut ledger)).collect::<Result<Vec<_>>>()?;
    let pick = |outcomes: &[&str]| decisions.iter().filter(|d| outcomes.contains(&text(&d["outcome"]))).collect::<Vec<_>>();
    let (post, suggest) = (pick(&["apply"]), pick(&["suggest"]));

    let mut alerts: Vec<String> = pick(&["suspense", "suspect", "mismatch"]).iter().map(|d| text(&d["text"]).into()).collect();
    alerts.extend(post.iter().filter_map(|d| Some((text(&d["transId"]), d["credit"].as_f64().filter(|c| *c > 0.0)?)))
        .map(|(id, credit)| format!("{id}: {} {credit} more than was owed is kept as credit.", data.settings.currency)));
    let n = data.pulled.len();
    if n >= data.settings.page_size { alerts.push(format!("M-PESA returned {n} payments, a full page. Check the M-PESA portal for any that are missing here.")); }
    let bullets = |title: String, lines: Vec<&str>| if lines.is_empty() { String::new() } else { title + &lines.iter().map(|l| format!("\n- {l}")).collect::<String>() };
    Ok(json!({
        "decisions": decisions, "post": post, "suggest": suggest, "close": pick(&["booked", "suspense", "suspect", "mismatch"]), "waiting": pick(&["pending"]).len(),
        "approvalText": bullets(format!("{} M-PESA payment(s) need a decision. Book them as planned?", suggest.len()), suggest.iter().map(|d| text(&d["text"])).collect()),
        "alertText": bullets("M-PESA payments that need attention:".into(), alerts.iter().map(String::as_str).collect()),
    }))
}

// Act

/// Saves the rows of these decisions, with another status or a booking number where given.
fn save(k: &mut Kit, step: &str, decisions: &[Value], status: Option<&str>, qbo_id: Option<&Value>) -> Result<()> {
    let rows: Vec<Value> = decisions.iter().map(|d| {
        let mut row = d["row"].clone();
        if let Some(s) = status { row["status"] = json!(s); }
        if let Some(id) = qbo_id { row["qbo_id"] = id.clone(); }
        row
    }).collect();
    k.sql_write(step, SAVE, &[json!(rows)])?;
    Ok(())
}

fn book(k: &mut Kit, d: &Value) -> Result<()> {
    let id = text(&d["transId"]);
    let url = format!("{}/payment?requestid={id}", qbo(k)); // a repeat returns the first result
    let r = k.send("Book payment", "POST", &url, Req { body: Some(d["payment"].clone()), auth: QBO_AUTH, ..Default::default() })?;
    save(k, "Save booking", std::slice::from_ref(d), Some("settled"), Some(&r["Payment"]["Id"]))?;
    if !text(&d["email"]).is_empty() { k.gmail("Email receipt", text(&d["email"]), &format!("Payment received, {id}"), text(&d["receipt"]))?; }
    Ok(())
}

fn act(k: &mut Kit, _: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#receivables");
    let (close, suggest) = (list(&out["close"], "close")?, list(&out["suggest"], "suggest")?);
    for d in list(&out["post"], "post")? { book(k, d)?; }
    if !close.is_empty() { save(k, "Save closed payments", close, None, None)?; }
    if !text(&out["alertText"]).is_empty() { k.slack("Alert receivables", &channel, &format!(":warning: {}", text(&out["alertText"])))?; }
    if suggest.is_empty() { return Ok(()); }
    save(k, "Mark as asked", suggest, None, None)?;
    if k.approval("Ask accountant", &channel, text(&out["approvalText"]))? {
        for d in suggest { book(k, d)?; }
        return Ok(());
    }
    save(k, "Park the money", suggest, Some("suspense"), None)?;
    let ids: Vec<&str> = suggest.iter().map(|d| text(&d["transId"])).collect();
    k.slack("Confirm parking", &channel, &format!("Not booked. Book these by hand once the payer is known: {}", ids.join(", ")))?;
    Ok(())
}

adesk::automation!(build_input, run, act);
