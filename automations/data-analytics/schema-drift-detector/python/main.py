"""Database schema drift detector with consumer impact. See ../README.md."""
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LIVE = ("SELECT table_schema || '.' || table_name AS table_name, column_name, ordinal_position::int AS position, udt_name, is_nullable, "
        "character_maximum_length::int AS length, numeric_precision::int AS precision, numeric_scale::int AS scale, column_default IS NOT NULL AS has_default "
        "FROM information_schema.columns WHERE table_schema = ANY(string_to_array($1, ',')) ORDER BY 1, 3")
BASELINE = "SELECT table_name, columns FROM schema_baseline"
DRIFT = ("SELECT fingerprint, table_name, issue_number, status, to_char(last_notified_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_notified_at "
         "FROM schema_drift WHERE status IN ('open', 'kept')")
SAVE = ("INSERT INTO schema_baseline (table_name, columns, accepted_at) VALUES ($1, $2::jsonb, $3) "
        "ON CONFLICT (table_name) DO UPDATE SET columns = EXCLUDED.columns, accepted_at = EXCLUDED.accepted_at RETURNING table_name")
RECORD = ("INSERT INTO schema_drift (fingerprint, table_name, issue_number, status, last_notified_at) VALUES ($1, $2, $3, 'open', $4) "
          "ON CONFLICT (fingerprint) DO UPDATE SET issue_number = EXCLUDED.issue_number, status = 'open', last_notified_at = EXCLUDED.last_notified_at RETURNING fingerprint")
TOUCH = "UPDATE schema_drift SET last_notified_at = $2 WHERE fingerprint = $1 RETURNING fingerprint"
STATUS = "UPDATE schema_drift SET status = $2 WHERE fingerprint = $1 RETURNING fingerprint"
LOG = "INSERT INTO schema_checks (checked_at, status, summary) VALUES ($1, $2, $3) RETURNING checked_at"

RANK = {"safe": 0, "risky": 1, "breaking": 2}
INTS = ["int2", "int4", "int8"]


def type_of(c):
    if c["udt_name"] in ("varchar", "bpchar") and c["length"] is not None: return f"{c['udt_name']}({c['length']})"
    if c["udt_name"] == "numeric" and c["precision"] is not None: return f"numeric({c['precision']},{c['scale']})"
    return c["udt_name"]


