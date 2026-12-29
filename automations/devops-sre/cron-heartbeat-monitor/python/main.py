"""Catch cron jobs that are late, stuck, failing or finishing suspiciously fast. See ../README.md."""
import os
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

BAD = ("missed", "overrun", "failed", "suspicious", "invalid")
SETTINGS = {"opsChannel": "#ops", "escalateTo": "ops-lead@example.com", "remindMin": 240, "escalateMin": 60, "shortRatio": 0.2, "minHistory": 5, "minMedianMin": 5}
TS = "to_char({} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
PINGS = f"SELECT job, event, run_id AS \"runId\", {TS.format('at')} AS at FROM pings WHERE at > $1::timestamptz - interval '35 days' ORDER BY pings.at"
STATES = (f"SELECT job, status, coalesce({TS.format('bad_since')}, '') AS \"badSince\", coalesce({TS.format('alerted_at')}, '') AS \"alertedAt\", "
          f"coalesce({TS.format('escalated_at')}, '') AS \"escalatedAt\" FROM monitor_state")
STORE = "INSERT INTO pings (job, event, run_id, at) VALUES ($1, $2, $3, $4::timestamptz) ON CONFLICT (job, run_id, event) DO NOTHING RETURNING job"
SAVE = ("INSERT INTO monitor_state (job, status, bad_since, alerted_at, escalated_at) VALUES ($1, $2, NULLIF($3, '')::timestamptz, NULLIF($4, '')::timestamptz, NULLIF($5, '')::timestamptz) "
        "ON CONFLICT (job) DO UPDATE SET status = excluded.status, bad_since = excluded.bad_since, alerted_at = excluded.alerted_at, escalated_at = excluded.escalated_at RETURNING job")
PAGERDUTY = "https://events.pagerduty.com/v2/enqueue"


