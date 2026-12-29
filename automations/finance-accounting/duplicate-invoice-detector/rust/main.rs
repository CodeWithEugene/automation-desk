//! Find supplier bills that are in Xero twice, before the payment run. See ../README.md.
use adesk::chrono::{Days, NaiveDate};
use adesk::{json, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const XERO: &str = "https://api.xero.com/api.xro/2.0";
const AUTH: Option<&str> = Some("bearer:XERO_ACCESS_TOKEN");
const FINDING_COLUMNS: [&str; 5] = ["pair", "verdict", "on", "supplier", "detail"];
const LEGAL: [&str; 8] = ["LTD", "LIMITED", "LLC", "INC", "GMBH", "BV", "PLC", "CO"];
const PAGE: [(&str, &str); 2] = [("page", "1"), ("pageSize", "1000")];

#[derive(Deserialize)]
struct Input { today: String, bills: Vec<Bill>, suspects: HashSet<String>, credits: Vec<Credit>, reviewed: Vec<Review>, settings: Settings }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bill { id: String, number: String, contact_id: String, supplier: String, supplier_email: String, group: String, date: String, total: f64, currency: String, status: String, repeating: bool, updated: i64 }

#[derive(Deserialize)]
struct Credit { group: String, date: String, total: f64, currency: String }

#[derive(Deserialize)]
struct Review { pair: String, verdict: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { same_days: i64, change_days: i64 }

#[derive(Clone, Copy, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
enum Tier { Certain, Likely, Possible }

#[derive(Clone, Copy, PartialEq)]
enum Number { Same, Near, Missing, Other }

struct Finding<'a> { bill: &'a Bill, other: &'a Bill, pair: String, tier: Tier, reasons: Vec<String> }

// Collect

fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn text(v: &Value) -> &str { v.as_str().unwrap_or("") }
fn plain(s: &str) -> String { s.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect() }

fn read(k: &mut Kit, step: &str, path: &str, query: &[(&str, &str)], since: Option<&str>, item: Option<usize>) -> Result<Vec<Value>> {
    let tenant = k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID");
    let mut headers = vec![("xero-tenant-id", tenant.as_str())];
    if let Some(s) = since { headers.push(("If-Modified-Since", s)); }
    let page = k.fetch(step, "GET", &format!("{XERO}/{path}"), Req { headers: &headers, query, auth: AUTH, item, ..Default::default() })?;
    let rows = list(&page[path]).to_vec();
    if rows.len() >= 1000 { return Err(format!("{step} is cut off at 1000 rows").into()); }
    Ok(rows)
}

fn short_name(name: &str) -> String {
    plain(&name.to_uppercase().split(|c: char| c.is_whitespace() || c == ',').filter(|w| !LEGAL.contains(&plain(w).as_str())).collect::<Vec<_>>().join(" "))
}

/// Joins records with the same tax number, bank account or name. Returns the group of each contact.
fn group_suppliers(suppliers: &[Value]) -> HashMap<String, String> {
    let mut group: HashMap<String, String> = HashMap::new();
    let mut owner: HashMap<(&str, String), String> = HashMap::new(); // first supplier with this tax number, bank account or name
    for c in suppliers {
        let id = text(&c["ContactID"]).to_string();
        let keys: Vec<(&str, String)> = [("tax", plain(text(&c["TaxNumber"]))), ("bank", plain(text(&c["BankAccountDetails"]))), ("name", short_name(text(&c["Name"])))].into_iter().filter(|(_, v)| v.len() >= 4).collect();
        let known: Vec<String> = keys.iter().filter_map(|x| owner.get(x)).map(|o| group[o].clone()).collect();
        let mine = known.first().unwrap_or(&id).clone();
        for g in group.values_mut() { if known.contains(g) { g.clone_from(&mine); } }
        group.insert(id.clone(), mine);
        for x in keys { owner.entry(x).or_insert_with(|| id.clone()); }
    }
    group
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let now = k.now();
    let today: NaiveDate = now.get(..10).ok_or("no date")?.parse()?;
    let ago = |days: Value| today - Days::new(days.as_u64().unwrap_or(0));
    let after = ago(k.setting_json("HISTORY_DAYS", json!(365))?).format("Date>=DateTime(%Y,%-m,%-d)").to_string();
    let since = format!("{}T{}", ago(k.setting_json("PAID_DAYS", json!(7))?), &now[11..19]);
    let bills = ("where", "Type==\"ACCPAY\"");
    let mut recent = read(k, "Read open bills", "Invoices", &[bills, ("Statuses", "DRAFT,SUBMITTED,AUTHORISED"), PAGE[0], PAGE[1]], None, None)?;
    recent.extend(read(k, "Read bills paid lately", "Invoices", &[bills, ("Statuses", "PAID"), PAGE[0], PAGE[1]], Some(&since), None)?);
    let suppliers = read(k, "Read suppliers", "Contacts", &[("where", "IsSupplier==true"), PAGE[0], PAGE[1]], None, None)?;
    if recent.is_empty() { k.stop("No bills to check"); }

    let group = group_suppliers(&suppliers);
    let group_of = |id: &str| group.get(id).cloned().unwrap_or_else(|| id.to_string());
    let contact = |b: &Value| text(&b["Contact"]["ContactID"]).to_string();
    let active: HashSet<String> = recent.iter().map(|b| group_of(&contact(b))).collect();
    let mut ids: Vec<String> = vec![];
    for id in recent.iter().map(&contact).chain(suppliers.iter().map(|c| text(&c["ContactID"]).to_string()).filter(|i| active.contains(&group_of(i)))) { if !ids.contains(&id) { ids.push(id); } }
    let mut unique: Vec<Value> = vec![];
    let mut suspects: Vec<&str> = vec![];
    for b in &recent { if !suspects.contains(&text(&b["InvoiceID"])) { suspects.push(text(&b["InvoiceID"])); unique.push(b.clone()); } }
    let filter = format!("Type==\"ACCPAY\" AND {after}");
    for (n, batch) in ids.chunks(40).enumerate() {
        for b in read(k, "Read paid history", "Invoices", &[("where", &filter), ("Statuses", "PAID"), ("ContactIDs", &batch.join(",")), PAGE[0], PAGE[1]], None, Some(n))? {
            if !unique.iter().any(|u| u["InvoiceID"] == b["InvoiceID"]) { unique.push(b); }
        }
    }
    let credits = read(k, "Read supplier credits", "CreditNotes", &[("where", &format!("Type==\"ACCPAYCREDIT\" AND {after}")), PAGE[0], PAGE[1]], None, None)?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let earlier = k.sheet_rows("Read earlier findings", &sheet, "Findings")?;
    let email = |id: &str| suppliers.iter().find(|c| c["ContactID"] == id).map_or("", |c| text(&c["EmailAddress"]));
    let day = |v: &Value| text(v).get(..10).unwrap_or("").to_string();
    let millis = |v: &Value| text(v).chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect::<String>().parse::<i64>();
    let bills = unique.iter().map(|b| Ok(json!({
        "id": b["InvoiceID"], "number": text(&b["InvoiceNumber"]), "contactId": contact(b), "supplier": b["Contact"]["Name"], "supplierEmail": email(&contact(b)), "group": group_of(&contact(b)), "date": day(&b["DateString"]),
        "total": b["Total"], "currency": b["CurrencyCode"], "status": b["Status"], "repeating": !text(&b["RepeatingInvoiceID"]).is_empty(), "updated": millis(&b["UpdatedDateUTC"])? }))).collect::<Result<Vec<Value>>>()?;
    Ok(json!({
        "now": now, "today": today.to_string(), "bills": bills, "suspects": suspects,
        "credits": credits.iter().filter(|c| c["Status"] != "VOIDED" && c["Status"] != "DELETED").map(|c| json!({ "group": group_of(&contact(c)), "date": day(&c["DateString"]), "total": c["Total"], "currency": c["CurrencyCode"] })).collect::<Vec<_>>(),
        "reviewed": list(&earlier).iter().filter(|r| !text(&r["pair"]).is_empty()).map(|r| json!({ "pair": r["pair"], "verdict": r["verdict"] })).collect::<Vec<_>>(),
        "settings": { "sameDays": k.setting_json("SAME_DAYS", json!(10))?, "changeDays": k.setting_json("CHANGE_DAYS", json!(90))? } }))
}

// Decide

fn days_between(a: &str, b: &str) -> i64 {
    let day = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap_or_default();
    (day(b) - day(a)).num_days().abs()
}
fn same_amount(a: f64, b: f64) -> bool { (a - b).abs() < 0.005 }

/// Bill numbers as people mistype them: INV-0104l, 1041 and "1041 copy" are all the same number.
fn tidy(number: &str) -> Vec<char> {
    let whole = plain(number);
    let mut s = whole.as_str();
    if let Some(rest) = ["DUPLICATE", "REVISED", "COPY", "DUP"].iter().find_map(|w| s.strip_suffix(w).filter(|r| !r.is_empty())) { s = rest; }
    if let Some(rest) = ["INVOICE", "BILL", "INV", "NO", "NR"].iter().find_map(|w| s.strip_prefix(w).filter(|r| !r.is_empty())) { s = rest; }
    let c: Vec<char> = s.chars().map(|x| match x { 'O' => '0', 'I' | 'L' => '1', _ => x }).collect();
    let mut out: Vec<char> = vec![];
    for (i, x) in c.iter().enumerate() {
        let leading = *x == '0' && !out.last().is_some_and(char::is_ascii_digit) && c.get(i + 1).is_some_and(char::is_ascii_digit);
        if !leading { out.push(*x); }
    }
    out
}

/// Two neighbours changed places, the most common slip when somebody types a number.
fn swapped(a: &[char], b: &[char]) -> bool {
    let off: Vec<usize> = a.iter().zip(b).enumerate().filter(|(_, (x, y))| x != y).map(|(i, _)| i).collect();
    a.len() == b.len() && off.len() == 2 && off[1] == off[0] + 1 && a[off[0]] == b[off[1]] && a[off[1]] == b[off[0]]
}

fn compare_numbers(a: &str, b: &str) -> Number {
    let (x, y) = (tidy(a), tidy(b));
    if x.is_empty() || y.is_empty() { return Number::Missing; }
    if x == y { return Number::Same; }
    let (short, long) = if x.len() < y.len() { (&x, &y) } else { (&y, &x) };
    if short.len() < 5 { return Number::Other; }
    let one_more = long.len() == short.len() + 1 && (0..long.len()).any(|i| long[..i] == short[..i] && long[i + 1..] == short[i..]);
    // One digit that differs is not a slip: 1041 and 1042 are simply two invoices.
    if swapped(&x, &y) || one_more { Number::Near } else { Number::Other }
}

fn weigh(bill: &Bill, other: &Bill, family: &[&Bill], credits: &[Credit], s: &Settings) -> Option<(Tier, Vec<String>)> {
    if bill.repeating && other.repeating { return None; }
    let number = compare_numbers(&bill.number, &other.number);
    let days = days_between(&bill.date, &other.date);
    let same = same_amount(bill.total, other.total);
    let cents = |b: &Bill| ((b.total * 100.0).round() as i64).to_string().chars().collect::<Vec<_>>();
    let slip = !same && swapped(&cents(bill), &cents(other));
    let mut equal: Vec<&str> = family.iter().filter(|b| same_amount(b.total, bill.total)).map(|b| b.date.as_str()).collect();
    equal.sort_unstable();
    let series = equal.len() >= 3 && equal.windows(2).all(|w| days_between(w[0], w[1]) >= 6);
    // Utilities and landlords often print the customer number where the bill number should be.
    let reused = family.iter().filter(|b| compare_numbers(&b.number, &bill.number) == Number::Same).count() >= 3;

    let tier = match number {
        Number::Same if same => if series { Tier::Possible } else { Tier::Certain },
        Number::Near if same && !series => Tier::Likely,
        Number::Missing if same && !series && days <= s.same_days => Tier::Likely,
        Number::Other if same && !series && days <= s.same_days => Tier::Possible,
        Number::Same if slip && !reused => Tier::Likely,
        Number::Same if !reused && days <= s.change_days => Tier::Possible,
        _ => return None,
    };
    let credited = credits.iter().any(|c| c.group == bill.group && c.currency == bill.currency && same_amount(c.total, other.total) && c.date >= other.date);
    let mut reasons: Vec<String> = vec![
        match number { Number::Same => "same number", Number::Near => "number differs by one slip", Number::Missing => "a number is missing", Number::Other => "different numbers" }.into(),
        if same { "same amount" } else if slip { "two digits of the amount are swapped" } else { "different amounts" }.into(), format!("{days} day(s) apart")];
    if bill.contact_id != other.contact_id { reasons.push(format!("two supplier records ({} and {})", other.supplier, bill.supplier)); }
    if credited { reasons.push("a credit note for this amount exists".into()); }
    if series { reasons.push("the same amount comes regularly".into()); }
    Some((if credited { Tier::Possible } else { tier }, reasons))
}

fn describe(b: &Bill) -> String { format!("{} of {} for {} {:.2}", if b.number.is_empty() { "(no number)" } else { &b.number }, b.date, b.currency, b.total) }

impl Finding<'_> {
    fn action(&self) -> &'static str {
        match (self.tier, self.bill.status.as_str()) { (Tier::Certain, "PAID") => "recover", (Tier::Certain, _) => "void", _ => "review" }
    }
    fn text(&self) -> String {
        let (b, o) = (self.bill, self.other);
        format!("{}: bill {} ({}) looks like {} ({}): {}.", b.supplier, describe(b), b.status.to_lowercase(), describe(o), o.status.to_lowercase(), self.reasons.join(", "))
    }
    fn recovery(&self) -> Value {
        let b = self.bill;
        let amount = format!("{} {:.2}", b.currency, b.total);
        json!({ "pair": self.pair, "subject": format!("Paid twice: {}, {amount}", b.supplier), "text": format!(
            "{}\n\nPlease check both bills. If you agree, send this to {}:\n\nHello,\n\nour records show that we paid {} and also {}. We believe that these are the same delivery. Please confirm the credit of {amount} and tell us if you will pay it back or set it off against the next invoice.\n\nThank you.",
            self.text(), if b.supplier_email.is_empty() { "the supplier" } else { &b.supplier_email }, describe(self.other), describe(b)) })
    }
}

