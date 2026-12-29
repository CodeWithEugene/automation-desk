//! DMARC report analyzer and policy rollout. See ../README.md.
use adesk::{json, Kit, Req, Result, Value};
use serde::Deserialize;

const SEEN: &str = "SELECT report_key FROM dmarc_reports WHERE report_key = $1";
const HISTORY: &str = "SELECT count(DISTINCT end_at::date)::int AS days, coalesce(sum(total), 0)::int AS total, coalesce(sum(known_failed), 0)::int AS known_failed FROM dmarc_reports WHERE domain = $1 AND policy = $2 AND end_at > $3::timestamptz - interval '30 days'";
const SOURCES: &str = "SELECT coalesce(json_agg(ip), '[]'::json) AS ips FROM dmarc_sources WHERE domain = $1";
const SAVE_SOURCES: &str = "INSERT INTO dmarc_sources (domain, ip, service, first_seen, last_seen, failed) SELECT $1, ip, service, $3::timestamptz, $3::timestamptz, failed FROM jsonb_to_recordset($2::jsonb) AS x(ip text, service text, failed int) ON CONFLICT (domain, ip) DO UPDATE SET service = excluded.service, last_seen = excluded.last_seen, failed = dmarc_sources.failed + excluded.failed RETURNING ip";
const SAVE_REPORT: &str = "INSERT INTO dmarc_reports (report_key, domain, policy, end_at, total, known_failed) VALUES ($1, $2, $3, to_timestamp($4), $5, $6) ON CONFLICT (report_key) DO NOTHING RETURNING report_key";
const DNS: &str = "https://dns.google/resolve";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input { key: String, report: Report, dns_record: Option<String>, ptr: adesk::Map<String, Value>, senders: Vec<Sender>, history: History, seen: Vec<String>, settings: Settings }
#[derive(Deserialize)]
struct Report { org: String, domain: String, end: i64, policy: Policy, records: Vec<Record> }
#[derive(Deserialize)]
struct Policy { p: String, pct: i64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record { ip: String, count: i64, dkim: String, spf: String, dkim_auth: Vec<Auth> }
#[derive(Deserialize)]
struct Auth { domain: String }
#[derive(Deserialize)]
struct Sender { cidr: String, service: String, owner: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History { days: i64, total: i64, known_failed: i64 }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { spoof_threshold: i64, ready_days: i64, ready_messages: i64 }

struct Source { ip: String, service: String, owner: String, kind: &'static str, count: i64, failed: i64, host: String, is_new: bool }

// Collect

fn every<'a>(text: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    text.split(&open).skip(1).filter_map(|part| part.split_once(&close).map(|(inner, _)| inner)).collect()
}
fn one<'a>(text: &'a str, tag: &str) -> &'a str { every(text, tag).first().copied().unwrap_or("").trim() }
fn number(text: &str) -> i64 { if text.bytes().all(|b| b.is_ascii_digit()) { text.parse().unwrap_or(0) } else { 0 } }

fn parse(xml: &str) -> (bool, Value) {
    let (meta, pol) = (one(xml, "report_metadata"), one(xml, "policy_published"));
    let span = one(meta, "date_range");
    let records: Vec<Value> = every(xml, "record").iter().map(|r| {
        let (row, auth) = (one(r, "row"), one(r, "auth_results"));
        let ev = one(row, "policy_evaluated");
        let dkim: Vec<Value> = every(auth, "dkim").iter().map(|d| json!({ "domain": one(d, "domain").to_lowercase(), "result": one(d, "result") })).collect();
        json!({ "ip": one(row, "source_ip"), "count": number(one(row, "count")), "dkim": one(ev, "dkim"), "spf": one(ev, "spf"), "dkimAuth": dkim, "spfDomain": one(one(auth, "spf"), "domain").to_lowercase() })
    }).collect();
    let (org, id, domain) = (one(meta, "org_name"), one(meta, "report_id"), one(pol, "domain").to_lowercase());
    let end = number(one(span, "end"));
    let (p, pct) = (one(pol, "p"), one(pol, "pct"));
    let ok = xml.len() <= 2_000_000 && !xml.contains("<!DOCTYPE") && !org.is_empty() && !id.is_empty() && end != 0
        && !domain.is_empty() && domain.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b)) && !records.is_empty()
        && records.iter().all(|r| r["ip"].as_str().is_some_and(|ip| !ip.is_empty() && ip.bytes().all(|b| b.is_ascii_hexdigit() || b".:".contains(&b))) && r["count"].as_i64() > Some(0));
    let report = json!({ "org": org, "reportId": id, "domain": domain, "begin": number(one(span, "begin")), "end": end,
        "policy": { "p": if p.is_empty() { "none" } else { p }, "pct": number(if pct.is_empty() { "100" } else { pct }) }, "records": records });
    (ok, report)
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Report webhook")?;
    let now = k.now();
    let (ok, report) = parse(body["xml"].as_str().unwrap_or(""));
    if !ok {
        let channel = k.setting("EMAIL_CHANNEL", "#email-ops");
        k.slack("Warn about bad report", &channel, ":warning: A DMARC report could not be read and was not counted. Check the mail rule that forwards reports.")?;
        k.stop("Unreadable report");
    }
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let (key, domain) = (format!("{}!{}", text(&report["org"]), text(&report["reportId"])), text(&report["domain"]));
    if k.sql_rows("Look for this report", SEEN, &[json!(key)])?.as_array().is_some_and(|a| !a.is_empty()) { k.stop("Already counted"); }
    let history = k.sql_rows("Read stage history", HISTORY, &[json!(domain), json!(format!("{}:{}", text(&report["policy"]["p"]), report["policy"]["pct"])), json!(now)])?;
    let history = history.get(0).cloned().unwrap_or(json!({}));
    let seen = k.sql_rows("Read seen sources", SOURCES, &[json!(domain)])?;
    let sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID");
    let senders = k.sheet_rows("Read known senders", &sheet, "Senders")?;
    let name = format!("_dmarc.{domain}");
    let published = k.fetch("Fetch published record", "GET", DNS, Req { query: &[("name", &name), ("type", "TXT")], ..Default::default() })?;
    let mut failing: Vec<String> = vec![];
    for r in report["records"].as_array().into_iter().flatten() {
        let ip = text(&r["ip"]);
        if r["dkim"] != "pass" && r["spf"] != "pass" && ip.contains('.') && !ip.contains(':') && !failing.contains(&ip) { failing.push(ip); }
    }
    let mut ptr = adesk::Map::new();
    for (i, ip) in failing.iter().take(10).enumerate() {
        let name = ip.split('.').rev().collect::<Vec<_>>().join(".") + ".in-addr.arpa";
        let answer = k.fetch("Look up reverse DNS", "GET", DNS, Req { query: &[("name", &name), ("type", "PTR")], item: Some(i), ..Default::default() })?;
        let host = answer["Answer"][0]["data"].as_str().unwrap_or("");
        ptr.insert(ip.clone(), json!(host.strip_suffix('.').unwrap_or(host)));
    }
    let txt = published["Answer"].as_array().into_iter().flatten().map(|a| text(&a["data"]).replace('"', "")).find(|d| d.starts_with("v=DMARC1"));
    let senders: Vec<Value> = senders.as_array().into_iter().flatten().filter(|r| r["cidr"].as_str().is_some_and(|c| !c.is_empty()))
        .map(|r| json!({ "cidr": r["cidr"], "service": r["service"], "owner": r["owner"] })).collect();
    let seen = seen[0]["ips"].as_array().cloned().unwrap_or_default();
    let or0 = |v: &Value| if v.is_null() { json!(0) } else { v.clone() };
    Ok(json!({ "now": now, "key": key, "report": report, "dnsRecord": txt, "ptr": ptr, "senders": senders,
        "history": { "days": or0(&history["days"]), "total": or0(&history["total"]), "knownFailed": or0(&history["known_failed"]) }, "seen": seen,
        "settings": { "spoofThreshold": k.setting_json("SPOOF_THRESHOLD", json!(20))?, "readyDays": k.setting_json("READY_DAYS", json!(14))?, "readyMessages": k.setting_json("READY_MESSAGES", json!(100))? } }))
}

