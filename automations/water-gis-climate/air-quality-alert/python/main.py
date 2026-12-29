"""Air quality alerts per site from monitors and a model, with persistence. See ../README.md."""
import math
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num

STATE_COLUMNS = ["siteId", "alerted", "below", "sentAt", "headsUpAt", "dataDown", "updatedAt"]
# Upper PM2.5 limits (ug/m3) and AQI bounds of the six US AQI categories, 2024 table.
BANDS = [(0, 9, 0, 50), (9.1, 35.4, 51, 100), (35.5, 55.4, 101, 150), (55.5, 125.4, 151, 200), (125.5, 225.4, 201, 300), (225.5, 325.4, 301, 500)]
NAMES = ["Good", "Moderate", "Unhealthy for sensitive groups", "Unhealthy", "Very unhealthy", "Hazardous"]
ADVICE = ["", "", "Keep sensitive people to light, short outdoor activity.", "Move outdoor activity indoors where you can. Sensitive people stay in.",
          "Cancel outdoor activity. Close windows and run filtration.", "Everyone stays indoors. Stop outdoor work that can wait."]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def ops(k): return k.setting("OPS_CHANNEL", "#air-ops")
def when(t): return datetime.fromisoformat(t.replace("Z", "+00:00"))
def iso(t): return t.strftime("%Y-%m-%dT%H:%M:%S.000Z")
def number(v): return v if isinstance(v, (int, float)) and not isinstance(v, bool) else None
def whole(v):
    try: return int(float(v))
    except (TypeError, ValueError): return 0


# Collect

def series(hour, monitor_rows, model):
    """Slot 0 of each list is the newest complete hour."""
    monitor, past, forecast = [None] * 12, [None] * 12, [None] * 6
    for r in monitor_rows:
        ago = (hour - when(r["period"]["datetimeFrom"]["utc"])).total_seconds() / 3600 - 1
        if 0 <= ago < 12 and ago == int(ago): monitor[int(ago)] = number(r["value"])
    for stamp, value in zip(model["time"], model["pm2_5"]):
        ago = (hour - when(stamp + "+00:00")).total_seconds() / 3600
        if 0 <= ago < 12: past[int(ago)] = number(value)
        if -6 <= ago < 0: forecast[int(-ago) - 1] = number(value)
    return monitor, past, forecast


def build_input(k):
    sites, now = k.sheet_rows("Read sites", sheet(k), "Sites"), k.now()
    hour = when(now).astimezone(timezone.utc).replace(minute=0, second=0, microsecond=0)
    last = {r["siteId"]: r for r in k.sheet_rows("Read site state", sheet(k), "State") if r.get("siteId")}
    models = k.fetch("Fetch model forecast", "GET", "https://air-quality-api.open-meteo.com/v1/air-quality", query={
        "latitude": ",".join(str(s["latitude"]) for s in sites), "longitude": ",".join(str(s["longitude"]) for s in sites),
        "hourly": "pm2_5", "past_hours": "12", "forecast_hours": "7"})
    models = models if isinstance(models, list) else [models]
    out = []
    for i, site in enumerate(sites):
        answer = k.fetch("Read monitor", "GET", f"https://api.openaq.org/v3/sensors/{site.get('sensorId') or 0}/hours", item=i, soft=True,
                         query={"datetime_from": iso(hour - timedelta(hours=12)), "limit": "24"}, auth="header:X-API-Key:OPENAQ_API_KEY")
        monitor, past, forecast = series(hour, answer.get("results", []), models[i]["hourly"])
        p = last.get(site["siteId"])
        out.append({"id": site["siteId"], "name": site["name"], "sensitive": str(site["sensitive"]).lower() == "true", "channel": site["channel"], "email": site["email"],
                    "phone": str(site.get("phone") or ""), "monitor": monitor, "model": past, "forecast": forecast,
                    "previous": {"alerted": whole(p["alerted"]), "below": whole(p["below"]), "sentAt": p.get("sentAt") or None, "headsUpAt": p.get("headsUpAt") or None,
                                 "dataDown": str(p.get("dataDown")).lower() == "true"} if p else None})
    cfg = {name: k.setting(env, default) for name, env, default in (("reminderHours", "REMINDER_HOURS", 6), ("clearHours", "CLEAR_HOURS", 3), ("headsUpHours", "HEADS_UP_HOURS", 12), ("stuckHours", "STUCK_HOURS", 6))}
    return {"now": now, "settings": cfg, "sites": out}


# Decide

def truncate(v): return math.floor(v * 10 + 1e-9) / 10
def level_of(v): return next((i for i, b in enumerate(BANDS) if v <= b[1]), 5)


def aqi_of(v):
    lo, hi, a, b = BANDS[level_of(v)]
    return math.floor((b - a) / (hi - lo) * (v - lo) + a + 0.5)


def nowcast(hours):
    """US EPA NowCast over hourly values; hours[0] is the newest complete hour, None where missing."""
    if sum(v is not None for v in hours[:3]) < 2: return None
    known = [v for v in hours if v is not None]
    high, low = max(known), min(known)
    weight = max(0.5, low / high) if high > 0 else 1
    factor, top, bottom = 1.0, 0.0, 0.0
    for v in hours:
        if v is not None:
            top += v * factor
            bottom += factor
        factor *= weight
    return truncate(top / bottom)