def minute(text): return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp() // 60)
def stamp(m): return datetime.fromtimestamp(m * 60, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")
def short(text): return text[:16].replace("T", " ")


# Collect

def build_input(k):
    body = k.event("Heartbeat received") or {}
    plain = lambda v: isinstance(v, str) and re.fullmatch(r"[A-Za-z0-9._-]{1,80}", v)
    event = body.get("event")
    sweep = event == "sweep"
    ping = event in ("start", "success", "fail") and plain(body.get("job")) and plain(body.get("runId"))
    if not (sweep or ping): k.stop("Rejected: send event start, success, fail or sweep, with job and runId for a run")
    now = k.now()
    if not sweep: k.sql_write("Store ping", STORE, [body["job"], event, body["runId"], now])
    register = k.sheet_rows("Read job register", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Jobs")
    pings = k.sql_rows("Read recent pings", PINGS, [now])
    states = k.sql_rows("Read job states", STATES)
    jobs = [{"job": str(r["job"]), "schedule": str(r.get("schedule", "")), "graceMin": r.get("graceMin") or 10, "maxRunMin": r.get("maxRunMin") or 60,
             "since": str(r.get("since") or "2026-01-01"), "pausedUntil": str(r.get("pausedUntil", "")), "dependsOn": str(r.get("dependsOn", "")),
             "owner": str(r.get("owner", "")), "channel": str(r.get("channel", "")), "critical": str(r.get("critical", "")).lower() == "yes"} for r in register if r.get("job")]
    return {"now": now, "scope": None if sweep else body["job"], "jobs": jobs, "pings": [p for p in pings if p.get("job")], "states": [s for s in states if s.get("job")],
            "settings": {key: k.setting(re.sub(r"([A-Z])", r"_\1", key).upper(), value) for key, value in SETTINGS.items()}}


# Decide

def field(text, low, high):
    """One cron field: *, a, a-b, */n, a-b/n and comma lists."""
    allowed = set()
    for part in text.split(","):
        m = re.fullmatch(r"(\*|(\d+)(?:-(\d+))?)(?:/(\d+))?", part, re.ASCII)
        if not m: return None
        star = m[1] == "*"
        first = low if star else int(m[2])
        last = high if star else int(m[3] or (high if m[4] else m[2]))
        step = int(m[4] or 1)
        if first < low or last > high or first > last or step < 1: return None
        allowed.update(range(first, last + 1, step))
    return allowed


def parse_cron(text):
    parts = str(text).split()
    if len(parts) != 5: return None
    fields = [field(p, *limit) for p, limit in zip(parts, [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)], strict=True)]
    if None in fields: return None
    if 7 in fields[4]: fields[4].add(0)
    return fields, parts[2] == "*", parts[4] == "*"


def fires(cron, m):
    f, any_dom, any_dow = cron
    d = datetime.fromtimestamp(m * 60, timezone.utc)
    if d.minute not in f[0] or d.hour not in f[1] or d.month not in f[3]: return False
    dom, dow = d.day in f[2], d.isoweekday() % 7 in f[4]
    return dom or dow if not any_dom and not any_dow else dom and dow  # cron runs on either day field when both are restricted


def slots(cron, up_to, after, limit):
    """Scheduled minutes in (after, up_to], newest first. Looks back 35 days."""
    found, m = [], up_to
    while m > max(after, up_to - 35 * 1440) and len(found) < limit:
        if fires(cron, m): found.append(m)
        m -= 1
    return found


def judge(job, pings, now, cfg):
    if job["pausedUntil"] and job["pausedUntil"] >= stamp(now)[:10]: return "paused", f"paused until {job['pausedUntil']}"
    cron = parse_cron(job["schedule"])
    if not cron: return "invalid", f"the schedule \"{job['schedule']}\" cannot be read"

    runs = {}
    for p in pings:
        run_ = runs.setdefault(p["runId"], {})
        if p["event"] == "start": run_["start"] = minute(p["at"])
        else: run_.update(end=minute(p["at"]), result=p["event"])
    ended = sorted((r for r in runs.values() if "end" in r), key=lambda r: r["end"])
    last = ended[-1] if ended else None
    opened = sorted((r for r in runs.values() if "end" not in r and "start" in r and r["start"] >= (last["end"] if last else 0)), key=lambda r: r["start"])
    current = opened[-1] if opened else None

    if current and now - current["start"] > job["maxRunMin"]:
        return "overrun", f"started {stamp(current['start'])[11:16]} UTC and still not finished after {now - current['start']} min (limit {job['maxRunMin']})"
    # The newest slot whose grace time has passed. A ping up to one minute early counts for it.
    due = slots(cron, now - job["graceMin"], 0, 1)
    seen = [minute(p["at"]) for p in pings]
    since = minute(f"{job['since']}T00:00:00.000Z")
    if due and due[0] >= since and not any(m >= due[0] - 1 for m in seen):
        count = len(slots(cron, due[0], max(seen) if seen else since - 1, 100))
        return "missed", f"no ping for the {short(stamp(due[0]))} UTC run ({count} run(s) missed)"
    if last and last["result"] == "fail": return "failed", f"the last run reported failure at {stamp(last['end'])[11:16]} UTC"

    if last and "start" in last:  # a job that "succeeds" far faster than usual often did nothing
        earlier = sorted(r["end"] - r["start"] for r in ended[:-1] if r["result"] == "success" and "start" in r)
        mid = len(earlier) // 2
        if len(earlier) >= cfg["minHistory"]:
            median = earlier[mid] if len(earlier) % 2 else (earlier[mid - 1] + earlier[mid]) / 2
            took = last["end"] - last["start"]
            if median >= cfg["minMedianMin"] and took < median * cfg["shortRatio"]:
                return "suspicious", f"finished in {took} min, the usual time is {int(median) if median == int(median) else median} min"
    if current: return "running", "a run is in progress"
    return "ok", "on schedule"


def run(data):
    now, scope, cfg, at = data["now"], data["scope"], data["settings"], minute(data["now"])
    judged = {j["job"]: judge(j, [p for p in data["pings"] if p["job"] == j["job"]], at, cfg) for j in data["jobs"]}
    out = {"status": "ok", "jobs": [], "messages": [], "pages": [], "resolves": [], "escalations": [], "states": []}
    if scope is not None and scope not in judged:
        out["messages"].append({"channel": cfg["opsChannel"], "text": f":grey_question: A ping arrived for \"{scope}\", which is not in the job register."})
        return {**out, "status": "attention"}
    for job in data["jobs"]:
        name = job["job"]
        if scope is not None and name != scope: continue
        status, detail = judged[name]
        # A job that waits for a broken upstream job is not a second problem.
        upstream = judged.get(job["dependsOn"])
        if status == "missed" and upstream and upstream[0] in BAD: status, detail = "blocked", f"waiting for {job['dependsOn']}"
        out["jobs"].append({"job": name, "status": status})

        prev = next((s for s in data["states"] if s["job"] == name), None)
        was_bad = bool(prev) and prev["status"] in BAD
        channel, key, owner = job["channel"] or cfg["opsChannel"], f"cron:{name}", job["owner"] or "no owner"
        if status in BAD:
            nxt = {"job": name, "status": status, "badSince": prev["badSince"] if was_bad else now, "alertedAt": prev["alertedAt"] if was_bad else now,
                   "escalatedAt": prev["escalatedAt"] if was_bad else ""}
            changed = not was_bad or prev["status"] != status
            if changed:
                nxt["alertedAt"] = now
                out["messages"].append({"channel": channel, "text": f":red_circle: {name} is {status}: {detail}. Owner: {owner}."})
                if job["critical"] and status != "suspicious": out["pages"].append({"dedupKey": key, "summary": f"{name} {status}: {detail}", "source": name})
            elif at - minute(prev["alertedAt"]) >= cfg["remindMin"]:
                changed = True
                nxt["alertedAt"] = now
                out["messages"].append({"channel": channel, "text": f":repeat: {name} is still {status} since {short(nxt['badSince'])} UTC: {detail}."})
            if job["critical"] and not nxt["escalatedAt"] and at - minute(nxt["badSince"]) >= cfg["escalateMin"]:
                changed = True
                nxt["escalatedAt"] = now
                out["escalations"].append({"to": cfg["escalateTo"], "subject": f"Critical job {name} still {status}",
                                           "text": f"{name} has been failing since {short(nxt['badSince'])} UTC.\n{detail}.\nOwner: {owner}."})
            if changed: out["states"].append(nxt)
        elif status == "ok" and was_bad:  # only a finished, successful run recovers a job
            out["messages"].append({"channel": channel, "text": f":white_check_mark: {name} recovered after {at - minute(prev['badSince'])} min."})
            if job["critical"]: out["resolves"].append({"dedupKey": key})
            out["states"].append({"job": name, "status": status, "badSince": "", "alertedAt": "", "escalatedAt": ""})
    if any(j["status"] in BAD for j in out["jobs"]): out["status"] = "attention"
    return out


# Act

def pagerduty(k, step, body):
    k.send(step, "POST", PAGERDUTY, {**body, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else body)


def act(k, data, out):
    for s in out["states"]: k.sql_write("Save job state", SAVE, [s["job"], s["status"], s["badSince"], s["alertedAt"], s["escalatedAt"]])
    for m in out["messages"]: k.slack("Tell the job owner", m["channel"], m["text"])
    for p in out["pages"]:
        pagerduty(k, "Page on-call", {"event_action": "trigger", "dedup_key": p["dedupKey"], "payload": {"summary": p["summary"], "source": p["source"], "severity": "critical"}})
    for r in out["resolves"]: pagerduty(k, "Resolve page", {"event_action": "resolve", "dedup_key": r["dedupKey"]})
    for e in out["escalations"]: k.gmail("Email the ops lead", e["to"], e["subject"], e["text"])
    if data["scope"] is None:
        k.fetch("Ping the outside watcher", "GET", k.setting("WATCHER_URL", "https://watcher.example.com/ping/monitor"), soft=True)


if __name__ == "__main__":
    main(build_input, run, act)
