//! Idle cloud resource finder for one Google Cloud project. See ../README.md.
use adesk::chrono::{DateTime, Duration};
use adesk::{json, round, Kit, Req, Result, Value};

const COLUMNS: [&str; 6] = ["resource", "kind", "name", "status", "monthlyUsd", "at"];
const COMPUTE: &str = "https://compute.googleapis.com/compute/v1/projects/";
const AUTH: Option<&str> = Some("bearer:GOOGLE_ACCESS_TOKEN");
const DEFAULTS: [(&str, &str, i64); 7] = [("minIdleDays", "MIN_IDLE_DAYS", 15), ("graceDays", "GRACE_DAYS", 7), ("stoppedDays", "STOPPED_DAYS", 30),
    ("declineDays", "DECLINE_DAYS", 90), ("cpuPeakPct", "CPU_PEAK_PCT", 5), ("cpuMinDays", "CPU_MIN_DAYS", 14), ("maxPerRun", "MAX_PER_RUN", 20)];

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn last(v: &Value) -> &str { s(v).rsplit('/').next().unwrap_or_default() }
fn stamp(at: &str) -> f64 { DateTime::parse_from_rfc3339(at).map(|t| t.timestamp_millis() as f64 / 1000.0).unwrap_or(f64::NAN) }
fn or(v: &Value, default: Value) -> Value { if v.is_null() { default } else { v.clone() } }
fn project_id(k: &Kit) -> String { k.setting("PROJECT_ID", "YOUR_PROJECT_ID") }
fn sheet_id(k: &Kit) -> String { k.setting("SHEET_ID", "YOUR_SHEET_ID") }

// Collect

fn scoped<'a>(reply: &'a Value, field: &'a str) -> impl Iterator<Item = &'a Value> {
    reply["items"].as_object().into_iter().flat_map(|m| m.values()).flat_map(move |scope| list(&scope[field]))
}

