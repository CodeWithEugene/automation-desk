"""Backup restore verification for DigitalOcean managed PostgreSQL. See ../README.md."""
import math
import os
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

API = "https://api.digitalocean.com/v2/databases"
AUTH = "bearer:DIGITALOCEAN_TOKEN"
TABLES = [{"name": "public.orders", "timeColumn": "created_at"}, {"name": "public.customers", "timeColumn": "created_at"}, {"name": "public.payments", "timeColumn": "paid_at"}]
LIMITS = {"rpoHours": ("RPO_HOURS", 26), "rtoMinutes": ("RTO_MINUTES", 60), "minSizePct": ("MIN_SIZE_PCT", 70), "maxRowGapPct": ("MAX_ROW_GAP_PCT", 0.5), "maxLagMinutes": ("MAX_LAG_MINUTES", 60),
          "escalateAfter": ("ESCALATE_AFTER", 2), "tables": ("TABLES", TABLES)}
HISTORY = """SELECT to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "startedAt", status, to_char(backup_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "backupAt", copy_id AS "copyId"
FROM restore_drills WHERE cluster_id = $1 AND status <> 'skipped' ORDER BY started_at DESC LIMIT 20"""
SKIPPED = "INSERT INTO restore_drills (cluster_id, started_at, status, backup_at) VALUES ($1, $2::timestamptz, 'skipped', $3::timestamptz) RETURNING id"
MEASURE = """WITH wanted AS (SELECT name, "timeColumn", to_regclass(name) AS rel FROM jsonb_to_recordset($1::jsonb) AS t(name text, "timeColumn" text)),
ours AS (SELECT oid FROM pg_namespace WHERE nspname <> 'information_schema' AND nspname !~ '^pg_')
SELECT 'table' AS kind, w.name, (xpath('/row/n/text()', q.x))[1]::text::float8 AS count, (xpath('/row/newest/text()', q.x))[1]::text AS newest
FROM wanted w LEFT JOIN LATERAL (SELECT query_to_xml(format('SELECT count(*) AS n, to_char(max(%1$I) AT TIME ZONE ''UTC'', ''YYYY-MM-DD"T"HH24:MI:SS"Z"'') AS newest FROM %2$s WHERE %1$I <= %3$L::timestamptz', w."timeColumn", w.rel, $2::text), false, true, '') AS x WHERE w.rel IS NOT NULL) q ON true
UNION ALL SELECT 'objects', 'tables', count(*)::float8, NULL FROM pg_class WHERE relkind IN ('r', 'p') AND relnamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'indexes', count(*)::float8, NULL FROM pg_class WHERE relkind IN ('i', 'I') AND relnamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'constraints', count(*)::float8, NULL FROM pg_constraint WHERE connamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'functions', count(*)::float8, NULL FROM pg_proc WHERE pronamespace IN (SELECT oid FROM ours)
UNION ALL SELECT 'objects', 'invalid indexes', count(*)::float8, NULL FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE NOT i.indisvalid AND c.relnamespace IN (SELECT oid FROM ours)"""
SAVE = """INSERT INTO restore_drills (cluster_id, started_at, status, backup_at, backup_age_hours, restore_minutes, copy_id, findings, tables)
SELECT "clusterId", "startedAt", status, "backupAt", "backupAgeHours", "restoreMinutes", "copyId", findings, tables
FROM jsonb_to_record($1::jsonb) AS r("clusterId" text, "startedAt" timestamptz, status text, "backupAt" timestamptz, "backupAgeHours" numeric, "restoreMinutes" numeric, "copyId" text, findings jsonb, tables jsonb)
RETURNING id"""


# Collect