def clean(hours, stuck_hours):
    """A sensor that repeats one figure for hours, or reports the impossible, is not evidence."""
    values = [None if v is None or v < 0 or v > 1000 else v for v in hours]
    recent = values[:stuck_hours]
    stuck = len(recent) == stuck_hours and all(v is not None and v == recent[0] for v in recent) and recent[0] > 0
    return ([None] * len(values) if stuck else values), stuck


def assess(site, now, cfg, say, sms):
    """One site's reading and new state. Messages go out through say()."""
    prev = site["previous"] or {"alerted": 0, "below": 0, "sentAt": None, "headsUpAt": None, "dataDown": False}
    state = {"siteId": site["id"], "alerted": prev["alerted"], "below": prev["below"], "sentAt": prev["sentAt"], "headsUpAt": prev["headsUpAt"], "dataDown": False, "updatedAt": now}
    since = lambda t: (when(now) - when(t)).total_seconds() / 3600 if t else math.inf
    values, stuck = clean(site["monitor"], cfg["stuckHours"])
    measured, modelled = nowcast(values), nowcast(site["model"])
    value = measured if measured is not None else modelled
    source = "monitor" if measured is not None else "model"
    name, trigger = site["name"], 2 if site["sensitive"] else 3
    if value is None:
        state["dataDown"] = True
        if not prev["dataDown"]: say(3, "nodata", f"{name}: no usable air data from the monitor or the model. Judge conditions on site.")
        return {"siteId": site["id"], "value": None, "level": None, "source": None}, state

    level = level_of(value)
    notes = []
    if source == "model": notes.append("monitor stuck, model estimate" if stuck else "model estimate, no recent monitor data")
    elif modelled is not None and abs(level_of(modelled) - level) >= 2: notes.append(f"model disagrees: {NAMES[level_of(modelled)]}")
    reading = f"PM2.5 NowCast {num(value)} µg/m³, AQI {aqi_of(value)}, {NAMES[level]}" + (f" ({'; '.join(notes)})" if notes else "")
    if level >= trigger:
        state["below"] = 0
        worse = level > prev["alerted"]
        if worse or since(prev["sentAt"]) >= cfg["reminderHours"]:
            state["alerted"], state["sentAt"] = max(level, prev["alerted"]), now
            route = 1 if level >= 4 and worse else 0
            say(route, "alert" if worse else "reminder", f"{'' if worse else 'Still: '}{name}: {reading}. {ADVICE[level]}")
            if route == 1 and site["phone"]: sms.append({"phone": site["phone"], "text": f"{name}: air is {NAMES[level].lower()} (AQI {aqi_of(value)}). {ADVICE[level]}"})
    elif prev["alerted"] > 0:
        # Several calm hours in a row before standing down, so the message does not flap.
        state["below"] = prev["below"] + 1
        if state["below"] >= cfg["clearHours"]:
            state["alerted"], state["below"] = 0, 0
            say(2, "clear", f"{name}: air has stayed below the action level for {cfg['clearHours']} checks. {reading}. Normal activity can resume.")
    else:
        ahead = next((i for i, v in enumerate(site["forecast"]) if v is not None and level_of(truncate(v)) >= trigger), None)
        if ahead is not None and since(prev["headsUpAt"]) >= cfg["headsUpHours"]:
            state["headsUpAt"] = now
            say(0, "headsup", f"{name}: now {NAMES[level]}. The model expects {NAMES[level_of(truncate(site['forecast'][ahead]))]} in about {ahead + 1} hour(s). Plan an indoor option.")
    return {"siteId": site["id"], "value": value, "level": level, "source": source}, state


def run(data):
    results, messages, states, sms = [], [], [], []
    for site in data["sites"]:
        say = lambda route, kind, text, s=site: messages.append({"route": route, "kind": kind, "siteId": s["id"], "site": s["name"], "channel": s["channel"], "email": s["email"], "text": text})
        result, state = assess(site, data["now"], data["settings"], say, sms)
        results.append(result)
        states.append(state)
    messages.sort(key=lambda m: m["route"])
    return {"results": results, "messages": messages, "states": states, "sms": sms}


# Act

def act(k, _data, out):
    for m in out["messages"]:
        if m["route"] == 0: k.slack("Post advice", m["channel"], m["text"])
        elif m["route"] == 1:
            k.slack("Post severe warning", m["channel"], f":rotating_light: {m['text']}")
            k.gmail("Email site manager", m["email"], f"Severe air quality at {m['site']}", m["text"])
        elif m["route"] == 2: k.slack("Post all clear", m["channel"], m["text"])
        else: k.slack("Report missing data", ops(k), m["text"])
    if out["sms"]:
        listed = "\n".join(f"{m['phone']}: {m['text']}" for m in out["sms"])
        if k.approval("Ask duty manager", ops(k), f"Send these text messages?\n{listed}"):
            account = k.setting("TWILIO_ACCOUNT_SID", "YOUR_ACCOUNT_SID")
            for m in out["sms"]:
                k.send("Send text", "POST", f"https://api.twilio.com/2010-04-01/Accounts/{account}/Messages.json", auth="basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN",
                       headers={"content-type": "application/x-www-form-urlencoded"}, body={"From": k.setting("SMS_FROM", "+15550100000"), "To": m["phone"], "Body": m["text"]})
        else: k.slack("Note texts not sent", ops(k), "Text messages were not approved. Site channels and emails were still sent.")
    k.sheet_append("Save site state", sheet(k), "State", STATE_COLUMNS, out["states"])


if __name__ == "__main__":
    main(build_input, run, act)
