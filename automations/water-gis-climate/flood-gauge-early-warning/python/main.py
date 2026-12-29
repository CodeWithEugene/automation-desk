"""Flood gauge early warning. See ../README.md."""
import math
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

LABELS = ["No flooding", "Action stage", "Minor flooding", "Moderate flooding", "Major flooding"]
NOTICE = "Automated notice from provisional gauge data. Follow official National Weather Service warnings."
LIMITS = {"spikeFt": 2, "staleMinutes": 120, "rateWindowHours": 2, "projectionHours": 3, "lookaheadHours": 48, "forecastFirmHours": 24,
          "forecastMaxAgeHours": 30, "hysteresisFt": 0.3, "holdMinutes": 180, "updateHours": 6, "ackMinutes": 15, "datumToleranceFt": 0.5}
UTC = lambda column: f"""to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI"Z"') AS {column}"""
READ_STATE = f"""SELECT gauge_id, level, {UTC('opened_at')}, {UTC('notified_at')}, peak_ft::float8 AS peak_ft, page_key,
    {UTC('escalated_at')}, faults, {UTC('faults_at')}, stages FROM flood_state"""
SAVE_STATE = """INSERT INTO flood_state (gauge_id, level, opened_at, notified_at, peak_ft, page_key, escalated_at, faults, faults_at, stages)
    SELECT "gaugeId", level, "openedAt", "notifiedAt", "peakFt", "pageKey", "escalatedAt", faults, "faultsAt", stages
    FROM json_to_recordset($1::json) AS r("gaugeId" text, level int, "openedAt" timestamptz, "notifiedAt" timestamptz, "peakFt" numeric, "pageKey" text, "escalatedAt" timestamptz, faults text, "faultsAt" timestamptz, stages jsonb)
    ON CONFLICT (gauge_id) DO UPDATE SET level = excluded.level, opened_at = excluded.opened_at, notified_at = excluded.notified_at, peak_ft = excluded.peak_ft, page_key = excluded.page_key,
    escalated_at = excluded.escalated_at, faults = excluded.faults, faults_at = excluded.faults_at, stages = coalesce(excluded.stages, flood_state.stages) RETURNING gauge_id"""
SAVE_LOG = """INSERT INTO flood_log (decided_at, gauge_id, level, basis, action, stage_ft, rate_ft_per_hour, crest_ft, faults)
    SELECT "decidedAt", "gaugeId", level, basis, action, "stageFt", "rateFtPerHour", "crestFt", faults
    FROM json_to_recordset($1::json) AS r("decidedAt" timestamptz, "gaugeId" text, level int, basis text, action text, "stageFt" numeric, "rateFtPerHour" numeric, "crestFt" numeric, faults text)
    ON CONFLICT (decided_at, gauge_id) DO NOTHING RETURNING gauge_id"""


# Collect

def iso(t): return datetime.fromisoformat(t).astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%MZ")
def limit(v): return v if isinstance(v, (int, float)) and not isinstance(v, bool) else None
def real(v): return v if limit(v) is not None and v > -900 else None  # the NWS writes -999 and -9999 for "none"
def first(*values): return next((v for v in values if v is not None), None)


def readings_of(gauge, usgs, nws):
    """A site can carry several stage sensors, such as pool and tailwater. Use the one that agrees with the NWS."""
    series = {}
    for p in usgs:
        if p["monitoring_location_id"] != f"USGS-{gauge['usgsId']}" or p["unit_of_measure"] != "ft" or p["value"] in (None, ""): continue
        try: ft = float(p["value"])
        except ValueError: continue
        if ft > -900: series.setdefault(p["time_series_id"], {})[iso(p["time"])] = ft
    lists = [[{"time": t, "ft": ft} for t, ft in sorted(s.items())] for _, s in sorted(series.items())]
    return min(lists, key=lambda s: abs(s[-1]["ft"] - nws["ft"]) if nws else 0, default=[])