fn run(data: Value) -> Result<Value> {
    let Input { today, bills, suspects, credits, reviewed, settings } = serde_json::from_value(data)?;
    // Paid bills come first, so an unpaid copy is stopped even when it is the older one.
    let mut ordered: Vec<&Bill> = bills.iter().collect();
    ordered.sort_by_key(|b| (b.status != "PAID", &b.date, b.updated, &b.id));
    let settled: HashSet<&str> = reviewed.iter().filter(|r| r.verdict != "asked").map(|r| r.pair.as_str()).collect();
    let is_new = |f: &Finding| !reviewed.iter().any(|r| r.verdict == "asked" && r.pair == f.pair);

    let mut findings: Vec<Finding> = vec![];
    for (at, bill) in ordered.iter().enumerate().filter(|(_, b)| suspects.contains(&b.id)) {
        let kin = |b: &&&Bill| b.group == bill.group && b.currency == bill.currency;
        let family: Vec<&Bill> = ordered.iter().filter(kin).copied().collect();
        let mut best: Option<Finding> = None;
        for other in ordered[..at].iter().filter(kin) {
            let pair = format!("{}|{}", other.id, bill.id);
            if settled.contains(pair.as_str()) { continue; }
            if let Some((tier, reasons)) = weigh(bill, other, &family, &credits, &settings) {
                if best.as_ref().is_none_or(|b| tier < b.tier) { best = Some(Finding { bill, other, pair, tier, reasons }); }
            }
        }
        findings.extend(best);
    }

    let of = |action: &'static str| findings.iter().filter(move |f| f.action() == action);
    let bullets = |action| of(action).map(|f| format!("- {}", f.text())).collect::<Vec<_>>().join("\n");
    let voids: Vec<Value> = of("void").map(|f| json!({ "billId": f.bill.id, "pair": f.pair, "supplier": f.bill.supplier, "status": f.bill.status, "total": f.bill.total, "isNew": is_new(f),
        "closeWith": if f.bill.status == "AUTHORISED" { "VOIDED" } else { "DELETED" }, "text": f.text() })).collect();
    let notes: Vec<Value> = findings.iter().filter(|f| is_new(f) && f.bill.status != "PAID" && f.tier != Tier::Possible)
        .map(|f| json!({ "billId": f.bill.id, "text": format!("Possible duplicate, please do not pay before it is checked. {}", f.text()).chars().take(450).collect::<String>() })).collect();
    let records: Vec<Value> = findings.iter().filter(|f| is_new(f)).map(|f| json!({ "pair": f.pair, "on": today, "supplier": f.bill.supplier, "detail": f.text(),
        "verdict": match f.action() { "void" => "asked", "recover" => "paid twice", _ => "reported" } })).collect();
    let ask = if voids.is_empty() { String::new() } else {
        format!("These {} unpaid bill(s) are already in Xero under another entry:\n{}\nVoid all of them? With a no, or without an answer, nothing changes and the question returns on the next working day. To keep a bill, set its row in the Findings tab to \"kept\".", voids.len(), bullets("void"))
    };
    let review = if of("review").next().is_none() { String::new() } else { format!("These bills need a look before the next payment run:\n{}", bullets("review")) };
    Ok(json!({ "findings": findings.iter().map(|f| json!({ "pair": f.pair, "tier": f.tier, "action": f.action(), "text": f.text() })).collect::<Vec<_>>(), "voids": voids, "notes": notes,
        "recoveries": of("recover").map(Finding::recovery).collect::<Vec<_>>(), "records": records, "askText": ask, "reviewText": review }))
}

