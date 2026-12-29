"""Incremental API extract with a checkpoint that only moves after the load. See ../README.md."""
import json
import math
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

STAMP = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z")
STATE_SQL = ("SELECT stream, coalesce(cursor, '') AS cursor, coalesce(watermark, '') AS watermark, failures, "
             "coalesce(to_char(last_success_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), '') AS \"lastSuccessAt\" FROM extract_state")


def parse(stamp): return datetime.fromisoformat(stamp.replace("Z", "+00:00"))


# Collect

def build_input(k):
    saved = {r["stream"]: r for r in k.sql_rows("Read extract state", STATE_SQL)}
    now, subdomain, pages = k.now(), k.setting("ZENDESK_SUBDOMAIN", "example"), []
    first, lookback = k.setting("INITIAL_START_TIME", 1798761600), k.setting("LOOKBACK_MINUTES", 10)
    for i, stream in enumerate(k.setting("STREAMS", ["tickets", "users"])):
        found = saved.get(stream, {})
        state = {"cursor": found.get("cursor", ""), "watermark": found.get("watermark", ""), "failures": found.get("failures", 0), "lastSuccessAt": found.get("lastSuccessAt", "")}
        since = math.floor(parse(state["watermark"]).timestamp()) - lookback * 60 if state["watermark"] else first
        query = {"cursor": state["cursor"]} if state["cursor"] else {"start_time": str(since)}
        reply = k.fetch("Fetch page", "GET", f"https://{subdomain}.zendesk.com/api/v2/incremental/{stream}/cursor", item=i, soft=True,
                        query={**query, "per_page": k.setting("PAGE_SIZE", 1000)}, auth="basic:ZENDESK_EMAIL_TOKEN:ZENDESK_API_TOKEN")
        status, items = None, None
        if reply.get("error"):
            found_status = re.search(r"\b[45]\d\d\b", str(reply["error"]))
            status = int(found_status.group()) if found_status else 0
        elif isinstance(reply.get(stream), list):
            items = [{"id": x.get("id"), "updatedAt": x.get("updated_at"), "deleted": x.get("status") == "deleted" if stream == "tickets" else x.get("active") is False, "payload": x}
                     for x in reply[stream]]
        pages.append({"stream": stream, "state": state, "httpStatus": status, "items": items, "afterCursor": reply.get("after_cursor") or "", "endOfStream": reply.get("end_of_stream") is True})
    settings = {"maxBadPct": k.setting("MAX_BAD_PCT", 5), "failAlert": k.setting("FAIL_ALERT", 3), "staleHours": k.setting("STALE_HOURS", 6)}
    return {"now": now, "settings": settings, "pages": pages}


# Decide

def valid(item):
    return type(item["id"]) is int and isinstance(item["updatedAt"], str) and bool(STAMP.fullmatch(item["updatedAt"]))


def assess(page, now, cfg):
    stream, state, status = page["stream"], page["state"], page["httpStatus"]
    out = {"rows": [], "rejects": [], "alerts": [], "ticket": None}
    after = {"stream": stream, "cursor": state["cursor"], "watermark": state["watermark"], "failures": state["failures"], "succeeded": False, "status": ""}

    def fail(name, why):
        after["status"], after["failures"] = name, state["failures"] + 1
        out["alerts"].append(f"{stream}: {why}")

    def ticket(why): out["ticket"] = {"stream": stream, "summary": f"Extract of {stream} needs attention", "detail": why}

    if status == 429:
        after["status"] = "throttled"
    elif status in (400, 422) and state["cursor"]:
        fail("rewind", f"the saved cursor was refused (HTTP {status}). The next run restarts from the watermark")
        after["cursor"] = ""
    elif status in (401, 403):
        fail("auth", f"access refused (HTTP {status}). Check the API token and its permissions")
        if state["failures"] == 0: ticket(out["alerts"][-1])
    elif status is not None or page["items"] is None:
        fail("failed", f"the request failed (HTTP {status})" if status is not None else "the response has no record list")
    else:
        latest, bad = {}, []
        for item in page["items"]:
            if not valid(item): bad.append(item)
            elif item["id"] not in latest or item["updatedAt"] >= latest[item["id"]]["updatedAt"]: latest[item["id"]] = item
        if len(bad) * 100 > len(page["items"]) * cfg["maxBadPct"]:
            fail("held", f"{len(bad)} of {len(page['items'])} records lack a whole-number id or a UTC updated_at. Nothing was loaded and the cursor stays")
            if state["failures"] == 0: ticket(out["alerts"][-1])
        else:
            out["rows"] = [{"stream": stream, **{key: r[key] for key in ("id", "updatedAt", "deleted", "payload")}} for r in latest.values()]
            out["rejects"] = [{"stream": stream, "why": "missing id or updated_at", "payload": r["payload"]} for r in bad]
            if bad: out["alerts"].append(f"{stream}: {len(bad)} record(s) quarantined")
            after["watermark"] = max([after["watermark"], *(r["updatedAt"] for r in out["rows"])])
            if not page["endOfStream"] and (not page["afterCursor"] or page["afterCursor"] == state["cursor"]):
                fail("stalled", "more data is reported but the cursor did not move")
            else:
                after.update(cursor=page["afterCursor"] or state["cursor"], failures=0, succeeded=True)
                after["status"] = "catching_up" if not page["endOfStream"] else "loaded" if out["rows"] else "idle"
    if not out["ticket"] and after["failures"] == cfg["failAlert"] and state["failures"] < cfg["failAlert"]: ticket(f"{stream} has failed {after['failures']} runs in a row")
    if not after["succeeded"] and state["lastSuccessAt"]:
        hours = math.floor((parse(now) - parse(state["lastSuccessAt"])).total_seconds() / 3600)
        if hours >= cfg["staleHours"]: out["alerts"].append(f"{stream}: no successful extract for {hours} hours")
    return {**out, "next": after}


