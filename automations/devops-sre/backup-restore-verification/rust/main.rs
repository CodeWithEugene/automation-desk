//! Backup restore verification for DigitalOcean managed PostgreSQL. See ../README.md.
use adesk::chrono::{DateTime, Utc};
use adesk::{json, round, Kit, Req, Result, Value};
use serde::{Deserialize, Serialize};
use std::{env, thread, time::Duration};

const API: &str = "https://api.digitalocean.com/v2/databases";
const AUTH: Option<&str> = Some("bearer:DIGITALOCEAN_TOKEN");
const COPIES: &[(&str, &str)] = &[("tag_name", "restore-drill")];
const HISTORY: &str = r#"SELECT to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "startedAt", status, to_char(backup_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "backupAt", copy_id AS "copyId"
FROM restore_drills WHERE cluster_id = $1 AND status <> 'skipped' ORDER BY started_at DESC LIMIT 20"#;
const SKIPPED: &str = "INSERT INTO restore_drills (cluster_id, started_at, status, backup_at) VALUES ($1, $2::timestamptz, 'skipped', $3::timestamptz) RETURNING id";
const MEASURE: &str = r#"WITH wanted AS (SELECT name, "timeColumn", to_regclass(name) AS rel FROM jsonb_to_recordset($1::jsonb) AS t(name text, "timeColumn" text)),
ours AS (SELECT oid FROM pg_namespace WHERE nspname <> 'information_schema' AND nspname !~ '^pg_')
SELECT 'table' AS kind, w.name, (xpath('/row/n/text()', q.x))[1]::text::float8 AS count, (xpath('/row/newest/text()', q.x))[1]::text AS newest
FROM wanted w LEFT JOIN LATERAL (SELECT query_to_xml(format('SELECT count(*) AS n, to_char(max(%1$I) AT TIME ZONE ''UTC'', ''YYYY-MM-DD"T"HH24:MI:SS"Z"'') AS newest FROM %2$s WHERE %1$I <= %3$L::timestamptz', w."timeColumn", w.rel, $2::text), false, true, '') AS x WHERE w.rel IS NOT NULL) q ON true
UNION ALL SELECT 'objects', 'tables', count(*)::float8, NULL FROM pg_class WHERE relkind IN ('r', 'p') AND relnamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'indexes', count(*)::float8, NULL FROM pg_class WHERE relkind IN ('i', 'I') AND relnamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'constraints', count(*)::float8, NULL FROM pg_constraint WHERE connamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'functions', count(*)::float8, NULL FROM pg_proc WHERE pronamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'invalid indexes', count(*)::float8, NULL FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE NOT i.indisvalid AND c.relnamespace IN (SELECT oid FROM ours)"#;
const SAVE: &str = r#"INSERT INTO restore_drills (cluster_id, started_at, status, backup_at, backup_age_hours, restore_minutes, copy_id, findings, tables)
SELECT "clusterId", "startedAt", status, "backupAt", "backupAgeHours", "restoreMinutes", "copyId", findings, tables
FROM jsonb_to_record($1::jsonb) AS r("clusterId" text, "startedAt" timestamptz, status text, "backupAt" timestamptz, "backupAgeHours" numeric, "restoreMinutes" numeric, "copyId" text, findings jsonb, tables jsonb)
RETURNING id"#;

#[derive(Deserialize)]
struct Input { now: String, cluster: Cluster, backup: Option<Backup>, earlier: Vec<Drill>, leftovers: Vec<Leftover>, restore: Option<Restore>, source: Vec<Measure>, restored: Vec<Measure>, settings: Settings }