fn get(k: &mut Kit, step: &str, url: &str, query: &[(&str, &str)], item: Option<usize>, soft: bool) -> Result<Value> {
    k.fetch(step, "GET", url, Req { query, auth: AUTH, item, soft, ..Default::default() })
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (project, sheet, now) = (project_id(k), sheet_id(k), k.now());
    let base = format!("{COMPUTE}{project}/aggregated/");
    let partial = [("returnPartialSuccess", "true")];
    let disk_reply = get(k, "List disks", &(base.clone() + "disks"), &partial, None, false)?;
    let address_reply = get(k, "List addresses", &(base.clone() + "addresses"), &partial, None, false)?;
    let vm_reply = get(k, "List instances", &(base + "instances"), &partial, None, false)?;
    let zone = k.setting("DNS_ZONE", "YOUR_DNS_ZONE");
    let records = get(k, "List DNS records", &format!("https://dns.googleapis.com/dns/v1/projects/{project}/managedZones/{zone}/rrsets"), &[], None, true)?;
    let start = (DateTime::parse_from_rfc3339(&now)? - Duration::days(15)).format("%Y-%m-%dT00:00:00Z").to_string();
    let end = format!("{}T00:00:00Z", &now[..10]);
    let query = [("filter", "metric.type=\"compute.googleapis.com/instance/cpu/utilization\""), ("interval.startTime", &*start), ("interval.endTime", &*end),
        ("aggregation.alignmentPeriod", "86400s"), ("aggregation.perSeriesAligner", "ALIGN_MAX")];
    let cpu = get(k, "Read CPU peaks", &format!("https://monitoring.googleapis.com/v3/projects/{project}/timeSeries"), &query, None, false)?;
    let price_rows = k.sheet_rows("Read price list", &sheet, "Prices")?;
    let ledger_rows = k.sheet_rows("Read ledger", &sheet, "Ledger")?;

    let disks: Vec<Value> = scoped(&disk_reply, "disks").map(|d| json!({ "key": format!("disk/{}/{}", last(&d["zone"]), s(&d["name"])), "id": d["id"], "name": d["name"], "zone": last(&d["zone"]),
        "sizeGb": s(&d["sizeGb"]).parse::<i64>().unwrap_or(0), "type": last(&d["type"]), "status": d["status"], "users": list(&d["users"]).len(), "createdAt": d["creationTimestamp"],
        "lastDetachAt": d["lastDetachTimestamp"], "description": s(&d["description"]), "labels": or(&d["labels"], json!({})) })).collect();
    let addresses: Vec<Value> = scoped(&address_reply, "addresses").map(|a| {
        let region = if a["region"].is_null() { "global" } else { last(&a["region"]) };
        json!({ "key": format!("address/{region}/{}", s(&a["name"])), "id": a["id"], "name": a["name"], "region": region, "address": a["address"], "status": a["status"],
            "addressType": or(&a["addressType"], json!("EXTERNAL")), "users": list(&a["users"]).len(), "createdAt": a["creationTimestamp"], "labels": or(&a["labels"], json!({})) })
    }).collect();
    let vms: Vec<Value> = scoped(&vm_reply, "instances").map(|v| {
        let zone = last(&v["zone"]);
        let peaks: Vec<&Value> = list(&cpu["timeSeries"]).iter().filter(|x| x["resource"]["labels"]["instance_id"] == v["id"]).flat_map(|x| list(&x["points"])).map(|p| &p["value"]["doubleValue"]).collect();
        let keys: Vec<String> = list(&v["disks"]).iter().filter(|d| !d["source"].is_null()).map(|d| format!("disk/{zone}/{}", last(&d["source"]))).collect();
        json!({ "key": format!("vm/{zone}/{}", s(&v["name"])), "id": v["id"], "name": v["name"], "zone": zone, "status": v["status"], "createdAt": v["creationTimestamp"],
            "lastStopAt": v["lastStopTimestamp"], "labels": or(&v["labels"], json!({})), "diskKeys": keys, "cpuPeaks": peaks })
    }).collect();

    let mut incomplete = vec![];
    for (label, reply) in [("disks", &disk_reply), ("addresses", &address_reply), ("instances", &vm_reply), ("CPU", &cpu)] {
        let missing = list(&reply["unreachables"]).len();
        if missing > 0 { incomplete.push(format!("{label}: {missing} location(s) unreachable")); }
        if !reply["nextPageToken"].is_null() { incomplete.push(format!("{label}: more pages were not read")); }
    }
    let dns: Vec<Value> = list(&records["rrsets"]).iter().filter(|r| r["type"] == "A" || r["type"] == "AAAA")
        .flat_map(|r| list(&r["rrdatas"]).iter().map(move |ip| json!({ "ip": ip, "name": r["name"] }))).collect();
    let prices: adesk::Value = list(&price_rows).iter().filter(|r| !s(&r["key"]).is_empty()).filter_map(|r| {
        let price = r["monthlyUsd"].as_f64().or_else(|| r["monthlyUsd"].as_str().and_then(|t| t.parse().ok()))?;
        Some((s(&r["key"]).to_string(), json!(price)))
    }).collect::<serde_json::Map<_, _>>().into();
    let ledger: Vec<Value> = list(&ledger_rows).iter().filter(|r| !s(&r["resource"]).is_empty()).map(|r| json!({ "resource": r["resource"], "status": r["status"], "at": r["at"] })).collect();
    let mut settings = json!({});
    for (key, env, value) in DEFAULTS { settings[key] = k.setting_json(env, json!(value))?; }
    Ok(json!({ "now": now, "project": project, "disks": disks, "addresses": addresses, "vms": vms, "dns": dns,
        "dnsKnown": records["rrsets"].is_array() && records["nextPageToken"].is_null(), "prices": prices, "ledger": ledger, "incomplete": incomplete, "settings": settings }))
}

// Decide

fn money(n: &Value) -> String { n.as_f64().map_or("cost not estimated".into(), |n| format!("USD {n}/month")) }
fn line(f: &Value) -> String { format!("- {} {} ({}): {}, {}, owner: {}", s(&f["kind"]), s(&f["name"]), s(&f["place"]), s(&f["why"]), money(&f["monthlyUsd"]), s(&f["owner"])) }
fn owner(r: &Value) -> Value { or(&r["labels"]["owner"], json!("no owner label")) }

struct Judge<'a> { data: &'a Value, now: f64, findings: Vec<Value>, ready: Vec<Value>, waiting: usize }

