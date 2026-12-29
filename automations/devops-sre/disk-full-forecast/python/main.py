"""Forecast which disks will fill, page only the urgent ones and keep one ticket per volume. See ../README.md."""
import os
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

FILTER = '{fstype!~"tmpfs|overlay|squashfs|ramfs"}'
PAGERDUTY = "https://events.pagerduty.com/v2/enqueue"
COLUMNS = ["key", "level", "issueKey", "hoursLeft", "loggedAt"]
RANK = {"ok": 0, "ticket": 1, "page": 2}


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def seconds(iso): return datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp()


# Collect

def build_input(k):
    registered_rows = k.sheet_rows("Read volume register", sheet(k), "Volumes")
    finding_rows = k.sheet_rows("Read open findings", sheet(k), "Findings")
    now = k.now()
    end = int(seconds(now))
    base = k.setting("PROMETHEUS_URL", "https://prometheus.example.com")

    def ask(step, path, metric, window):
        times = {"start": end - 86400, "end": end, "step": "3600"} if window else {"time": end}
        return k.fetch(step, "GET", base + path, query={"query": metric + FILTER, **times}, auth="bearer:PROMETHEUS_TOKEN", soft=True)

    names = ["Fetch free space", "Fetch volume size", "Fetch free inodes", "Fetch inode total"]
    replies = [ask(names[0], "/api/v1/query_range", "node_filesystem_avail_bytes", True), ask(names[1], "/api/v1/query", "node_filesystem_size_bytes", False),
               ask(names[2], "/api/v1/query_range", "node_filesystem_files_free", True), ask(names[3], "/api/v1/query", "node_filesystem_files", False)]
    bad = next((i for i, r in enumerate(replies) if r.get("status") != "success"), None)
    error = None if bad is None else f"{names[bad]}: {replies[bad].get('error') or 'unexpected answer'}"
    free, size, inodes_free, inodes = [r["data"]["result"] if bad is None else [] for r in replies]
    key = lambda s: f"{s['metric']['instance']} {s['metric']['mountpoint']}"
    find = lambda series, k_: next((s for s in series if key(s) == k_), None)
    points = lambda s: [[float(t), float(v)] for t, v in s["values"]] if s else []
    value = lambda s: float(s["value"][1]) if s else 0

    volumes = [{"instance": s["metric"]["instance"], "mountpoint": s["metric"]["mountpoint"], "sizeBytes": value(find(size, key(s))), "free": points(s),
                "inodesTotal": value(find(inodes, key(s))), "inodesFree": points(find(inodes_free, key(s)))} for s in free]
    registered = [{"key": f"{r['instance']} {r['mountpoint']}", "owner": str(r.get("owner", "")), "pageable": str(r.get("pageable", "")).lower() != "no",
                   "muteUntil": str(r.get("muteUntil", ""))} for r in registered_rows if r.get("instance")]
    latest = {r["key"]: r for r in finding_rows if r.get("key")}  # append-only log: the last row is the state
    findings = [{"key": r["key"], "level": r["level"], "issueKey": r["issueKey"]} for r in latest.values() if r["level"] != "ok"]
    return {"now": now, "metricsError": error, "volumes": volumes, "registered": registered, "findings": findings}


# Decide

def within(hours, limit): return hours is not None and hours <= limit


def segment(points, total):
    """Data since the last jump of more than 5% of the volume: a clean-up or a resize."""
    start = 0
    for i in range(1, len(points)):
        if points[i][1] - points[i - 1][1] > 0.05 * total: start = i
    return points[start:]


def hours_left(points, now, least):
    if len(points) < least: return None
    x = [(p[0] - now) / 3600 for p in points]
    mx, my = sum(x) / len(x), sum(p[1] for p in points) / len(points)
    top = sum((v - mx) * (p[1] - my) for v, p in zip(x, points, strict=True))
    bottom = sum((v - mx) ** 2 for v in x)
    return rnd(points[-1][1] / (-top / bottom), 1) if bottom > 0 and top < 0 else None


def assess(cause, points, total, now):
    data = segment(points, total)
    recent = hours_left([p for p in data if p[0] >= now - 6 * 3600], now, 3)
    day = hours_left(data, now, 4)
    free = rnd(data[-1][1] / total * 100, 1)
    known = len(data) >= 4
    page = free < 3 or within(recent, 4) or (within(recent, 24) and within(day, 48) and free <= 40)
    ticket = free < 10 or within(day, 336) or within(recent, 24)
    return {"cause": cause, "level": "page" if page else "ticket" if ticket else "ok", "freePct": free, "recent": recent, "day": day,
            "holdsPage": not (known and free >= 5 and not within(recent, 48)), "holdsTicket": not (known and free >= 12 and not within(day, 504))}


