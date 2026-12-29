"""Weather go or no-go for field crews. See ../README.md."""
import math
import sys
from datetime import date, datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

FIELDS = {"gust": "wind_gusts_10m", "rain": "precipitation", "temp": "temperature_2m", "feels": "apparent_temperature", "dew": "dew_point_2m", "code": "weather_code"}
SAFETY = ("thunder", "gust", "heat")
THUNDER = (95, 96, 97, 99)  # WMO weather codes

READ_JOBS = """
SELECT j.id, j.crew, j.crew_email, j.crew_phone, j.supplier_email, j.site, j.latitude::float8, j.longitude::float8, j.task, to_char(j.work_date, 'YYYY-MM-DD') AS work_date,
j.start_hour, j.duration_hours, j.earliest_hour, j.latest_hour,
(SELECT json_build_object('maxGustMs', l.max_gust_ms, 'maxRainMm', l.max_rain_mm, 'minTempC', l.min_temp_c, 'maxFeelsC', l.max_feels_c, 'minDewSpreadC', l.min_dew_spread_c, 'dryHoursAfter', l.dry_hours_after) FROM task_limits l WHERE l.task = j.task) AS limits,
(SELECT json_build_object('outcome', c.outcome, 'date', c.for_date, 'hour', c.for_hour) FROM weather_calls c WHERE c.job_id = j.id AND c.told_at IS NOT NULL ORDER BY c.run_at DESC LIMIT 1) AS last_told,
(SELECT json_build_object('date', c.for_date, 'hour', c.for_hour, 'toDate', c.to_date, 'toHour', c.to_hour) FROM weather_calls c WHERE c.job_id = j.id AND c.answer = 'rejected' ORDER BY c.run_at DESC LIMIT 1) AS refused,
(SELECT coalesce(json_agg(DISTINCT to_char(o.work_date, 'YYYY-MM-DD')), '[]'::json) FROM jobs o WHERE o.crew = j.crew AND o.id <> j.id AND o.status = 'planned') AS crew_busy
FROM jobs j WHERE j.status = 'planned' AND j.work_date BETWEEN current_date - 1 AND current_date + 2 ORDER BY j.work_date, j.start_hour, j.id"""
SAVE_CALLS = """
INSERT INTO weather_calls (run_at, job_id, outcome, route, for_date, for_hour, to_date, to_hour, reasons)
SELECT $1::timestamptz, r."jobId", r.outcome, r.route, r.date, r.hour, r."toDate", r."toHour", r.reasons
FROM json_to_recordset($2::json) AS r("jobId" text, outcome text, route text, date text, hour int, "toDate" text, "toHour" int, reasons json)
ON CONFLICT (run_at, job_id) DO NOTHING RETURNING job_id"""
MOVE_JOBS = """
UPDATE jobs SET work_date = coalesce(r."toDate"::date, jobs.work_date), start_hour = coalesce(r."toHour", jobs.start_hour), status = CASE WHEN r."toDate" IS NULL THEN 'on_hold' ELSE 'planned' END
FROM json_to_recordset($1::json) AS r("jobId" text, date text, hour int, "toDate" text, "toHour" int)
WHERE jobs.id = r."jobId" AND jobs.status = 'planned' AND jobs.work_date = r.date::date AND jobs.start_hour = r.hour RETURNING jobs.id"""

hh = lambda h: f"{h:02d}:00"
office = lambda k: k.setting("OFFICE_CHANNEL", "#site-planning")


# Collect

def faults(j):
    between = lambda v, low, high: isinstance(v, (int, float)) and low <= v <= high
    out = []
    if not between(j["latitude"], -90, 90) or not between(j["longitude"], -180, 180): out.append("no usable coordinates")
    if (not between(j["earliest_hour"], 0, 23) or not between(j["latest_hour"], 1, 24) or not between(j["duration_hours"], 1, math.inf)
            or not between(j["start_hour"], j["earliest_hour"], j["latest_hour"] - j["duration_hours"])): out.append("the hours do not fit together")
    if "@" not in (j["crew_email"] or ""): out.append("no crew email")
    return out