impl<'a> Judge<'a> {
    fn cfg(&self, key: &str) -> f64 { self.data["settings"][key].as_f64().unwrap_or(0.0) }
    fn days(&self, at: &str) -> f64 { ((self.now - stamp(at)) / 86400.0).floor() }
    fn rows(&self, key: &Value, status: &str, since: &str) -> Vec<&'a Value> {
        list(&self.data["ledger"]).iter().filter(|r| r["resource"] == *key && r["status"] == status && stamp(s(&r["at"])) >= stamp(since)).collect()
    }
    fn kept(&self, r: &Value) -> bool { s(&r["labels"]["keep-until"]) >= &s(&self.data["now"])[..10] }
    fn disk_cost(&self, d: &Value) -> Option<f64> { Some(round(self.data["prices"][s(&d["type"])].as_f64()? * d["sizeGb"].as_f64()?, 2)) }
    fn add(&mut self, kind: &str, r: &Value, place: &str, why: String, cost: Value) {
        self.findings.push(json!({ "kind": kind, "key": r["key"], "name": r["name"], "place": place, "why": why, "monthlyUsd": cost, "owner": owner(r) }));
    }

    /// Report first, offer removal only after the grace period. A blocker means never remove it here.
    #[allow(clippy::too_many_arguments)]
    fn judge(&mut self, kind: &str, r: &Value, place: &str, since: &str, why: String, cost: Value, blocker: Option<String>) {
        let seen = self.rows(&r["key"], "noticed", since);
        if let Some(b) = blocker {
            if seen.is_empty() { self.add(kind, r, place, format!("{why}; {b}"), cost); }
            return;
        }
        if self.rows(&r["key"], "declined", since).iter().any(|x| self.days(s(&x["at"])) < self.cfg("declineDays")) { return; }
        let Some(first) = seen.iter().map(|x| s(&x["at"])).min() else { return self.add(kind, r, place, why, cost) };
        if self.days(first) < self.cfg("graceDays") { self.waiting += 1; return; }
        let snapshot = (kind == "disk").then(|| format!("idle-{}-{}", s(&r["id"]), since[..10].replace('-', "")));
        self.ready.push(json!({ "kind": kind, "key": r["key"], "id": r["id"], "name": r["name"], "place": place, "why": why, "monthlyUsd": cost, "owner": owner(r), "since": since, "snapshot": snapshot }));
    }

    fn disks(&mut self) {
        for d in list(&self.data["disks"]) {
            let since = d["lastDetachAt"].as_str().unwrap_or_else(|| s(&d["createdAt"]));
            if d["status"] != "READY" || d["users"].as_i64() > Some(0) || self.kept(d) || self.days(since) < self.cfg("minIdleDays") { continue; }
            let name = s(&d["name"]);
            let managed = name.starts_with("pvc-") || name.starts_with("gke-") || s(&d["description"]).contains("kubernetes.io");
            let why = format!("unattached for {} days", self.days(since));
            self.judge("disk", d, s(&d["zone"]), since, why, json!(self.disk_cost(d)), managed.then(|| "made by Kubernetes, so the cluster owner must remove it".into()));
        }
    }

    fn addresses(&mut self) {
        for a in list(&self.data["addresses"]) {
            let since = s(&a["createdAt"]);
            if a["status"] != "RESERVED" || a["addressType"] != "EXTERNAL" || a["users"].as_i64() > Some(0) || self.kept(a) || self.days(since) < self.cfg("minIdleDays") { continue; }
            let names: Vec<&str> = list(&self.data["dns"]).iter().filter(|r| r["ip"] == a["address"]).map(|r| s(&r["name"])).collect();
            let blocker = if !names.is_empty() { Some(format!("DNS name {} still points to it", names.join(", "))) }
                else { (self.data["dnsKnown"] != true).then(|| "DNS could not be checked".into()) };
            let why = format!("reserved and unused, created {} days ago", self.days(since));
            self.judge("address", a, s(&a["region"]), since, why, self.data["prices"]["address"].clone(), blocker);
        }
    }

    fn vms(&mut self) {
        for v in list(&self.data["vms"]) {
            if self.kept(v) || self.rows(&v["key"], "noticed", s(&v["createdAt"])).iter().any(|x| self.days(s(&x["at"])) < self.cfg("declineDays")) { continue; }
            let peaks: Vec<f64> = list(&v["cpuPeaks"]).iter().filter_map(Value::as_f64).collect();
            let stopped = v["lastStopAt"].as_str().map(|at| self.days(at));
            if let Some(days) = stopped.filter(|d| v["status"] == "TERMINATED" && *d >= self.cfg("stoppedDays")) {
                let costs: Option<Vec<f64>> = list(&v["diskKeys"]).iter().map(|key| list(&self.data["disks"]).iter().find(|d| d["key"] == *key).and_then(|d| self.disk_cost(d))).collect();
                let cost = costs.filter(|c| !c.is_empty()).map(|c| round(c.iter().sum(), 2));
                self.add("vm", v, s(&v["zone"]), format!("stopped for {days} days; its disks still bill"), json!(cost));
            } else if v["status"] == "RUNNING" && peaks.len() as f64 >= self.cfg("cpuMinDays") && peaks.iter().all(|p| p * 100.0 < self.cfg("cpuPeakPct")) {
                let top = peaks.iter().copied().fold(0.0, f64::max);
                self.add("vm", v, s(&v["zone"]), format!("CPU peak {}% over {} days", round(top * 100.0, 1), peaks.len()), Value::Null);
            }
        }
    }
}