def run(data):
    empty = {name: [] for name in ("pages", "resolves", "tickets", "updates", "recoveries", "missing", "muted", "volumes")}
    if data["metricsError"]:
        return {"status": "blind", **empty, "message": f":warning: Disk forecast could not read Prometheus, so no volume was checked: {data['metricsError']}"}
    now, at = data["now"], seconds(data["now"])
    out = {"status": "ok", **empty, "message": ""}
    seen, lines = set(), []
    for v in data["volumes"]:
        key = f"{v['instance']} {v['mountpoint']}"
        if not v["sizeBytes"] > 0 or not v["free"]: continue
        seen.add(key)
        parts = [assess("space", v["free"], v["sizeBytes"], at)]
        if v["inodesTotal"] > 0 and v["inodesFree"]: parts.append(assess("inodes", v["inodesFree"], v["inodesTotal"], at))
        worst = max(parts, key=lambda p: RANK[p["level"]])  # space wins a tie
        info = next((r for r in data["registered"] if r["key"] == key), {})
        found = next((f for f in data["findings"] if f["key"] == key), None)
        before = found["level"] if found else "ok"

        level = worst["level"]
        # Hysteresis: an alert clears only when the trend is clearly safe again, so it does not flap.
        if before == "page" and level != "page" and any(p["holdsPage"] for p in parts): level = "page"
        if before != "ok" and level == "ok" and any(p["holdsTicket"] for p in parts): level = "ticket"
        no_pager = level == "page" and info.get("pageable") is False
        if no_pager: level = "ticket"
        if level == "ticket" and before == "ok" and info.get("muteUntil") and info["muteUntil"] >= now[:10]:
            out["muted"].append(key)
            level = "ok"

        hours = worst["day"] if worst["recent"] is None else worst["recent"]
        eta = "no downward trend" if hours is None else f"full in about {num(hours)} h"
        text = f"{v['instance']} {v['mountpoint']}: {num(worst['freePct'])}% {'space' if worst['cause'] == 'space' else 'inodes'} free, {eta}"
        owner = info.get("owner") or "no owner registered"
        dedup = f"disk:{v['instance']}:{v['mountpoint']}"
        out["volumes"].append({"key": key, "level": level, "cause": worst["cause"], "freePct": worst["freePct"], "hoursLeft": hours})

        if level == "page" and before != "page": out["pages"].append({"dedupKey": dedup, "summary": text, "source": v["instance"], "owner": owner})
        if before == "page" and level != "page": out["resolves"].append({"dedupKey": dedup})
        if level != "ok" and not found:
            left = lambda h: "flat" if h is None else num(h)
            out["tickets"].append({"key": key, "level": level, "hoursLeft": hours, "summary": f"Disk filling up: {v['instance']} {v['mountpoint']}", "description": "\n".join([
                text, f"Owner: {owner}", f"Last 6 hours: {left(worst['recent'])} h left. Last 24 hours: {left(worst['day'])} h left.",
                "Urgent, but this volume is marked as not pageable." if no_pager else "Free space or grow the volume before it fills."])})
            lines.append(f"• {'PAGE' if level == 'page' else 'ticket'} {text} ({owner})")
        elif level != "ok" and level != before:
            out["updates"].append({"key": key, "level": level, "hoursLeft": hours, "issueKey": found["issueKey"], "comment": f"{'Now urgent' if level == 'page' else 'No longer urgent'}: {text}"})
            lines.append(f"• {'now PAGE' if level == 'page' else 'calmer'} {text} ({found['issueKey']})")
        elif level == "ok" and found:
            out["recoveries"].append({"key": key, "issueKey": found["issueKey"], "comment": f"Recovered: {text}. Check the cause before closing."})
            lines.append(f"• recovered {text} ({found['issueKey']})")
    out["missing"] = [r["key"] for r in data["registered"] if r["key"] not in seen]
    # Silent volumes are repeated once a day, not every hour.
    if out["missing"] and (lines or now[11:13] == "08"): lines.append(f"• no metrics from: {', '.join(out['missing'])}")
    if lines: out["message"] = "\n".join([f"Disk forecast, {len(out['volumes'])} volume(s) checked:", *lines])
    return out


# Act

def pagerduty(k, step, body):
    k.send(step, "POST", PAGERDUTY, {**body, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else body)


def jira(k, step, path, body):
    return k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue" + path, body, auth="basic:JIRA_EMAIL:JIRA_API_TOKEN")


def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#infra-alerts")
    record = lambda step, row, key: k.sheet_append(step, sheet(k), "Findings", COLUMNS, [{**{c: row.get(c) for c in COLUMNS}, "issueKey": key, "loggedAt": data["now"]}])
    if out["status"] == "blind":
        k.slack("Warn that monitoring is blind", channel, out["message"])
        return
    for p in out["pages"]:
        pagerduty(k, "Page on-call", {"event_action": "trigger", "dedup_key": p["dedupKey"], "payload": {"summary": p["summary"], "source": p["source"], "severity": "critical", "custom_details": {"owner": p["owner"]}}})
    for r in out["resolves"]: pagerduty(k, "Resolve page", {"event_action": "resolve", "dedup_key": r["dedupKey"]})
    for i, t in enumerate(out["tickets"]):
        made = jira(k, "Open ticket", "", {"fields": {"project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                                                      "summary": t["summary"], "description": t["description"]}})
        made = made[i % len(made)] if isinstance(made, list) else made
        record("Record ticket", t, made.get("key", ""))
    for u in out["updates"]:
        jira(k, "Comment change", f"/{u['issueKey']}/comment", {"body": u["comment"]})
        record("Record change", u, u["issueKey"])
    for r in out["recoveries"]:
        jira(k, "Comment recovery", f"/{r['issueKey']}/comment", {"body": r["comment"]})
        record("Record recovery", {**r, "level": "ok"}, r["issueKey"])
    if out["message"]: k.slack("Post summary", channel, out["message"])


if __name__ == "__main__":
    main(build_input, run, act)