// Act

fn change(k: &mut Kit, step: &str, method: &str, path: &str, body: Value) -> Result<()> {
    let tenant = k.setting("XERO_TENANT_ID", "YOUR_TENANT_ID");
    k.send(step, method, &format!("{XERO}/Invoices/{path}"), Req { headers: &[("xero-tenant-id", &tenant)], body: Some(body), auth: AUTH, ..Default::default() })?;
    Ok(())
}

fn void_duplicates(k: &mut Kit, today: &Value, voids: &[&Value], sheet: &str, channel: &str) -> Result<()> {
    let ids: Vec<&str> = voids.iter().map(|v| text(&v["billId"])).collect();
    let fresh = read(k, "Read bills again", "Invoices", &[("IDs", &ids.join(","))], None, None)?;
    let amount = |v: &Value| v.as_f64().unwrap_or(0.0);
    let (ready, left): (Vec<&Value>, Vec<&Value>) = voids.iter().partition(|v| fresh.iter().find(|b| b["InvoiceID"] == v["billId"])
        .is_some_and(|b| b["Status"] == v["status"] && amount(&b["AmountPaid"]) == 0.0 && same_amount(amount(&b["Total"]), amount(&v["total"]))));
    for v in &ready {
        change(k, "Void duplicate", "POST", text(&v["billId"]), json!({ "InvoiceID": v["billId"], "Status": v["closeWith"] }))?;
        k.sheet_append("Record voided", sheet, "Findings", &FINDING_COLUMNS, &[json!({ "pair": v["pair"], "verdict": "voided", "on": today, "supplier": v["supplier"], "detail": v["text"] })])?;
    }
    let lines = |some: &[&Value]| some.iter().map(|v| format!("- {}", text(&v["text"]))).collect::<Vec<_>>().join("\n");
    let mut report = vec![];
    if !ready.is_empty() { report.push(format!("Voided {} duplicate bill(s):\n{}", ready.len(), lines(&ready))); }
    if !left.is_empty() { report.push(format!("Not touched, because the bill changed after the question:\n{}", lines(&left))); }
    k.slack("Report voided bills", channel, &report.join("\n"))?;
    Ok(())
}

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (sheet, channel) = (k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("SLACK_CHANNEL", "#accounts-payable"));
    for n in list(&out["notes"]) { change(k, "Write note in Xero", "PUT", &format!("{}/History", text(&n["billId"])), json!({ "HistoryRecords": [{ "Details": n["text"] }] }))?; }
    for r in list(&out["records"]) { k.sheet_append("Record finding", &sheet, "Findings", &FINDING_COLUMNS, std::slice::from_ref(r))?; }
    if out["reviewText"] != "" { k.slack("Post review list", &channel, text(&out["reviewText"]))?; }
    let payables = k.setting("PAYABLES_EMAIL", "payables@example.com");
    for r in list(&out["recoveries"]) { k.gmail("Email credit request draft", &payables, text(&r["subject"]), text(&r["text"]))?; }
    let voids = list(&out["voids"]);
    k.sheet_append("Log run", &sheet, "Runs", &["on", "checked", "toVoid", "paidTwice", "newFindings"],
        &[json!({ "on": data["today"], "checked": list(&data["suspects"]).len(), "toVoid": voids.len(), "paidTwice": list(&out["recoveries"]).len(), "newFindings": list(&out["records"]).len() })])?;
    if voids.is_empty() { return Ok(()); }
    if k.approval("Ask to void", &channel, text(&out["askText"]))? {
        // Live, the answer comes with a second run. It covers only the bills that were in the question.
        let live = k.live;
        let asked: Vec<&Value> = voids.iter().filter(|v| !live || v["isNew"] == false).collect();
        void_duplicates(k, &data["today"], &asked, &sheet, &channel)
    } else {
        k.slack("Report nothing voided", &channel, &format!("{} duplicate bill(s) were not voided and can still be paid. Their history in Xero carries a warning.", voids.len()))?;
        Ok(())
    }
}

adesk::automation!(build_input, run, act);