def channel(k): return k.setting("SLACK_CHANNEL", "#database")
def minutes(start, end): return (datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds() / 60
def iso(s): return datetime.fromisoformat(s).astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def wait(k, name, default):
    if k.live: time.sleep(60 * k.setting(name, default))


def measure(k, step, url, tables, cutoff):
    """Run the comparison query on another database. The kit reads DATABASE_URL, so point it there for one call."""
    home = os.environ.get("DATABASE_URL")
    if k.live: os.environ["DATABASE_URL"] = url
    try: return k.sql_rows(step, MEASURE, [tables, cutoff])
    finally:
        if home is not None: os.environ["DATABASE_URL"] = home


def delete_copy(k, copy_id, name, source_id):
    if not name.startswith("restore-drill-") or copy_id == source_id: raise RuntimeError(f"Refusing to delete {name}")
    k.send("Delete copy", "DELETE", f"{API}/{copy_id}", auth=AUTH)
    wait(k, "DELETE_WAIT_MINUTES", 2)
    left = k.fetch("List remaining copies", "GET", API, query={"tag_name": "restore-drill"}, auth=AUTH)
    if any(d["id"] == copy_id for d in left.get("databases") or []):
        k.slack("Warn about copy", channel(k), f":warning: {name} was deleted but is still listed. Check it by hand, because it holds production data.")


def ask_to_delete(k, copy_id, name, source_id):
    if k.approval("Ask to delete copy", channel(k), f"The failed copy {name} is still running, so you can look into it. It holds production data and costs money.\n\nDelete it now?"):
        return delete_copy(k, copy_id, name, source_id)
    k.slack("Say it stays", channel(k), f"The copy {name} stays. Delete it by hand when you are done.")


def restore_copy(k, source, backup, now):
    """Create a one-node cluster from the backup that only the runner can reach, and wait until it is online."""
    created = k.send("Create test copy", "POST", API, {
        "name": f"restore-drill-{source['name']}-{now[:10].replace('-', '')}"[:60], "engine": source["engine"], "version": source["version"], "region": source["region"], "size": source["size"],
        "storage_size_mib": source["storage_size_mib"], "num_nodes": 1, "tags": ["restore-drill"], "rules": [{"type": "ip_addr", "value": k.setting("RUNNER_IP", "203.0.113.10")}],
        "backup_restore": {"database_name": source["name"], "backup_created_at": backup["created_at"]}}, auth=AUTH)["database"]
    wait(k, "FIRST_WAIT_MINUTES", 20)
    copy = k.fetch("Check copy", "GET", f"{API}/{created['id']}", auth=AUTH)["database"]
    if copy["status"] != "online":
        wait(k, "SECOND_WAIT_MINUTES", 40)
        copy = k.fetch("Check copy again", "GET", f"{API}/{created['id']}", auth=AUTH)["database"]
    return copy, {"copyId": copy["id"], "online": copy["status"] == "online", "minutes": math.floor(minutes(created["created_at"], k.now()))}


def build_input(k):
    now, cluster_id = k.now(), k.setting("CLUSTER_ID", "9cc10173-e9ea-4176-9dbc-a4cee4c4ff30")
    earlier = k.sql_rows("Read earlier drills", HISTORY, [cluster_id])
    backups = sorted(k.fetch("List backups", "GET", f"{API}/{cluster_id}/backups", auth=AUTH)["backups"], key=lambda b: iso(b["created_at"]), reverse=True)
    source = k.fetch("Read source cluster", "GET", f"{API}/{cluster_id}", auth=AUTH)["database"]
    old = k.fetch("Find old copies", "GET", API, query={"tag_name": "restore-drill"}, auth=AUTH).get("databases") or []
    settings = {name: k.setting(*where) for name, where in LIMITS.items()}

    latest, backup, tested = backups[0] if backups else None, None, None
    if latest:
        at = iso(latest["created_at"])
        tested = next((d for d in earlier if d["backupAt"] == at), None)
        backup = {"createdAt": at, "sizeGb": latest["size_gigabytes"], "previousSizeGb": backups[1]["size_gigabytes"] if len(backups) > 1 else None, "alreadyTested": bool(tested)}
        # A tested backup is skipped only while it is fresh. If no newer one appeared in time, that is the finding.
        if tested and minutes(at, now) <= settings["rpoHours"] * 60:
            copy = next((d for d in old if d["id"] == tested["copyId"]), None)
            if tested["status"] == "fail" and copy: ask_to_delete(k, copy["id"], copy["name"], cluster_id)  # a rerun with --approve or --reject lands here
            else: k.sql_write("Log skipped drill", SKIPPED, [cluster_id, now, at])
            k.stop(f"The backup from {at} is already tested")

    restore, measured = None, {"source": [], "restored": []}
    if latest and not tested:
        copy, restore = restore_copy(k, source, latest, now)
        if restore["online"]:
            c = copy["connection"]
            url = f"host={c['host']} port={c['port']} user={c['user']} password={c['password']} dbname={k.setting('DATABASE_NAME', 'shop')} sslmode=require"
            measured = {"source": measure(k, "Measure source", os.environ.get("SOURCE_DATABASE_URL", ""), settings["tables"], backup["createdAt"]),
                        "restored": measure(k, "Measure copy", url, settings["tables"], backup["createdAt"])}
    return {"now": now, "cluster": {"id": source["id"], "name": source["name"]}, "backup": backup, "earlier": [{"startedAt": d["startedAt"], "status": d["status"]} for d in earlier],
            "leftovers": [{"name": d["name"], "createdAt": iso(d["created_at"])} for d in old], "restore": restore, **measured, "settings": settings}


# Decide

def check_backup(now, backup, cfg):
    if not backup: return [("fail", "There is no backup to restore")]
    found, age = [], rnd(minutes(backup["createdAt"], now) / 60, 1)
    if age > cfg["rpoHours"]: found.append(("fail", f"The newest backup is {num(age)} h old (limit {num(cfg['rpoHours'])} h)"))
    if (backup["previousSizeGb"] or 0) > 0:
        share = rnd(backup["sizeGb"] / backup["previousSizeGb"] * 100)
        if share < cfg["minSizePct"]: found.append(("warn", f"The backup is only {share}% of the size of the one before (limit {num(cfg['minSizePct'])}%)"))
    if backup["alreadyTested"]: found.append(("warn", "This backup was tested in an earlier drill, so no new copy was made"))
    return found


def check_table(name, source, restored, cfg):
    """Compare one table. The source was counted only up to the time of the backup, so both sides describe the same moment."""
    want, got = (r["count"] if r else None for r in (source, restored))
    row = {"name": name, "sourceRows": want, "restoredRows": got, "gapPct": None}
    if want is None: return row, ("warn", f"{name} is not in the source. Check the table list")
    if got is None: return row, ("fail", f"{name} is missing from the copy")
    gap = 0
    if want > 0: row["gapPct"] = gap = rnd((want - got) / want * 100, 2)
    if want > 0 and got == 0: return row, ("fail", f"{name} is empty in the copy, but the source has {num(want)} rows")
    if gap > cfg["maxRowGapPct"]: return row, ("fail", f"{name} lacks {num(gap)}% of its rows ({num(got)} of {num(want)})")
    late = math.floor(minutes(restored["newest"], source["newest"])) if source["newest"] and restored["newest"] else 0
    if late > cfg["maxLagMinutes"]: return row, ("fail", f"{name}: the newest row in the copy is {late} min older than in the source")
    if gap < -cfg["maxRowGapPct"]: return row, ("warn", f"{name} has {num(-gap)}% more rows than the source has for that time. Rows were probably deleted since")
    return row, None


def check_objects(source, restored):
    found, copies = [], {r["name"]: r["count"] for r in restored if r["kind"] == "objects"}
    for r in source:
        if r["kind"] != "objects": continue
        got, count = copies.get(r["name"], 0), r["count"]
        if r["name"] == "invalid indexes":
            if got > count: found.append(("warn", f"The copy has {num(got)} invalid index(es), the source {num(count)}"))
        elif got < count: found.append(("warn", f"Only {num(got)} of {num(count)} {r['name']} are in the copy"))
    return found


def run(data):
    now, backup, restore, earlier, cfg = data["now"], data["backup"], data["restore"], data["earlier"], data["settings"]
    findings, tables, online = check_backup(now, backup, cfg), [], bool(restore and restore["online"])
    if restore and not online: findings.append(("fail", f"The copy was not usable after {num(restore['minutes'])} min"))
    if online:
        if restore["minutes"] > cfg["rtoMinutes"]: findings.append(("warn", f"The copy was seen ready after {num(restore['minutes'])} min (target {num(cfg['rtoMinutes'])} min)"))
        pick = lambda rows, name: next((r for r in rows if r["kind"] == "table" and r["name"] == name), None)
        for t in cfg["tables"]:
            row, finding = check_table(t["name"], pick(data["source"], t["name"]), pick(data["restored"], t["name"]), cfg)
            tables.append(row)
            if finding: findings.append(finding)
        findings += check_objects(data["source"], data["restored"])

    status = "fail" if any(level == "fail" for level, _ in findings) else "degraded" if findings else "pass"
    streak = next((i for i, d in enumerate(earlier) if d["status"] != "fail"), len(earlier))
    in_row = 1 + streak if status == "fail" else 0
    age = rnd(minutes(backup["createdAt"], now) / 60, 1) if backup else None

    lines = [f"Restore drill for {data['cluster']['name']} {({'pass': 'passed', 'degraded': 'passed with warnings', 'fail': 'FAILED'})[status]}."]
    if backup: lines.append(f"Backup from {backup['createdAt']}, {num(age)} h old, {num(backup['sizeGb'])} GB.")
    if online: lines.append(f"Copy ready within {num(restore['minutes'])} min. {len(tables)} table(s) compared.")
    if in_row > 1: lines.append(f"This is failure {in_row} in a row.")
    if status == "fail": lines.append(f"Last drill that worked: {earlier[streak]['startedAt']}." if streak < len(earlier) else "No earlier drill on record has worked.")
    lines += [f"- {'Problem' if level == 'fail' else 'Warning'}: {text}" for level, text in findings]
    if data["leftovers"]: lines.append("Old test copies still cost money: " + ", ".join(f"{c['name']} (since {c['createdAt'][:10]})" for c in data["leftovers"]) + ". Delete them by hand.")
    return {"status": status, "backupAgeHours": age, "restoreMinutes": restore["minutes"] if online else None, "failuresInRow": in_row, "escalate": in_row >= cfg["escalateAfter"],
            "copyId": restore["copyId"] if restore else None, "findings": [{"level": level, "text": text} for level, text in findings], "tables": tables, "message": "\n".join(lines)}


# Act

def act(k, data, out):
    cluster, now, status = data["cluster"], data["now"], out["status"]
    # Evidence is kept before anyone is asked anything.
    k.sql_write("Save drill", SAVE, [{"clusterId": cluster["id"], "startedAt": now, "status": status, "backupAt": data["backup"]["createdAt"] if data["backup"] else None,
                                      **{f: out[f] for f in ("backupAgeHours", "restoreMinutes", "copyId", "findings", "tables")}}])
    k.slack("Post result", channel(k), out["message"])
    if status != "pass":
        k.send("Open ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
            "summary": f"Restore drill for {cluster['name']}: {status}", "description": out["message"]}})
    if status == "fail": k.gmail("Email data owner", k.setting("OWNER_EMAIL", "database-owner@example.com"), f"Backup of {cluster['name']} could not be verified", out["message"])
    if out["escalate"]: k.slack("Escalate", k.setting("ESCALATION_CHANNEL", "#engineering-leads"), f":rotating_light: {out['message']}")
    if out["copyId"]:
        name = f"restore-drill-{cluster['name']}-{now[:10].replace('-', '')}"[:60]
        (ask_to_delete if status == "fail" else delete_copy)(k, out["copyId"], name, cluster["id"])


if __name__ == "__main__":
    main(build_input, run, act)