// Decide

fn ipv4(text: &str) -> Option<u64> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 { return None; }
    parts.iter().try_fold(0u64, |n, p| (p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<u64>().ok()).flatten().filter(|v| *v < 256).map(|v| n * 256 + v))
}

fn in_range(ip: &str, cidr: &str) -> bool {
    let (base, bits) = cidr.split_once('/').unwrap_or((cidr, "32"));
    match (ipv4(ip), ipv4(base)) {
        (Some(a), Some(b)) => { let shift = 32 - bits.parse::<u32>().unwrap_or(32).min(32); a >> shift == b >> shift }
        _ => ip == cidr,
    }
}

fn next_stage(p: &Policy) -> Option<(&'static str, i64)> {
    match p.p.as_str() {
        "none" => Some(("quarantine", 10)),
        "quarantine" => Some([25, 50, 100].into_iter().find(|x| *x > p.pct).map_or(("reject", 100), |x| ("quarantine", x))),
        _ => None,
    }
}

fn line(s: &Source) -> String {
    let host = if s.host.is_empty() { String::new() } else { format!(" ({})", s.host) };
    format!("- {}{host}: {} of {} failed{}", s.ip, s.failed, s.count, if s.is_new { ", first seen" } else { "" })
}

fn classify(data: &Input) -> Vec<Source> {
    let domain = &data.report.domain;
    let suffix = format!(".{domain}");
    let mut by_ip: Vec<(&str, i64, i64, bool)> = vec![];
    for r in &data.report.records {
        let i = by_ip.iter().position(|s| s.0 == r.ip).unwrap_or_else(|| { by_ip.push((&r.ip, 0, 0, false)); by_ip.len() - 1 });
        by_ip[i].1 += r.count;
        if r.dkim != "pass" && r.spf != "pass" { by_ip[i].2 += r.count; }
        if r.dkim_auth.iter().any(|d| &d.domain == domain || d.domain.ends_with(&suffix)) { by_ip[i].3 = true; }
    }
    let mut sources: Vec<Source> = by_ip.into_iter().map(|(ip, count, failed, own)| {
        let sender = data.senders.iter().find(|x| in_range(ip, &x.cidr));
        let kind = match (sender.is_some(), failed > 0) { (true, true) => "broken", (true, false) => "aligned", (false, false) => "unlisted", _ => if own { "forwarded" } else { "unknown" } };
        Source { ip: ip.into(), service: sender.map_or(String::new(), |x| x.service.clone()), owner: sender.map_or(String::new(), |x| x.owner.clone()), kind, count, failed,
            host: data.ptr.get(ip).and_then(Value::as_str).unwrap_or("").into(), is_new: !data.seen.iter().any(|s| s == ip) }
    }).collect();
    sources.sort_by(|a, b| b.failed.cmp(&a.failed).then_with(|| a.ip.cmp(&b.ip)));
    sources
}