def build_input(k):
    now = k.now()
    rows = k.sql_rows("Read live columns", LIVE, [k.setting("SCHEMAS", "public")])
    baseline = k.sql_rows("Read baseline", BASELINE)
    drift = k.sql_rows("Read open findings", DRIFT)
    consumers = k.sheet_rows("Read consumers", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Consumers")
    tables = {}
    for c in rows:
        if c.get("table_name"):
            tables.setdefault(c["table_name"], []).append({"name": c["column_name"], "type": type_of(c), "nullable": c["is_nullable"] == "YES", "position": c["position"], "hasDefault": c["has_default"]})
    return {"now": now, "live": [{"table": t, "columns": cols} for t, cols in tables.items()],
            "baseline": [{"table": b["table_name"], "columns": b["columns"]} for b in baseline if b.get("table_name")],
            "drift": [{"fingerprint": d["fingerprint"], "table": d["table_name"], "issueNumber": d["issue_number"], "status": d["status"], "lastNotifiedAt": d["last_notified_at"]} for d in drift if d.get("fingerprint")],
            "consumers": [{"table": c["table"], "column": c["column"], "consumer": c["consumer"], "owner": c["owner"]} for c in consumers],
            "settings": {"remindHours": k.setting("REMIND_HOURS", 24), "maxMissingPct": k.setting("MAX_MISSING_PCT", 30)}}


# Decide

def shape(kind):
    m = re.fullmatch(r"([a-z0-9_]+)(?:\(([0-9]+)(?:,([0-9]+))?\))?", kind)
    if not m: return kind, None, 0
    return m[1], None if m[2] is None else int(m[2]), 0 if m[3] is None else int(m[3])


def widens(old, new):
    """True when every old value still fits, and still means the same, in the new type."""
    (a, size_a, scale_a), (b, size_b, scale_b) = shape(old), shape(new)
    if a in INTS: return (b in INTS and INTS.index(b) > INTS.index(a)) or (b == "numeric" and size_b is None)
    if a == "float4": return b == "float8"
    if a in ("varchar", "bpchar"): return b == "text" or (b == "varchar" and (size_b is None or (size_a is not None and size_b >= size_a)))
    if a == "numeric" and b == "numeric": return size_b is None or (size_a is not None and scale_b >= scale_a and size_b - scale_b >= size_a - scale_a)
    return False


def changes_between(before, after):
    now, old = {c["name"]: c for c in after}, {c["name"] for c in before}
    added, changes = [c for c in after if c["name"] not in old], []
    change = lambda kind, column, was, to, severity: changes.append({"kind": kind, "column": column, "from": was, "to": to, "severity": severity})
    for c in before:
        nxt = now.get(c["name"])
        if not nxt:
            # Same type in the same place under a new name is most likely a rename.
            twin = next((a for a in added if a["type"] == c["type"] and a["position"] == c["position"]), None)
            if twin: added.remove(twin); change("renamed", c["name"], c["name"], twin["name"], "breaking")
            else: change("removed", c["name"], c["type"], "", "breaking")
            continue
        if nxt["type"] != c["type"]: change("type", c["name"], c["type"], nxt["type"], "safe" if widens(c["type"], nxt["type"]) else "breaking")
        if nxt["nullable"] != c["nullable"]:
            word = lambda n: "nullable" if n else "required"
            change("nullability", c["name"], word(c["nullable"]), word(nxt["nullable"]), "risky")
    for c in added: change("added", c["name"], "", c["type"], "safe" if c["nullable"] or c["hasDefault"] else "risky")
    return changes


def impact(table, change, consumers):
    """A column nobody reads matters less. A table with no consumer list is not assumed to be unused."""
    listed = [c for c in consumers if c["table"] == table]
    users = [c for c in listed if c["column"] in ("*", change["column"])]
    severity = "risky" if change["severity"] == "breaking" and listed and not users else change["severity"]
    return {**change, "severity": severity, "consumers": [u["consumer"] for u in users], "owners": [u["owner"] for u in users]}


def unique(values): return sorted({v for v in values if v})


def line(c):
    what = {"renamed": f"{c['column']} looks renamed to {c['to']}", "removed": f"{c['column']} ({c['from']}) was removed", "added": f"{c['column']} ({c['to']}) was added",
            "type": f"{c['column']} changed from {c['from']} to {c['to']}", "nullability": f"{c['column']} went from {c['from']} to {c['to']}"}.get(c["kind"], "the whole table is gone")
    return f"[{c['severity']}] {what}{'. Read by ' + ', '.join(c['consumers']) if c['consumers'] else ''}"


def hours_between(then, now):
    parse = lambda t: datetime.fromisoformat(t.replace("Z", "+00:00"))
    return (parse(now) - parse(then)).total_seconds() / 3600


def run(data):
    now, live, consumers, cfg = data["now"], data["live"], data["consumers"], data["settings"]
    result = {"status": "unchanged", "reason": "", "autoAccept": [], "findings": [], "reminders": [], "resolved": [], "blocking": [], "safeNotes": [], "summary": ""}
    current = {t["table"]: t["columns"] for t in live}
    known = [t for t in data["baseline"] if t["columns"]]
    missing = [t for t in known if t["table"] not in current]
    # A lost permission or a wrong database looks exactly like a mass drop.
    if not live or (len(missing) >= 2 and len(missing) / len(known) * 100 > cfg["maxMissingPct"]):
        reason = f"{len(missing)} of {len(known)} known tables are not visible" if live else "no columns are visible at all"
        return {**result, "status": "blind", "reason": reason, "summary": f"Schema check skipped: {reason}. Check the connection and its privileges. The baseline was left alone."}
    if not known: return {**result, "status": "first-run", "autoAccept": live, "summary": f"First schema check: saved {len(live)} table(s) as the baseline."}

    seen = {t["table"] for t in known}
    for t in live:
        if t["table"] not in seen:
            result["autoAccept"].append(t)
            result["safeNotes"].append(f"New table {t['table']} with {len(t['columns'])} column(s)")

    records = {d["fingerprint"]: d for d in data["drift"]}
    present, changed = set(), set()
    for entry in known:
        table, after = entry["table"], current.get(entry["table"])
        raw = changes_between(entry["columns"], after) if after else [{"kind": "dropped", "column": "*", "from": "", "to": "", "severity": "breaking"}]
        if not raw: continue
        changed.add(table)
        if after: changes = [impact(table, c, consumers) for c in raw]
        else:
            users = [x for x in consumers if x["table"] == table]
            changes = [{**c, "consumers": unique(u["consumer"] for u in users), "owners": [u["owner"] for u in users]} for c in raw]
        worst = max((c["severity"] for c in changes), key=RANK.get)
        if worst == "safe":
            result["autoAccept"].append({"table": table, "columns": after})
            result["safeNotes"] += [f"{table}: {line(c)}" for c in changes]
            continue
        fingerprint = f"{table}|" + ";".join(sorted(f"{c['kind']}:{c['column']}:{c['from']}>{c['to']}" for c in changes))
        present.add(fingerprint)
        record = records.get(fingerprint)
        if record:
            if record["status"] == "open" and hours_between(record["lastNotifiedAt"], now) >= cfg["remindHours"]:
                result["reminders"].append({"table": table, "fingerprint": fingerprint, "issueNumber": record["issueNumber"],
                                            "text": f"Still open: {table} ({worst}), issue #{record['issueNumber']}. Nobody has accepted or reverted it."})
            continue
        owners = unique(o for c in changes for o in c["owners"])
        body = "\n".join([*[f"- {line(c)}" for c in changes], "", f"Owners to tell: {', '.join(owners) or 'none listed'}", f"Seen at {now}."])
        result["findings"].append({"table": table, "fingerprint": fingerprint, "severity": worst, "title": f"Schema drift ({worst}): {table}", "body": body, "owners": ", ".join(owners)})
        result["blocking"].append({"table": table, "fingerprint": fingerprint, "columns": after or []})

    for d in data["drift"]:
        if d["fingerprint"] in present: continue
        why = "replaced by a newer change" if d["table"] in changed else "the table matches the baseline again"
        result["resolved"].append({"table": d["table"], "fingerprint": d["fingerprint"], "issueNumber": d["issueNumber"], "text": f"Closed by the schema check: {why}."})

    if result["findings"] or result["reminders"] or result["resolved"] or result["autoAccept"]: result["status"] = "drift"
    result["summary"] = (f"Schema check: {len(result['findings'])} new finding(s), {len(result['reminders'])} reminder(s), "
                         f"{len(result['resolved'])} resolved, {len(result['autoAccept'])} table(s) accepted automatically.")
    return result


# Act

def act(k, data, out):
    channel, now = k.setting("SLACK_CHANNEL", "#data-platform"), data["now"]
    api = k.setting("GITHUB_API", "https://api.github.com") + "/repos/" + k.setting("GITHUB_REPO", "example-org/warehouse") + "/issues"
    auth = "bearer:GITHUB_TOKEN"
    if out["status"] == "blind":
        k.slack("Alert cannot see database", channel, f":warning: {out['summary']}")
    else:
        for t in out["autoAccept"]: k.sql_write("Save safe baseline", SAVE, [t["table"], t["columns"], now])
        if out["safeNotes"]: k.slack("Note safe changes", channel, "Accepted safe schema changes:\n" + "\n".join(out["safeNotes"]))
        for f in out["findings"]:
            issue = k.send("Open issue", "POST", api, auth=auth, body={"title": f["title"], "body": f["body"], "labels": ["schema-drift"]})
            k.sql_write("Record finding", RECORD, [f["fingerprint"], f["table"], issue["number"], now])
            k.slack("Tell owners", channel, f"{f['title']}\n{f['body']}\nIssue: {issue['html_url']}")
        for r in out["reminders"]:
            k.slack("Remind owners", channel, r["text"])
            k.sql_write("Note reminder", TOUCH, [r["fingerprint"], now])
        for r in out["resolved"]:
            k.send("Comment on resolved issue", "POST", f"{api}/{r['issueNumber']}/comments", auth=auth, body={"body": r["text"]})
            k.sql_write("Close finding", STATUS, [r["fingerprint"], "resolved"])
        if out["blocking"]:
            tables = ", ".join(t["table"] for t in out["blocking"])
            if k.approval("Ask to accept", channel, f"Accept the new shape of {tables} as the baseline? Do this only when its readers are ready."):
                for t in out["blocking"]:
                    k.sql_write("Save accepted baseline", SAVE, [t["table"], t["columns"], now])
                    k.sql_write("Mark accepted", STATUS, [t["fingerprint"], "accepted"])
            else:
                for t in out["blocking"]: k.sql_write("Mark kept", STATUS, [t["fingerprint"], "kept"])
    k.sql_write("Log check", LOG, [now, out["status"], out["summary"]])


if __name__ == "__main__":
    main(build_input, run, act)