def run(data):
    parts = [assess(p, data["now"], data["settings"]) for p in data["pages"]]
    rows = [r for p in parts for r in p["rows"]]
    rejects = [r for p in parts for r in p["rejects"]]
    states = [p["next"] for p in parts]
    return {"rows": rows, "rejects": rejects, "alerts": [a for p in parts for a in p["alerts"]], "states": states,
            "keys": [{key: r[key] for key in ("stream", "id", "updatedAt")} for r in rows], "tickets": [p["ticket"] for p in parts if p["ticket"]],
            "summary": ", ".join(f"{s['stream']} {s['status']}" for s in states), "loaded": len(rows), "quarantined": len(rejects)}


# Act

UPSERT_SQL = ("INSERT INTO raw_records (stream, id, updated_at, deleted, payload) VALUES ($1, $2::bigint, $3::timestamptz, $4::boolean, $5::jsonb) "
              "ON CONFLICT (stream, id) DO UPDATE SET updated_at = excluded.updated_at, deleted = excluded.deleted, payload = excluded.payload "
              "WHERE excluded.updated_at >= raw_records.updated_at RETURNING id")
VERIFY_SQL = ("SELECT e->>'stream' AS stream, count(r.id)::int AS present FROM json_array_elements($1::json) e LEFT JOIN raw_records r "
              "ON r.stream = e->>'stream' AND r.id = (e->>'id')::bigint AND r.updated_at >= (e->>'updatedAt')::timestamptz GROUP BY 1")
STATE_WRITE_SQL = ("INSERT INTO extract_state (stream, cursor, watermark, failures, status, last_success_at) VALUES ($1, nullif($2, ''), nullif($3, ''), $4::int, $5, "
                   "CASE WHEN $6::boolean THEN now() END) ON CONFLICT (stream) DO UPDATE SET cursor = excluded.cursor, watermark = excluded.watermark, failures = excluded.failures, "
                   "status = excluded.status, last_success_at = coalesce(excluded.last_success_at, extract_state.last_success_at) RETURNING stream")


def open_ticket(k, t):
    k.send("Open ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": t["summary"], "description": t["detail"]}})


def act(k, data, out):
    for r in out["rejects"]:
        k.sql_write("Quarantine record", "INSERT INTO extract_quarantine (stream, why, payload) VALUES ($1, $2, $3::jsonb) RETURNING stream", [r["stream"], r["why"], r["payload"]])
    present = {}
    if out["rows"]:
        for r in out["rows"]: k.sql_write("Upsert row", UPSERT_SQL, [r[key] for key in ("stream", "id", "updatedAt", "deleted", "payload")])
        present = {r["stream"]: r["present"] for r in k.sql_rows("Verify load", VERIFY_SQL, [json.dumps(out["keys"])])}
    alerts = list(out["alerts"])
    for s in out["states"]:
        expected = sum(key["stream"] == s["stream"] for key in out["keys"])
        if present.get(s["stream"], 0) < expected:
            alerts.append(f"{s['stream']}: only {present.get(s['stream'], 0)} of {expected} rows are in the table. The cursor stays")
            continue
        k.sql_write("Save cursor", STATE_WRITE_SQL, [s[key] for key in ("stream", "cursor", "watermark", "failures", "status", "succeeded")])
    if alerts: k.slack("Tell the data team", k.setting("SLACK_CHANNEL", "#data-pipelines"), "\n".join(["Extract needs a look:", *(f"- {a}" for a in alerts)]))
    for t in out["tickets"]: open_ticket(k, t)
    k.sql_write("Log run", "INSERT INTO extract_runs (ran_at, loaded, quarantined, summary) VALUES ($1::timestamptz, $2::int, $3::int, $4) RETURNING ran_at",
                [data["now"], out["loaded"], out["quarantined"], out["summary"]])


if __name__ == "__main__":
    main(build_input, run, act)