#[derive(Deserialize)]
struct Cluster { name: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backup { created_at: String, size_gb: f64, previous_size_gb: Option<f64>, already_tested: bool }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Drill { started_at: String, status: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Leftover { name: String, created_at: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Restore { copy_id: String, online: bool, minutes: f64 }

#[derive(Deserialize)]
struct Measure { kind: String, name: String, count: Option<f64>, newest: Option<String> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings { rpo_hours: f64, rto_minutes: f64, min_size_pct: f64, max_row_gap_pct: f64, max_lag_minutes: f64, escalate_after: usize, tables: Vec<Table> }

#[derive(Deserialize)]
struct Table { name: String }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row { name: String, source_rows: Option<f64>, restored_rows: Option<f64>, gap_pct: Option<f64> }

#[derive(Serialize)]
struct Finding { level: &'static str, text: String }

fn fail(text: String) -> Finding { Finding { level: "fail", text } }
fn warn(text: String) -> Finding { Finding { level: "warn", text } }

// Collect

fn text(v: &Value) -> Result<&str> { v.as_str().ok_or_else(|| "Expected text in an API answer".into()) }
fn channel(k: &Kit) -> String { k.setting("SLACK_CHANNEL", "#database") }
fn minutes(from: &str, to: &str) -> Result<f64> { Ok((DateTime::parse_from_rfc3339(to)? - DateTime::parse_from_rfc3339(from)?).num_milliseconds() as f64 / 60000.0) }
fn iso(v: &Value) -> Result<String> { Ok(DateTime::parse_from_rfc3339(text(v)?)?.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string()) }
fn copy_name(source: &str, now: &str) -> String { format!("restore-drill-{source}-{}", now[..10].replace('-', "")).chars().take(60).collect() }

fn wait(k: &Kit, name: &str, default: u64) -> Result<()> {
    if k.live { thread::sleep(Duration::from_secs(60 * k.setting_json(name, json!(default))?.as_u64().ok_or("Waits are whole minutes")?)); }
    Ok(())
}

fn get(k: &mut Kit, step: &str, url: &str, query: &[(&str, &str)]) -> Result<Value> { k.fetch(step, "GET", url, Req { query, auth: AUTH, ..Default::default() }) }

/// Run the comparison query on another database. The kit reads DATABASE_URL, so point it there for one call.
fn measure(k: &mut Kit, step: &str, url: &str, params: &[Value]) -> Result<Value> {
    let home = env::var("DATABASE_URL").ok();
    if k.live { env::set_var("DATABASE_URL", url); }
    let rows = k.sql_rows(step, MEASURE, params);
    if let Some(home) = home { env::set_var("DATABASE_URL", home); }
    rows
}

fn delete_copy(k: &mut Kit, id: &str, name: &str, source_id: &str) -> Result<()> {
    if !name.starts_with("restore-drill-") || id == source_id { return Err(format!("Refusing to delete {name}").into()); }
    k.send("Delete copy", "DELETE", &format!("{API}/{id}"), Req { auth: AUTH, ..Default::default() })?;
    wait(k, "DELETE_WAIT_MINUTES", 2)?;
    let left = get(k, "List remaining copies", API, COPIES)?;
    if left["databases"].as_array().into_iter().flatten().any(|d| d["id"] == id) {
        let channel = channel(k);
        k.slack("Warn about copy", &channel, &format!(":warning: {name} was deleted but is still listed. Check it by hand, because it holds production data."))?;
    }
    Ok(())
}

fn ask_to_delete(k: &mut Kit, id: &str, name: &str, source_id: &str) -> Result<()> {
    let channel = channel(k);
    if k.approval("Ask to delete copy", &channel, &format!("The failed copy {name} is still running, so you can look into it. It holds production data and costs money.\n\nDelete it now?"))? {
        return delete_copy(k, id, name, source_id);
    }
    k.slack("Say it stays", &channel, &format!("The copy {name} stays. Delete it by hand when you are done."))?;
    Ok(())
}

/// Create a one-node cluster from the backup that only the runner can reach, and wait until it is online.
fn restore_copy(k: &mut Kit, source: &Value, backup: &Value, now: &str) -> Result<(Value, Value)> {
    let body = json!({ "name": copy_name(text(&source["name"])?, now), "engine": source["engine"], "version": source["version"], "region": source["region"], "size": source["size"],
        "storage_size_mib": source["storage_size_mib"], "num_nodes": 1, "tags": ["restore-drill"], "rules": [{ "type": "ip_addr", "value": k.setting("RUNNER_IP", "203.0.113.10") }],
        "backup_restore": { "database_name": source["name"], "backup_created_at": backup["created_at"] } });
    let created = k.send("Create test copy", "POST", API, Req { body: Some(body), auth: AUTH, ..Default::default() })?["database"].clone();
    let url = format!("{API}/{}", text(&created["id"])?);
    wait(k, "FIRST_WAIT_MINUTES", 20)?;
    let mut copy = get(k, "Check copy", &url, &[])?["database"].clone();
    if copy["status"] != "online" {
        wait(k, "SECOND_WAIT_MINUTES", 40)?;
        copy = get(k, "Check copy again", &url, &[])?["database"].clone();
    }
    let restore = json!({ "copyId": copy["id"], "online": copy["status"] == "online", "minutes": minutes(text(&created["created_at"])?, &k.now())?.floor() });
    Ok((copy, restore))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let (now, id) = (k.now(), k.setting("CLUSTER_ID", "9cc10173-e9ea-4176-9dbc-a4cee4c4ff30"));
    let earlier = k.sql_rows("Read earlier drills", HISTORY, &[json!(id)])?.as_array().cloned().unwrap_or_default();
    let mut backups = get(k, "List backups", &format!("{API}/{id}/backups"), &[])?["backups"].as_array().cloned().ok_or("No list of backups in the answer")?;
    for b in &mut backups { b["at"] = json!(iso(&b["created_at"])?); }
    backups.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    let source = get(k, "Read source cluster", &format!("{API}/{id}"), &[])?["database"].clone();
    let old = get(k, "Find old copies", API, COPIES)?["databases"].as_array().cloned().unwrap_or_default();
    let tables = k.setting_json("TABLES", json!([{ "name": "public.orders", "timeColumn": "created_at" }, { "name": "public.customers", "timeColumn": "created_at" }, { "name": "public.payments", "timeColumn": "paid_at" }]))?;
    let settings = json!({ "rpoHours": k.setting_json("RPO_HOURS", json!(26))?, "rtoMinutes": k.setting_json("RTO_MINUTES", json!(60))?, "minSizePct": k.setting_json("MIN_SIZE_PCT", json!(70))?,
        "maxRowGapPct": k.setting_json("MAX_ROW_GAP_PCT", json!(0.5))?, "maxLagMinutes": k.setting_json("MAX_LAG_MINUTES", json!(60))?, "escalateAfter": k.setting_json("ESCALATE_AFTER", json!(2))?, "tables": tables });

    let (mut backup, mut restore, mut measured) = (Value::Null, Value::Null, (json!([]), json!([])));
    if let Some(latest) = backups.first() {
        let at = text(&latest["at"])?;
        let tested = earlier.iter().find(|d| d["backupAt"] == at);
        backup = json!({ "createdAt": at, "sizeGb": latest["size_gigabytes"], "previousSizeGb": backups.get(1).map(|b| &b["size_gigabytes"]), "alreadyTested": tested.is_some() });
        // A tested backup is skipped only while it is fresh. If no newer one appeared in time, that is the finding.
        if let Some(drill) = tested {
            if minutes(at, &now)? <= settings["rpoHours"].as_f64().ok_or("RPO_HOURS is not a number")? * 60.0 {
                match old.iter().find(|d| d["id"] == drill["copyId"]) {
                    Some(copy) if drill["status"] == "fail" => ask_to_delete(k, text(&copy["id"])?, text(&copy["name"])?, &id)?, // a rerun with --approve or --reject lands here
                    _ => { k.sql_write("Log skipped drill", SKIPPED, &[json!(id), json!(now), json!(at)])?; }
                }
                k.stop(&format!("The backup from {at} is already tested"));
            }
        } else {
            let (copy, result) = restore_copy(k, &source, latest, &now)?;
            if result["online"] == true {
                let c = &copy["connection"];
                let url = format!("host={} port={} user={} password={} dbname={} sslmode=require", text(&c["host"])?, c["port"], text(&c["user"])?, text(&c["password"])?, k.setting("DATABASE_NAME", "shop"));
                let params = [settings["tables"].clone(), json!(at)];
                measured.0 = measure(k, "Measure source", &env::var("SOURCE_DATABASE_URL").unwrap_or_default(), &params)?;
                measured.1 = measure(k, "Measure copy", &url, &params)?;
            }
            restore = result;
        }
    }
    let leftovers = old.iter().map(|d| Ok(json!({ "name": d["name"], "createdAt": iso(&d["created_at"])? }))).collect::<Result<Vec<_>>>()?;
    Ok(json!({ "now": now, "cluster": { "id": source["id"], "name": source["name"] }, "backup": backup, "earlier": earlier.iter().map(|d| json!({ "startedAt": d["startedAt"], "status": d["status"] })).collect::<Vec<_>>(),
        "leftovers": leftovers, "restore": restore, "source": measured.0, "restored": measured.1, "settings": settings }))
}

// Decide

fn check_backup(backup: &Backup, age: f64, cfg: &Settings) -> Vec<Finding> {
    let mut found = vec![];
    if age > cfg.rpo_hours { found.push(fail(format!("The newest backup is {age} h old (limit {} h)", cfg.rpo_hours))); }
    if let Some(before) = backup.previous_size_gb.filter(|b| *b > 0.0) {
        let share = round(backup.size_gb / before * 100.0, 0);
        if share < cfg.min_size_pct { found.push(warn(format!("The backup is only {share}% of the size of the one before (limit {}%)", cfg.min_size_pct))); }
    }
    if backup.already_tested { found.push(warn("This backup was tested in an earlier drill, so no new copy was made".into())); }
    found
}

/// Compares one table. The source was counted only up to the time of the backup, so both sides describe the same moment.
fn check_table(name: &str, source: Option<&Measure>, restored: Option<&Measure>, cfg: &Settings) -> Result<(Row, Option<Finding>)> {
    let mut row = Row { name: name.into(), source_rows: source.and_then(|r| r.count), restored_rows: restored.and_then(|r| r.count), gap_pct: None };
    let Some(want) = row.source_rows else { return Ok((row, Some(warn(format!("{name} is not in the source. Check the table list"))))) };
    let Some(got) = row.restored_rows else { return Ok((row, Some(fail(format!("{name} is missing from the copy"))))) };
    if want > 0.0 { row.gap_pct = Some(round((want - got) / want * 100.0, 2)); }
    let gap = row.gap_pct.unwrap_or(0.0);
    if want > 0.0 && got == 0.0 { return Ok((row, Some(fail(format!("{name} is empty in the copy, but the source has {want} rows"))))); }
    if gap > cfg.max_row_gap_pct { return Ok((row, Some(fail(format!("{name} lacks {gap}% of its rows ({got} of {want})"))))); }
    let late = match (source.and_then(|r| r.newest.as_ref()), restored.and_then(|r| r.newest.as_ref())) { (Some(s), Some(r)) => minutes(r, s)?.floor(), _ => 0.0 };
    if late > cfg.max_lag_minutes { return Ok((row, Some(fail(format!("{name}: the newest row in the copy is {late} min older than in the source"))))); }
    if gap < -cfg.max_row_gap_pct { return Ok((row, Some(warn(format!("{name} has {}% more rows than the source has for that time. Rows were probably deleted since", -gap))))); }
    Ok((row, None))
}

fn check_objects(source: &[Measure], restored: &[Measure]) -> Vec<Finding> {
    source.iter().filter(|r| r.kind == "objects").filter_map(|r| {
        let count = r.count.unwrap_or(0.0);
        let got = restored.iter().find(|c| c.kind == r.kind && c.name == r.name).and_then(|c| c.count).unwrap_or(0.0);
        if r.name == "invalid indexes" { return (got > count).then(|| warn(format!("The copy has {got} invalid index(es), the source {count}"))); }
        (got < count).then(|| warn(format!("Only {got} of {count} {} are in the copy", r.name)))
    }).collect()
}

fn run(data: Value) -> Result<Value> {
    let d: Input = serde_json::from_value(data)?;
    let cfg = &d.settings;
    let age = d.backup.as_ref().map(|b| minutes(&b.created_at, &d.now)).transpose()?.map(|m| round(m / 60.0, 1));
    let mut findings = match (&d.backup, age) { (Some(b), Some(age)) => check_backup(b, age, cfg), _ => vec![fail("There is no backup to restore".into())] };
    let mut tables = vec![];
    if let Some(r) = d.restore.as_ref().filter(|r| !r.online) { findings.push(fail(format!("The copy was not usable after {} min", r.minutes))); }
    let online = d.restore.as_ref().filter(|r| r.online);
    if let Some(r) = online {
        if r.minutes > cfg.rto_minutes { findings.push(warn(format!("The copy was seen ready after {} min (target {} min)", r.minutes, cfg.rto_minutes))); }
        for t in &cfg.tables {
            let pick = |rows: &'_ [Measure]| rows.iter().position(|r| r.kind == "table" && r.name == t.name);
            let (row, finding) = check_table(&t.name, pick(&d.source).map(|i| &d.source[i]), pick(&d.restored).map(|i| &d.restored[i]), cfg)?;
            tables.push(row);
            findings.extend(finding);
        }
        findings.extend(check_objects(&d.source, &d.restored));
    }

    let status = if findings.iter().any(|f| f.level == "fail") { "fail" } else if findings.is_empty() { "pass" } else { "degraded" };
    let last_good = d.earlier.iter().position(|e| e.status != "fail");
    let in_row = if status == "fail" { 1 + last_good.unwrap_or(d.earlier.len()) } else { 0 };

    let title = match status { "pass" => "passed", "degraded" => "passed with warnings", _ => "FAILED" };
    let mut lines = vec![format!("Restore drill for {} {title}.", d.cluster.name)];
    if let (Some(b), Some(age)) = (&d.backup, age) { lines.push(format!("Backup from {}, {age} h old, {} GB.", b.created_at, b.size_gb)); }
    if let Some(r) = online { lines.push(format!("Copy ready within {} min. {} table(s) compared.", r.minutes, tables.len())); }
    if in_row > 1 { lines.push(format!("This is failure {in_row} in a row.")); }
    if status == "fail" { lines.push(last_good.map_or("No earlier drill on record has worked.".into(), |i| format!("Last drill that worked: {}.", d.earlier[i].started_at))); }
    lines.extend(findings.iter().map(|f| format!("- {}: {}", if f.level == "fail" { "Problem" } else { "Warning" }, f.text)));
    if !d.leftovers.is_empty() {
        let names: Vec<String> = d.leftovers.iter().map(|c| format!("{} (since {})", c.name, &c.created_at[..10])).collect();
        lines.push(format!("Old test copies still cost money: {}. Delete them by hand.", names.join(", ")));
    }
    Ok(json!({ "status": status, "backupAgeHours": age, "restoreMinutes": online.map(|r| r.minutes), "failuresInRow": in_row, "escalate": in_row >= cfg.escalate_after,
        "copyId": d.restore.as_ref().map(|r| &r.copy_id), "findings": findings, "tables": tables, "message": lines.join("\n") }))
}

// Act

fn act(k: &mut Kit, data: &Value, out: &Value) -> Result<()> {
    let (id, name, now) = (text(&data["cluster"]["id"])?, text(&data["cluster"]["name"])?, text(&data["now"])?);
    let (status, message, channel) = (text(&out["status"])?, text(&out["message"])?, channel(k));
    // Evidence is kept before anyone is asked anything.
    k.sql_write("Save drill", SAVE, &[json!({ "clusterId": id, "startedAt": now, "status": status, "backupAt": data["backup"]["createdAt"], "backupAgeHours": out["backupAgeHours"], "restoreMinutes": out["restoreMinutes"],
        "copyId": out["copyId"], "findings": out["findings"], "tables": out["tables"] })])?;
    k.slack("Post result", &channel, message)?;
    if status != "pass" {
        let url = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
        let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
            "summary": format!("Restore drill for {name}: {status}"), "description": message } });
        k.send("Open ticket", "POST", &url, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    }
    if status == "fail" {
        let to = k.setting("OWNER_EMAIL", "database-owner@example.com");
        k.gmail("Email data owner", &to, &format!("Backup of {name} could not be verified"), message)?;
    }
    if out["escalate"] == true {
        let leads = k.setting("ESCALATION_CHANNEL", "#engineering-leads");
        k.slack("Escalate", &leads, &format!(":rotating_light: {message}"))?;
    }
    if let Some(copy) = out["copyId"].as_str() {
        let copy_name = copy_name(name, now);
        if status == "fail" { ask_to_delete(k, copy, &copy_name, id)?; } else { delete_copy(k, copy, &copy_name, id)?; }
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