fn run(value: Value) -> Result<Value> {
    let data: Input = serde_json::from_value(value)?;
    let (report, history, cfg) = (&data.report, &data.history, &data.settings);
    let (domain, policy) = (&report.domain, &report.policy);
    let sources = classify(&data);
    let failed_of = |kind: &str| sources.iter().filter(|s| s.kind == kind).map(|s| s.failed).sum::<i64>();
    let total: i64 = sources.iter().map(|s| s.count).sum();
    let failed: i64 = sources.iter().map(|s| s.failed).sum();
    let (known, unknown) = (failed_of("broken"), failed_of("unknown"));

    let (mut broken_text, mut spoof_text) = (String::new(), String::new());
    if known > 0 {
        let rows: Vec<String> = sources.iter().filter(|s| s.kind == "broken").map(|s| format!("{} [{}, owner {}]", line(s), s.service, s.owner)).collect();
        broken_text = format!("{domain}: {known} messages from your own senders fail DMARC. Fix DKIM signing or SPF before tightening.\n{}", rows.join("\n"));
    }
    if unknown >= cfg.spoof_threshold {
        let rows: Vec<String> = sources.iter().filter(|s| s.kind == "unknown").take(5).map(line).collect();
        spoof_text = format!(":rotating_light: {domain}: {unknown} messages from senders not in your list failed DMARC ({}, policy {}).\n{}", report.org, policy.p, rows.join("\n"));
    }

    let (days, volume) = (history.days + 1, history.total + total);
    let tags: Option<Vec<(&str, &str)>> = data.dns_record.as_deref().filter(|r| !r.is_empty())
        .map(|r| r.split(';').map(str::trim).filter(|t| !t.is_empty()).map(|t| { let (k, v) = t.split_once('=').unwrap_or((t, t)); (k.trim(), v.trim()) }).collect());
    let tag = |name: &str| tags.as_ref().and_then(|t| t.iter().find(|x| x.0 == name).map(|x| x.1));
    let in_sync = tag("p") == Some(&policy.p) && tag("pct").map_or(Some(100), |v| v.parse().ok()) == Some(policy.pct);
    let stage = next_stage(policy);
    let hold = if stage.is_none() { "already at p=reject".to_string() }
        else if !in_sync { "the record in DNS differs from the one this report was judged under".into() }
        else if history.known_failed + known > 0 { "a known sender failed during this stage".into() }
        else if days < cfg.ready_days { format!("only {days} of {} days at this stage", cfg.ready_days) }
        else if volume < cfg.ready_messages { format!("only {volume} of {} messages at this stage", cfg.ready_messages) }
        else { String::new() };
    let (mut proposal, mut proposal_text) = (String::new(), String::new());
    if let (true, Some((p, pct))) = (hold.is_empty(), stage) {
        let rest: String = tags.iter().flatten().filter(|t| !["v", "p", "pct"].contains(&t.0)).map(|(k, v)| format!("; {k}={v}")).collect();
        proposal = format!("v=DMARC1; p={p}; pct={pct}{rest}");
        proposal_text = format!("{domain} has had {days} days and {volume} messages at p={} pct={} with no failure from a known sender. Move to p={p} pct={pct}?\n\n{proposal}", policy.p, policy.pct);
    }
    let rows: Vec<Value> = sources.iter().map(|s| json!({ "ip": s.ip, "service": s.service, "owner": s.owner, "kind": s.kind, "count": s.count, "failed": s.failed, "host": s.host, "isNew": s.is_new })).collect();
    Ok(json!({ "key": data.key, "domain": domain, "policy": format!("{}:{}", policy.p, policy.pct), "end": report.end, "total": total, "failed": failed,
        "knownFailed": known, "unknownFailed": unknown, "sources": rows, "brokenText": broken_text, "spoofText": spoof_text, "hold": hold, "proposal": proposal, "proposalText": proposal_text }))
}