def build_input(k):
    now, good, broken = k.now(), [], []
    for j in k.sql_rows("Read planned jobs", READ_JOBS):
        if not j.get("id"): continue
        if bad := faults(j): broken.append(f"- {j['id']}, {j['site']}: {', '.join(bad)}")  # one bad coordinate would make the whole forecast request fail
        else: good.append(j)
    if broken:
        k.slack("Report broken rows", office(k), "No weather check is possible for these jobs. Fix the rows:\n" + "\n".join(broken))
    if not good:
        k.sql_write("Log quiet run", "INSERT INTO weather_runs (run_at, jobs) VALUES ($1, 0) RETURNING run_at", [now])
        k.stop("No job to check")

    sites = k.fetch("Fetch two forecasts", "GET", "https://api.open-meteo.com/v1/forecast", query={
        "latitude": ",".join(num(j["latitude"]) for j in good), "longitude": ",".join(num(j["longitude"]) for j in good),
        "hourly": "temperature_2m,apparent_temperature,dew_point_2m,precipitation,wind_gusts_10m,weather_code", "models": "ecmwf_ifs025,icon_seamless",
        "wind_speed_unit": "ms", "timezone": "auto", "forecast_days": "5"})
    sites = sites if isinstance(sites, list) else [sites]  # a single site comes back as an object
    jobs = []
    for j, site in zip(good, sites, strict=True):
        local = datetime.fromisoformat(now) + timedelta(seconds=site["utc_offset_seconds"])
        jobs.append({
            "id": j["id"], "crew": j["crew"], "crewEmail": j["crew_email"], "crewPhone": j["crew_phone"] or "", "supplierEmail": j["supplier_email"] or "", "site": j["site"], "task": j["task"],
            "date": j["work_date"], "hour": j["start_hour"], "durationHours": j["duration_hours"], "earliest": j["earliest_hour"], "latest": j["latest_hour"],
            "limits": j["limits"], "lastTold": j["last_told"], "refused": j["refused"], "crewBusy": j["crew_busy"], "localNow": local.strftime("%Y-%m-%dT%H:%M"),
            "models": [{"name": name, **{key: site["hourly"].get(f"{field}_{model}", []) for key, field in FIELDS.items()}} for name, model in (("ECMWF", "ecmwf_ifs025"), ("ICON", "icon_seamless"))]})
    return {"now": now, "jobs": jobs, "settings": {"finalHours": k.setting("FINAL_HOURS", 14), "noticeHours": k.setting("NOTICE_HOURS", 2), "workDays": k.setting("WORK_DAYS", [1, 2, 3, 4, 5])}}


# Decide

def at(series, i): return series[i] if i < len(series) else None


def hour_of(model, i):
    """Forecast values of one working hour, or None when any is missing.

    Gusts and rain are stamped at the end of the hour they cover. The rest are readings at a moment, so both ends of the hour count."""
    v = {"gust": at(model["gust"], i + 1), "rain": at(model["rain"], i + 1), **{key: (at(model[key], i), at(model[key], i + 1)) for key in ("temp", "feels", "dew", "code")}}
    return None if v["gust"] is None or v["rain"] is None or any(None in v[key] for key in ("temp", "feels", "dew", "code")) else v


def breaches(v, limits):
    """Every limit that one working hour breaks, as (kind, value, limit). A limit left blank is not checked."""
    spread = rnd(min(t - d for t, d in zip(v["temp"], v["dew"])), 1)
    checks = [("gust", v["gust"], limits["maxGustMs"], 1), ("heat", max(v["feels"]), limits["maxFeelsC"], 1), ("rain", v["rain"], limits["maxRainMm"], 1),
              ("cold", min(v["temp"]), limits["minTempC"], -1), ("dew", spread, limits["minDewSpreadC"], -1)]
    thunder = [("thunder", 0, 0)] if any(c in THUNDER for c in v["code"]) else []
    return thunder + [(kind, value, limit) for kind, value, limit, sign in checks if limit is not None and sign * value > sign * limit]