def build_input(k):
    now = k.now()
    gauges = {}
    for g in k.sheet_rows("Read gauge list", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Gauges"):
        if g["nwsId"]: gauges.setdefault(g["nwsId"], {**g, "usgsId": str(g["usgsId"]).zfill(8)})  # a sheet may drop the leading zero
    if not gauges: raise SystemExit("The Gauges tab has no rows with an nwsId")
    states = {r["gauge_id"]: r for r in k.sql_rows("Read gauge state", READ_STATE)}
    usgs = k.fetch("Fetch USGS stages", "GET", "https://api.waterdata.usgs.gov/ogcapi/v1/collections/continuous/items", auth="header:X-Api-Key:USGS_API_KEY", query={
        "f": "json", "monitoring_location_id": ",".join(f"USGS-{g['usgsId']}" for g in gauges.values()), "parameter_code": "00065", "time": "PT6H",
        "properties": "monitoring_location_id,time_series_id,time,value,unit_of_measure", "limit": 10000})
    usgs = [f["properties"] for f in usgs["features"]]
    pages = k.fetch("Fetch open pages", "GET", "https://api.pagerduty.com/incidents", auth="header:Authorization:PAGERDUTY_AUTH", query={
        "service_ids[]": k.setting("PAGERDUTY_SERVICE", "YOUR_SERVICE_ID"), "statuses[]": "triggered", "limit": 100})

    def nws_get(step, i, path):
        try: return k.fetch(step, "GET", f"https://api.water.noaa.gov/nwps/v1/gauges/{path}", item=i)
        except RuntimeError: return {}  # the USGS stage and the saved flood stages still work

    default_rise, out = k.setting("DEFAULT_RISE_LIMIT", 1), []
    for i, (gid, g) in enumerate(gauges.items()):
        info, f = nws_get("Fetch flood stages", i, quote(gid, safe="")), nws_get("Fetch river forecast", i, quote(gid, safe="") + "/stageflow/forecast")
        s = states.get(gid, {})
        nws_stages, seen = info.get("flood", {}).get("categories") or {}, info.get("status", {}).get("observed") or {}
        nws = {"ft": seen["primary"], "time": iso(seen["validTime"])} if real(seen.get("primary")) is not None and seen.get("primaryUnit") == "ft" else None
        points = [{"time": iso(p["validTime"]), "ft": p["primary"]} for p in f["data"] if real(p["primary"]) is not None] if f.get("primaryUnits") == "ft" else []
        out.append({
            "id": gid, "name": g["name"], "contact": g.get("contactEmail") or "", "riseLimit": first(limit(g.get("riseFtPerHour")), default_rise),
            "stages": [first(limit(g.get(f"{c}Ft")), real(nws_stages.get(c, {}).get("stage")), (s.get("stages") or [None] * 4)[n]) for n, c in enumerate(("action", "minor", "moderate", "major"))],
            "nws": nws, "readings": readings_of(g, usgs, nws), "forecast": {"issued": iso(f["issuedTime"]), "points": points} if points else None,
            "state": {"level": s.get("level") or 0, "openedAt": s.get("opened_at"), "notifiedAt": s.get("notified_at"), "peakFt": s.get("peak_ft"), "pageKey": s.get("page_key"),
                      "escalatedAt": s.get("escalated_at"), "faults": s["faults"].split(",") if s.get("faults") else [], "faultsAt": s.get("faults_at")}})
    return {"now": iso(now), "gauges": out, "openPages": [{"key": p["incident_key"], "createdAt": iso(p["created_at"])} for p in pages["incidents"]], "settings": k.setting("LIMITS", LIMITS)}


# Decide

def minutes(start, end): return (datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds() / 60
def utc(t): return f"{t[:10]} {t[11:16]} UTC"


def clean(readings, spike_ft):
    """Drops one-reading spikes. A jump in the newest reading cannot be judged yet, so it is held back and reported."""
    def keep(i):
        if i == 0 or i == len(readings) - 1: return True
        a, r, b = (readings[j]["ft"] for j in (i - 1, i, i + 1))
        return not (abs(r - a) > spike_ft and abs(r - b) > spike_ft and (r - a) * (r - b) > 0 and abs(a - b) <= spike_ft)
    kept = [r for i, r in enumerate(readings) if keep(i)]
    if len(kept) < 2 or abs(kept[-1]["ft"] - kept[-2]["ft"]) <= spike_ft or minutes(kept[-2]["time"], kept[-1]["time"]) > 30: return kept, None
    return kept[:-1], {"from": kept[-2]["ft"], "to": kept[-1]["ft"]}


def rise_rate(readings, window_hours):
    """Least-squares slope in ft per hour, so that waves and rounding do not look like a rise."""
    points = [(-minutes(r["time"], readings[-1]["time"]) / 60, r["ft"]) for r in readings]
    points = [p for p in points if p[0] >= -window_hours]
    if len(points) < 4 or -points[0][0] < window_hours / 2: return None
    mx, my = total(x for x, _ in points) / len(points), total(y for _, y in points) / len(points)
    return total((x - mx) * (y - my) for x, y in points) / total((x - mx) * (x - mx) for x, _ in points)


def total(values):
    """A plain loop, because Python's sum() corrects rounding errors that the other versions keep."""
    s = 0.0
    for v in values: s += v
    return s


def find_faults(g, cfg, now, kept, jump, stage, ordered, usable):
    faults = []
    if not kept: faults.append(("no-data", "no usable reading in the last 6 hours"))
    elif stage is None: faults.append(("stale", f"the last reading, {num(kept[-1]['ft'])} ft, is {num(rnd(minutes(kept[-1]['time'], now) / 60, 1))} h old"))
    if jump: faults.append(("jump", f"jumped from {num(jump['from'])} to {num(jump['to'])} ft in one reading, waiting for the next reading to confirm it"))
    if not ordered: faults.append(("order", "flood stages are out of order"))
    elif not usable: faults.append(("stages", "no flood stages in the gauge list or from the National Weather Service"))
    if not g["contact"]: faults.append(("contact", "no contact email in the gauge list"))
    # The two services should show the same water. If not, the stages may belong to another datum or sensor.
    if g["nws"] and kept:
        off = lambda r: abs(minutes(r["time"], g["nws"]["time"]))
        near = min(kept, key=off)
        if off(near) <= 30 and abs(rnd(near["ft"] - g["nws"]["ft"], 2)) > cfg["datumToleranceFt"]:
            faults.append(("datum", f"USGS reads {num(near['ft'])} ft where the National Weather Service shows {num(g['nws']['ft'])} ft, so the flood stages may not apply"))
    return faults


def assess(g, now, open_pages, cfg):
    state, name = g["state"], g["name"]
    known = [s for s in g["stages"] if s is not None]
    ordered = all(b > a for a, b in zip(known, known[1:]))
    stages = g["stages"] if ordered else [None] * 4
    usable = ordered and bool(known)
    category = lambda ft: max((i for i, s in enumerate(stages, 1) if s is not None and ft >= s), default=0)

    kept, jump = clean(g["readings"], cfg["spikeFt"])
    stage = kept[-1]["ft"] if kept and minutes(kept[-1]["time"], now) <= cfg["staleMinutes"] else None
    rate = None if stage is None else rise_rate(kept, cfg["rateWindowHours"])
    faults = find_faults(g, cfg, now, kept, jump, stage, ordered, usable)

    observed = 0 if stage is None else category(stage)
    following = next((i for i, s in enumerate(stages, 1) if i > observed and s is not None), 0)
    projected, fast_only = 0, False
    if rate is not None and rate >= g["riseLimit"]:
        ahead = category(stage + rate * cfg["projectionHours"])
        projected = max(1, min(ahead, following or observed))  # a straight line is trusted for one category only
        fast_only = ahead == 0
    crest, forecast = None, 0
    if g["forecast"] and minutes(g["forecast"]["issued"], now) <= cfg["forecastMaxAgeHours"] * 60:
        points = [p for p in g["forecast"]["points"] if 0 < minutes(now, p["time"]) <= cfg["lookaheadHours"] * 60]
        crest = max(points, key=lambda p: p["ft"], default=None)
        forecast = category(crest["ft"]) if crest else 0
        if forecast > 1 and minutes(now, next(p["time"] for p in points if p["ft"] >= stages[forecast - 1])) > cfg["forecastFirmHours"] * 60: forecast = 1

    level = max(observed, projected, forecast)
    basis = "none" if level == 0 else "observed" if observed == level else ("rise" if fast_only else "projected") if projected == level else "forecast"
    if state["level"] > level:
        line = stages[state["level"] - 1]
        blind = stage is None or (not usable and state["level"] >= 2)
        if blind or (line is not None and stage > line - cfg["hysteresisFt"]) or minutes(state["notifiedAt"], now) < cfg["holdMinutes"]: level, basis = state["level"], "held"

    kind = "none"
    if level > state["level"]: kind = "raise" if state["level"] else "new"
    elif level < state["level"]: kind = "lower" if level else "clear"
    elif level >= 2 and minutes(state["notifiedAt"], now) >= cfg["updateHours"] * 60: kind = "update"

    opened = None if level == 0 else state["openedAt"] if state["level"] else now
    peak = max((x for x in (state["peakFt"], stage) if x is not None), default=None)
    severe = level >= 3 and kind in ("new", "raise")
    page_key = None if level == 0 else f"flood-{g['id']}-{opened}-{level}" if severe else state["pageKey"]

    change = None
    if kind != "none":
        label = LABELS[level]
        title = {"clear": f"Back below action stage at {name}", "lower": f"Down to {label.lower()} at {name}", "update": f"Still {label.lower()} at {name}"}.get(kind)
        if not title: title = f"Fast rise at {name}" if basis == "rise" else f"{label} { {'observed': 'reached', 'projected': 'expected soon', 'forecast': 'forecast'}[basis]} at {name}"
        lines = []
        if stage is None: lines.append("No current reading from this gauge.")
        else:
            r = None if rate is None else rnd(rate, 1)
            trend = "trend unknown" if r is None else f"rising {num(r)} ft/h" if r >= 0.1 else f"falling {num(abs(r))} ft/h" if r <= -0.1 else "steady"
            lines.append(f"Stage {num(stage)} ft at {utc(kept[-1]['time'])}, {trend}.")
            if following and kind != "clear":
                hours = rnd((stages[following - 1] - stage) / rate, 1) if r is not None and r >= 0.1 else None
                away = f", about {num(hours)} h away at this rate" if hours is not None and hours <= 24 else ""
                lines.append(f"{LABELS[following]} starts at {num(stages[following - 1])} ft{away}.")
        if crest and category(crest["ft"]): lines.append(f"Forecast crest {num(crest['ft'])} ft ({LABELS[category(crest['ft'])].lower()}) at {utc(crest['time'])}.")
        if kind == "clear" and peak is not None: lines.append(f"The highest stage seen was {num(peak)} ft.")
        worst = max(level, state["level"])
        change = {"gaugeId": g["id"], "name": name, "kind": kind, "route": "clear" if kind == "clear" else "severe" if severe else "flood" if worst >= 2 else "watch", "level": level, "previousLevel": state["level"],
                  "basis": basis, "contact": g["contact"], "email": bool(g["contact"]) and worst >= 2, "pageKey": page_key if severe else None, "title": title, "text": "\n".join([*lines, NOTICE])}

    codes = [c for c, _ in faults]
    tell = any(c not in state["faults"] for c in codes) or (bool(codes) and minutes(state["faultsAt"], now) >= 1440)
    blind_in_flood = state["level"] >= 2 and ("stale" in codes or "no-data" in codes)
    fault = {"gaugeId": g["id"], "name": name, "codes": ",".join(codes), "page": blind_in_flood or bool(jump and jump["to"] > jump["from"] and category(jump["to"]) >= 2), "ticket": any(c != "jump" for c in codes),
             "key": f"gauge-{g['id']}-{now}", "title": f"Gauge problem at {name}{' during high water' if blind_in_flood else ''}", "text": "\n".join(f"- {t}" for _, t in faults)} if tell else None

    page = next((p for p in open_pages if p["key"] == state["pageKey"]), None)
    waited = math.floor(minutes(page["createdAt"], now)) if page else 0
    late = page is not None and page_key == state["pageKey"] and state["escalatedAt"] is None and waited >= cfg["ackMinutes"]
    seen = ", no current reading" if stage is None else f", {num(stage)} ft"
    escalation = {"gaugeId": g["id"], "name": name, "title": f"Unanswered flood page for {name}",
                  "text": f"Nobody has acknowledged the page after {waited} minutes. Current level: {LABELS[level].lower()}{seen}. Please call the duty officer."} if late else None

    row = {"decidedAt": now, "gaugeId": g["id"], "level": level, "basis": basis, "action": kind, "stageFt": stage, "rateFtPerHour": None if rate is None else rnd(rate, 2), "crestFt": crest["ft"] if crest else None,
           "openedAt": opened, "notifiedAt": now if kind != "none" else state["notifiedAt"] if level else None, "peakFt": peak if level else None, "pageKey": page_key,
           "escalatedAt": now if late else state["escalatedAt"] if page_key == state["pageKey"] else None, "faults": ",".join(codes), "faultsAt": now if tell else state["faultsAt"] if codes else None, "stages": g["stages"] if usable else None}
    return change, fault, escalation, row


def run(data):
    results = [assess(g, data["now"], data["openPages"], data["settings"]) for g in data["gauges"]]
    changes, faults, escalations, rows = ([r[i] for r in results if r[i] is not None] for i in range(4))
    return {"highestLevel": max((r["level"] for r in rows), default=0), "changes": changes, "faults": faults, "escalations": escalations, "rows": rows}


# Act

def send_page(k, step, title, key, text):
    k.send(step, "POST", "https://api.pagerduty.com/incidents", auth="header:Authorization:PAGERDUTY_AUTH", headers={"From": k.setting("PAGERDUTY_FROM", "duty@example.com")}, body={"incident": {
        "type": "incident", "title": title, "service": {"id": k.setting("PAGERDUTY_SERVICE", "YOUR_SERVICE_ID"), "type": "service_reference"}, "body": {"type": "incident_body", "details": text},
        "urgency": "high", "incident_key": key}})


def act(k, _data, out):
    channel = k.setting("SLACK_CHANNEL", "#flood-watch")
    posts = {"clear": ("Post all clear", ":white_check_mark:"), "watch": ("Post watch note", ":eyes:"), "flood": ("Post flood alert", ":rotating_light:"), "severe": ("Post flood alert", ":rotating_light:")}
    for c in out["changes"]:
        if c["route"] == "severe": send_page(k, "Page duty officer", c["title"], c["pageKey"], c["text"])
        step, icon = posts[c["route"]]
        k.slack(step, channel, f"{icon} *{c['title']}*\n{c['text']}")
        if c["email"]: k.gmail("Email site contact", c["contact"], c["title"], c["text"])
    for f in out["faults"]:
        if f["page"]: send_page(k, "Page about gauge", f["title"], f["key"], f["text"])
        k.slack("Post gauge problem", channel, f":wrench: *{f['title']}*\n{f['text']}")
        if f["ticket"]: k.send("Open repair ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": f["title"], "description": f["text"]}})
    for e in out["escalations"]:
        k.gmail("Email the deputy", k.setting("DEPUTY_EMAIL", "deputy@example.com"), e["title"], e["text"])
        k.slack("Post escalation", channel, f"<!channel> *{e['title']}*\n{e['text']}")
    # After the messages, so a failed run repeats an alert and never loses one.
    k.sql_write("Save gauge state", SAVE_STATE, [out["rows"]])
    k.sql_write("Log decisions", SAVE_LOG, [out["rows"]])
    k.send("Ping the watchdog", "GET", k.setting("HEARTBEAT_URL", "https://hc-ping.com/YOUR_CHECK_ID"))


if __name__ == "__main__":
    main(build_input, run, act)