fn run(data: Value) -> Result<Value> {
    let mut j = Judge { now: stamp(s(&data["now"])), data: &data, findings: vec![], ready: vec![], waiting: 0 };
    j.disks();
    j.addresses();
    j.vms();
    let Judge { findings, mut ready, mut waiting, .. } = j;
    let incomplete: Vec<&str> = list(&data["incomplete"]).iter().map(s).collect();
    let partial = !incomplete.is_empty();
    if partial { waiting += ready.len(); }
    let price = |r: &Value| r["monthlyUsd"].as_f64().unwrap_or(-1.0);
    ready.sort_by(|a, b| price(b).total_cmp(&price(a)).then_with(|| s(&a["key"]).cmp(s(&b["key"]))));
    let total_ready = ready.len();
    let cap = data["settings"]["maxPerRun"].as_u64().unwrap_or(0) as usize;
    let remove: Vec<Value> = if partial { vec![] } else { ready.into_iter().take(cap).collect() };
    let total = round(findings.iter().filter_map(|f| f["monthlyUsd"].as_f64()).sum(), 2);
    let project = s(&data["project"]);
    let mut message = vec![format!("Idle resources in {project}: {} new, {} ready to remove, {waiting} waiting. Known cost of the new ones: USD {total}/month.", findings.len(), remove.len())];
    message.extend(findings.iter().map(line));
    if partial { message.push(format!("Scan incomplete, so nothing will be removed: {}.", incomplete.join("; "))); }
    let vms: Vec<&Value> = findings.iter().filter(|f| f["kind"] == "vm").collect();
    let new_rows: Vec<Value> = findings.iter().map(|f| json!({ "resource": f["key"], "kind": f["kind"], "name": f["name"], "status": "noticed", "monthlyUsd": f["monthlyUsd"], "at": data["now"] })).collect();
    let mut approval = vec!["Remove these idle resources? Each disk is snapshotted first. A released IP address may not be available again.".to_string()];
    approval.extend(remove.iter().map(line));
    Ok(json!({ "status": if partial { "partial" } else { "ok" }, "report": !findings.is_empty() || partial, "waiting": waiting,
        "deferred": if partial { 0 } else { total_ready - remove.len() }, "message": message.join("\n"), "vmText": vms.iter().map(|f| line(f)).collect::<Vec<_>>().join("\n"),
        "vms": vms, "newRows": new_rows, "approvalText": approval.join("\n"), "remove": remove, "findings": findings }))
}

// Act

fn row(r: &Value, status: &str, at: &Value) -> Value { json!({ "resource": r["key"], "kind": r["kind"], "name": r["name"], "status": status, "monthlyUsd": r["monthlyUsd"], "at": at }) }
fn disk_url(base: &str, d: &Value) -> String { format!("{base}/zones/{}/disks/{}", s(&d["place"]), s(&d["name"])) }
fn address_url(base: &str, a: &Value) -> String { format!("{base}/regions/{}/addresses/{}", s(&a["place"]), s(&a["name"])) }