def assess(job, start):
    """Does the job fit if it starts at hour `start`, counted from local midnight today? Each forecast model answers separately."""
    end, limits, results = start + job["durationHours"], job["limits"], []
    for model in job["models"]:
        found, gust, rain, known = [], 0, 0, True
        for i in range(start, end):
            v = hour_of(model, i)
            if v is None: known = False; continue
            gust, rain = max(gust, v["gust"]), rain + v["rain"]
            found += [{"kind": kind, "value": value, "limit": limit, "hour": i % 24, "model": model["name"]} for kind, value, limit in breaches(v, limits)]
        if limits["maxRainMm"] is not None:
            for i in range(end, end + limits["dryHoursAfter"]):
                wet = at(model["rain"], i + 1)
                if wet is None: known = False
                elif wet > limits["maxRainMm"]: found.append({"kind": "drying", "value": wet, "limit": limits["dryHoursAfter"], "hour": i % 24, "model": model["name"]})
        results.append((known, found, gust, rain))
    clear = sum(not r[1] for r in results)
    state = "unknown" if not results or not all(r[0] for r in results) else "clear" if clear == len(results) else "split" if clear else "bad"
    return {"state": state, "found": [f for r in results for f in r[1]], "gust": max([0, *(r[2] for r in results)]), "rain": rnd(max([0, *(r[3] for r in results)]), 1)}


def best_start(job, day, earliest):
    """The clear start nearest to the planned hour on one day. A tie goes to the earlier start."""
    hours = [h for h in range(max(job["earliest"], earliest), job["latest"] - job["durationHours"] + 1) if assess(job, day * 24 + h)["state"] == "clear"]
    return min(hours, key=lambda h: (abs(h - job["hour"]), h), default=None)


def explain(found, models):
    """One line for each kind of problem, with its worst hour and the models that show it."""
    lines = []
    for kind in ("thunder", "gust", "heat", "rain", "cold", "dew", "drying"):
        hits = [f for f in found if f["kind"] == kind]
        if not hits: continue
        w = (min if kind in ("cold", "dew") else max)(hits, key=lambda f: f["value"])
        value, limit, when = num(w["value"]), num(w["limit"]), hh(w["hour"])
        text = {"thunder": f"thunder around {when}", "gust": f"gusts of {value} m/s from {when} (limit {limit})", "heat": f"feels like {value} °C around {when} (limit {limit})",
                "rain": f"{value} mm of rain from {when} (limit {limit} mm an hour)", "cold": f"{value} °C around {when} (needs {limit})",
                "dew": f"only {value} °C above the dew point around {when} (needs {limit})", "drying": f"{value} mm of rain from {when}, inside the {limit} dry hours needed after finishing"}[kind]
        names = [m["name"] for m in models if any(f["model"] == m["name"] for f in hits)]
        lines.append(f"{text}, {'in every forecast' if len(names) == len(models) else 'only in ' + ' and '.join(names)}")
    return lines