// Act

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let text = |key: &str| out[key].as_str().unwrap_or_default();
    let (security, domain) = (k.setting("SECURITY_CHANNEL", "#security"), text("domain"));
    if !text("brokenText").is_empty() {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
            "summary": format!("DMARC: a known sender fails alignment for {domain}"), "description": text("brokenText") } });
        k.send("Open alignment ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
        let channel = k.setting("EMAIL_CHANNEL", "#email-ops");
        k.slack("Tell email team", &channel, text("brokenText"))?;
    }
    if !text("spoofText").is_empty() { k.slack("Warn security", &security, text("spoofText"))?; }
    if !text("proposalText").is_empty() {
        if k.approval("Ask to tighten", &security, text("proposalText"))? {
            let to = k.setting("DNS_OWNER", "dns-admin@example.com");
            k.gmail("Send record to DNS owner", &to, &format!("DMARC change for {domain}"), &format!("Please set the TXT record at _dmarc.{domain} to:\n\n{}", text("proposal")))?;
        } else {
            k.slack("Note that policy stays", &security, &format!("DMARC policy for {domain} stays as it is."))?;
        }
    }
    // Field order matches JavaScript so that the stored text is the same.
    let rows: Vec<String> = out["sources"].as_array().into_iter().flatten().map(|s| format!("{{\"ip\":{},\"service\":{},\"failed\":{}}}", s["ip"], s["service"], s["failed"])).collect();
    k.sql_write("Save sources", SAVE_SOURCES, &[json!(domain), json!(format!("[{}]", rows.join(","))), input["now"].clone()])?;
    k.sql_write("Save report", SAVE_REPORT, &[out["key"].clone(), json!(domain), out["policy"].clone(), out["end"].clone(), out["total"].clone(), out["knownFailed"].clone()])?;
    Ok(())
}

adesk::automation!(build_input, run, act);