fn remove_disks(k: &mut Kit, input: &Value, disks: &[&Value], channel: &str) -> Result<()> {
    let (base, sheet) = (format!("{COMPUTE}{}", s(&input["project"])), sheet_id(k));
    let mut free = vec![];
    for (i, d) in disks.iter().enumerate() {
        let now = get(k, "Recheck disks", &disk_url(&base, d), &[], Some(i), true)?;
        let since = if now["lastDetachTimestamp"].is_null() { &now["creationTimestamp"] } else { &now["lastDetachTimestamp"] };
        if list(&now["users"]).is_empty() && now["status"] == "READY" && *since == d["since"] { free.push(*d); }
    }
    for d in &free {
        let body = json!({ "name": d["snapshot"], "labels": { "created-by": "idle-finder" } });
        // It may exist from an earlier run; the read below decides.
        if let Err(e) = k.send("Snapshot disks", "POST", &(disk_url(&base, d) + "/createSnapshot"), Req { body: Some(body), auth: AUTH, ..Default::default() }) { eprintln!("Snapshot disks: {e}"); }
    }
    let mut verified = vec![];
    for (i, d) in free.iter().enumerate() {
        let snap = get(k, "Read snapshots", &format!("{base}/global/snapshots/{}", s(&d["snapshot"])), &[], Some(i), true)?;
        let ours = s(&snap["sourceDisk"]).ends_with(&format!("/zones/{}/disks/{}", s(&d["place"]), s(&d["name"])));
        verified.push((*d, snap["status"] == "READY" && ours));
    }
    for (d, _) in verified.iter().filter(|v| !v.1) {
        k.slack("Report kept disk", channel, &format!("Kept disk {} ({}): snapshot {} is not ready, so nothing was deleted. The next run tries again.", s(&d["name"]), s(&d["place"]), s(&d["snapshot"])))?;
    }
    for (d, _) in verified.iter().filter(|v| v.1) {
        k.send("Delete disk", "DELETE", &disk_url(&base, d), Req { auth: AUTH, ..Default::default() })?;
        k.sheet_append("Record removed disks", &sheet, "Ledger", &COLUMNS, &[row(d, "removed", &input["now"])])?;
        k.slack("Announce removal", channel, &format!("Deleted disk {} ({}). To restore it, create a disk from snapshot {}.", s(&d["name"]), s(&d["place"]), s(&d["snapshot"])))?;
    }
    Ok(())
}

fn release_addresses(k: &mut Kit, input: &Value, addresses: &[&Value]) -> Result<()> {
    let (base, sheet) = (format!("{COMPUTE}{}", s(&input["project"])), sheet_id(k));
    let mut free = vec![];
    for (i, a) in addresses.iter().enumerate() {
        let now = get(k, "Recheck addresses", &address_url(&base, a), &[], Some(i), true)?;
        if now["status"] == "RESERVED" && list(&now["users"]).is_empty() { free.push(*a); }
    }
    for a in free {
        k.send("Release address", "DELETE", &address_url(&base, a), Req { auth: AUTH, ..Default::default() })?;
        k.sheet_append("Record released addresses", &sheet, "Ledger", &COLUMNS, &[row(a, "removed", &input["now"])])?;
    }
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#cloud-hygiene");
    let sheet = sheet_id(k);
    if out["report"] == true {
        k.slack("Post findings", &channel, s(&out["message"]))?;
        k.sheet_append("Record findings", &sheet, "Ledger", &COLUMNS, list(&out["newRows"]))?;
        if !list(&out["vms"]).is_empty() {
            let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
            let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
                "summary": format!("Review idle VMs in {}", s(&input["project"])), "description": out["vmText"] } });
            k.send("Open rightsizing ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
        }
    }
    let remove = list(&out["remove"]);
    if remove.is_empty() { return Ok(()); }
    if !k.approval("Ask for approval", &channel, s(&out["approvalText"]))? {
        let rows: Vec<Value> = remove.iter().map(|r| row(r, "declined", &input["now"])).collect();
        k.sheet_append("Record declined", &sheet, "Ledger", &COLUMNS, &rows)?;
        return Ok(());
    }
    let of = |kind: &str| remove.iter().filter(|r| r["kind"] == kind).collect::<Vec<_>>();
    remove_disks(k, input, &of("disk"), &channel)?;
    release_addresses(k, input, &of("address"))
}

adesk::automation!(build_input, run, act);