def decide(job, cfg):
    planned, today = date.fromisoformat(job["date"]), date.fromisoformat(job["localNow"][:10])
    day, now_hour = (planned - today).days, int(job["localNow"][11:13]) + int(job["localNow"][14:16]) / 60
    start = day * 24 + job["hour"]
    if start <= now_hour: return None  # already under way
    base = {"toDate": job["date"], "toHour": job["hour"], "reasons": [], "gust": None, "rain": None, "safety": False}
    if not job["limits"]: return {**base, "outcome": "check", "reasons": [f"no weather limits are set for {job['task']}"]}
    plan = assess(job, start)
    if plan["state"] == "unknown": return {**base, "outcome": "check", "reasons": ["the forecast has gaps in the hours of this job"]}
    seen = {**base, "gust": plan["gust"], "rain": plan["rain"], "reasons": explain(plan["found"], job["models"]), "safety": any(f["kind"] in SAFETY for f in plan["found"])}
    if plan["state"] == "clear": return {**seen, "outcome": "go"}
    if plan["state"] == "split" and start - now_hour > cfg["finalHours"]: return {**seen, "outcome": "watch"}

    same_day = best_start(job, day, math.ceil(now_hour + cfg["noticeHours"]) - day * 24)
    if same_day is not None: return {**seen, "outcome": "move", "toHour": same_day}
    for d in range(day + 1, min(len(m["gust"]) for m in job["models"]) // 24):
        other = planned + timedelta(days=d - day)
        if other.isoweekday() % 7 not in cfg["workDays"] or other.isoformat() in job["crewBusy"]: continue
        hour = best_start(job, d, 0)
        if hour is not None: return {**seen, "outcome": "postpone", "toDate": other.isoformat(), "toHour": hour}
    return {**seen, "outcome": "postpone", "toDate": None, "toHour": None}


def describe(job, d):
    """(subject, text for the crew, line for the board)"""
    title, plan, end = f"{job['task']} at {job['site']}", f"{job['date']} {hh(job['hour'])}", hh(job["hour"] + job["durationHours"])
    hello, why, short = f"Hello {job['crew']},\n\n", "\n".join(f"- {r}" for r in d["reasons"]), "; ".join(d["reasons"])
    if d["outcome"] == "go":
        return f"Go: {title}, {plan}", (f"{hello}Both forecasts are clear for {title} on {plan} to {end}.\nHighest gust {num(d['gust'])} m/s, total rain {num(d['rain'])} mm in the worse forecast.\n\n"
            "This is a forecast, not a measurement. Stop if conditions on site pass your limits, and for 30 minutes after any thunder."), f"GO {title}, {plan}"
    if d["outcome"] == "watch":
        return f"Not confirmed: {title}, {plan}", f"{hello}The forecasts disagree about {title} on {plan} to {end}:\n{why}\n\nPrepare, but do not travel until the next check confirms it.", f"WAIT {title}, {plan}: {short}"
    if d["outcome"] == "check":
        return "", f"{title} on {plan} has no weather call, because {' and '.join(d['reasons'])}. Please decide by hand.", f"CHECK {title}, {plan}: {short}"
    target = f"{d['toDate']} {hh(d['toHour'])}" if d["toDate"] else None
    after = f"The new start is {target}. You will get a weather call for it." if target else "No later slot in the forecast works. The office will call you with a new date."
    return (f"New time: {title}, {target}" if target else f"On hold: {title}"), f"{hello}{title} on {plan} is off:\n{why}\n\n{after}", f"CHANGE {title}, {plan} to {target or 'on hold'}: {short}"


def supplier_text(job, d):
    ask = (f"move the delivery for {job['site']} from {job['date']} to {d['toDate']}, for a start at {hh(d['toHour'])}" if d["toDate"]
           else f"hold the delivery for {job['site']} on {job['date']}. We will call with a new date")
    return f"Please {ask}. The weather does not allow the work as planned."


def same_plan(job, p): return p is not None and p["date"] == job["date"] and p["hour"] == job["hour"]


def run(data):
    calls = []
    for job in data["jobs"]:
        d = decide(job, data["settings"])
        if d is None: continue
        change = d["outcome"] in ("move", "postpone")
        told = job["lastTold"]["outcome"] if same_plan(job, job["lastTold"]) else None
        refused = change and same_plan(job, job["refused"]) and (job["refused"]["toDate"], job["refused"]["toHour"]) == (d["toDate"], d["toHour"])
        repeat = not change and d["outcome"] != "check" and told == d["outcome"]
        route = "quiet" if refused or repeat else "change" if change else d["outcome"]
        hold = route == "change" and told in ("go", "watch")
        subject, text, board = describe(job, d)
        calls.append({"jobId": job["id"], **{key: job[key] for key in ("crew", "crewEmail", "crewPhone", "supplierEmail", "site", "task", "date", "hour")}, "route": route, "outcome": d["outcome"],
                      "toDate": d["toDate"], "toHour": d["toHour"], "safety": d["safety"], "hold": hold, "reasons": d["reasons"], "subject": subject, "text": text, "board": board,
                      "sms": f"HOLD: {job['task']} at {job['site']}, {job['date']} {hh(job['hour'])}. {d['reasons'][0]}. Do not start until the office calls." if hold else "",
                      "supplierText": supplier_text(job, d) if change and job["supplierEmail"] else ""})
    changes = [c for c in calls if c["route"] == "change"]
    parts = [f"{len(changes)} job(s) cannot run as planned. Approve all of these changes?"] + [
        f"\n*{c['site']}*, {c['task']}, {c['crew']}{' (safety)' if c['safety'] else ''}\n{c['date']} {hh(c['hour'])} to {c['toDate'] + ' ' + hh(c['toHour']) if c['toDate'] else 'on hold, no slot in the forecast'}"
        f"{', supplier will be told' if c['supplierEmail'] else ''}\n" + "\n".join(f"- {r}" for r in c["reasons"]) for c in changes]
    return {"calls": calls, "changes": len(changes), "question": "\n".join(parts) if changes else "",
            "board": "\n".join(["Weather calls", *(f"- {c['board']}" for c in calls)]) if calls else "Weather calls: every job in the list has already started."}


# Act

def act(k, data, out):
    now, channel, calls = data["now"], office(k), out["calls"]
    told = lambda c: k.sql_write("Mark as told", "UPDATE weather_calls SET told_at = now() WHERE run_at = $1 AND job_id = $2 RETURNING job_id", [now, c["jobId"]])
    k.sql_write("Save every call", SAVE_CALLS, [now, calls])
    k.slack("Post the board", channel, out["board"])
    for c in calls:
        if c["route"] in ("go", "watch"):
            k.gmail("Email go" if c["route"] == "go" else "Email not confirmed", c["crewEmail"], c["subject"], c["text"])
            told(c)
        elif c["route"] == "check":
            k.slack("Ask for a manual call", channel, f":grey_question: {c['text']}")
        elif c["hold"]:  # goes out before anyone approves the new time
            sid = k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID")
            k.send("Text the crew to hold", "POST", f"https://api.twilio.com/2010-04-01/Accounts/{sid}/Messages.json", {"From": k.setting("SMS_FROM", "+15005550006"), "To": c["crewPhone"], "Body": c["sms"]},
                   headers={"content-type": "application/x-www-form-urlencoded"}, auth="basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN")
            told(c)
    if not out["changes"]: return

    approved = k.approval("Ask the dispatcher", channel, out["question"])
    k.sql_write("Record the answer", "UPDATE weather_calls SET answer = $2 WHERE run_at = $1 AND route = 'change' RETURNING job_id", [now, "approved" if approved else "rejected"])
    if not approved:
        held = ", ".join(f"{c['crew']} {c['crewPhone']}" for c in calls if c["hold"]) or "none"
        k.slack("Say the plan stands", channel, f"The plan stands. These crews were told to hold, so call them yourself: {held}")
        return
    changes = [c for c in calls if c["route"] == "change"]
    moved = [r["id"] for r in k.sql_write("Move the jobs", MOVE_JOBS, [changes])]
    for c in changes:
        if c["jobId"] not in moved: continue  # the job changed after the question was asked
        k.gmail("Email the new plan", c["crewEmail"], c["subject"], c["text"])
        if c["supplierEmail"]: k.gmail("Email the supplier", c["supplierEmail"], f"Delivery change: {c['site']}, {c['date']}", c["supplierText"])


if __name__ == "__main__":
    main(build_input, run, act)
