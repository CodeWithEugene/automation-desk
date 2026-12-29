"""Satellite fire alerts for a list of sites. See ../README.md."""
import math
import os
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

FILES = "https://firms.modaps.eosdis.nasa.gov/data/active_fire"
FEEDS = {"Suomi NPP": "suomi-npp-viirs-c2/csv/SUOMI_VIIRS_C2", "NOAA-20": "noaa-20-viirs-c2/csv/J1_VIIRS_C2", "NOAA-21": "noaa-21-viirs-c2/csv/J2_VIIRS_C2", "MODIS": "modis-c6.1/csv/MODIS_C6_1"}
COLUMNS = ["siteId", "at", "action", "level", "distanceKm", "latitude", "longitude"]
LEVELS = ["clear", "watch", "warning", "critical"]
ICONS = {"critical": ":rotating_light:", "warning": ":fire:", "watch": ":eyes:"}
ROUTES = {"critical": "page", "warning": "email", "watch": "post"}


def hours_at(iso): return datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp() / 3600


# Collect

def check_sites(rows, duty_email, duty_phone):
    sites, rejected = [], []
    inside = lambda v, low, high: isinstance(v, (int, float)) and not isinstance(v, bool) and low <= v <= high
    for s in rows:
        problem = None
        if not inside(s.get("latitude"), -90, 90) or not inside(s.get("longitude"), -180, 180): problem = "latitude or longitude is not valid"
        elif not inside(s.get("radiusKm"), 0, 100) or not inside(s.get("alertKm"), 0, 100): problem = "radiusKm and alertKm must be numbers from 0 to 100"
        elif any(o["id"] == str(s["id"]) for o in sites): problem = "the id is used twice"
        if problem: rejected.append(f"{s['id']}: {problem}"); continue
        sites.append({"id": str(s["id"]), **{c: s[c] for c in ("name", "latitude", "longitude", "radiusKm", "alertKm")}, "email": s.get("email") or duty_email, "phone": str(s.get("phone") or duty_phone)})
    return sites, rejected


def decimal(s):
    """The number at the start of a CSV cell, or None."""
    m = re.match(r"\s*-?\d+(\.\d+)?", s)
    return float(m[0]) if m else None


def grade(c):
    if not re.fullmatch(r"[0-9]+", c): return c
    return "low" if int(c) < 30 else "nominal" if int(c) < 80 else "high"  # MODIS gives 0 to 100


def read_feed(name, text, sites):
    """(newest detection time or None, detections near a site)."""
    head, *lines = [line.split(",") for line in re.split(r"\r?\n", text.strip())]
    names = ["latitude", "longitude", "acq_date", "acq_time", "confidence", "frp"]
    if any(c not in head for c in names): return None, []
    newest, near = None, []
    for line in lines:
        lat, lon, day, time, confidence, frp = (line[i] if i < len(line) else "" for i in map(head.index, names))
        latitude, longitude, hhmm = decimal(lat), decimal(lon), time.rjust(4, "0")
        if latitude is None or longitude is None or not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", day) or not re.fullmatch(r"[0-9]{4}", hhmm): continue
        at = f"{day}T{hhmm[:2]}:{hhmm[2:]}:00Z"
        newest = max(newest or at, at)
        # Half a degree is about 55 km north to south, more than any watch distance.
        if any(abs(p["latitude"] - latitude) <= 0.5 and abs(p["longitude"] - longitude) <= 1 for p in sites):
            near.append({"satellite": name, "latitude": latitude, "longitude": longitude, "at": at, "confidence": grade(confidence), "frpMw": decimal(frp) or 0})
    return newest, near


def build_input(k):
    sheet, region = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("FIRMS_REGION", "Southern_Africa")
    duty = {"dutyEmail": k.setting("DUTY_EMAIL", "duty@example.com"), "dutyPhone": k.setting("DUTY_PHONE", "+15005550021")}
    sites, rejected = check_sites(k.sheet_rows("Read sites", sheet, "Sites"), duty["dutyEmail"], duty["dutyPhone"])
    if not sites:
        k.slack("Report empty site table", k.setting("SLACK_CHANNEL", "#fire-watch"), f":warning: No site is being watched for fire. {'; '.join(rejected) or 'The Sites tab is empty.'}")
        k.stop("no valid site")
    feeds, detections = [], []
    for name, path in FEEDS.items():
        text = k.fetch(f"Fetch {name} fires", "GET", f"{FILES}/{path}_{region}_24h.csv", soft=True).get("data")
        newest, near = read_feed(name, text if isinstance(text, str) else "", sites)
        feeds.append({"name": name, "newestAt": newest})
        detections += near
    places = k.fetch("Fetch wind at sites", "GET", "https://api.open-meteo.com/v1/forecast", soft=True, query={
        "latitude": ",".join(num(s["latitude"]) for s in sites), "longitude": ",".join(num(s["longitude"]) for s in sites),
        "hourly": "wind_speed_10m,wind_direction_10m", "past_hours": "24", "forecast_hours": "13", "timezone": "GMT"})
    places = places if isinstance(places, list) else [places]  # one site gives an object, several give a list
    hourly = [p.get("hourly") for p in places] + [None] * len(sites)
    wind = {s["id"]: [{"at": f"{t}:00Z", "speedKmh": v, "directionDeg": d} for t, v, d in zip(h["time"], h["wind_speed_10m"], h["wind_direction_10m"], strict=True)] if h else [] for s, h in zip(sites, hourly)}
    sources = k.sheet_rows("Read known heat sources", sheet, "HeatSources")
    state = {str(r["siteId"]): r for r in k.sheet_rows("Read incident log", sheet, "Incidents")}  # the last row wins
    blank = lambda v: None if v == "" else v
    return {"now": k.now(), "sites": sites, "rejected": rejected, "feeds": feeds, "detections": detections, "wind": wind,
            "heatSources": [{c: h[c] for c in ("name", "latitude", "longitude", "radiusKm", "maxFrpMw")} for h in sources],
            "open": [{"siteId": i, "level": r["level"], **{c: blank(r.get(c)) for c in ("distanceKm", "latitude", "longitude")}} for i, r in state.items() if r["level"] != "clear"],
            "settings": {"watchKm": k.setting("WATCH_KM", 20), "clusterKm": k.setting("CLUSTER_KM", 1.5), "criticalHours": k.setting("CRITICAL_HOURS", 3), "warningHours": k.setting("WARNING_HOURS", 12), **duty}}


# Decide

def distance_km(a, b):
    rad = math.radians
    h = math.sin(rad(b["latitude"] - a["latitude"]) / 2) ** 2 + math.cos(rad(a["latitude"])) * math.cos(rad(b["latitude"])) * math.sin(rad(b["longitude"] - a["longitude"]) / 2) ** 2
    return 2 * 6371 * math.asin(math.sqrt(h))


def bearing(a, b):
    """Compass bearing from a to b in degrees."""
    p, q, d = math.radians(a["latitude"]), math.radians(b["latitude"]), math.radians(b["longitude"] - a["longitude"])
    return (math.degrees(math.atan2(math.sin(d) * math.cos(q), math.cos(p) * math.sin(q) - math.sin(p) * math.cos(q) * math.cos(d))) + 360) % 360


def compass(deg): return ["north", "north-east", "east", "south-east", "south", "south-west", "west", "north-west"][math.floor(deg / 45 + 0.5) % 8]


def cluster(detections, reach):
    """Detections that touch each other within `reach` km are one fire."""
    left, fires = list(detections), []
    while left:
        fire = [left.pop(0)]
        for d in fire:  # grows while it is read
            touching = [o for o in left if distance_km(d, o) <= reach]
            left = [o for o in left if not any(o is t for t in touching)]
            fire += touching
        fires.append(fire)
    return fires


def arrival(spot, site, km, wind, now):
    """Hours from now until the front may arrive: it moves at 10% of the wind speed, only as far as the wind blows towards the site."""
    if km == 0: return 0
    course, start, gone = bearing(spot, site), math.floor(hours_at(spot["at"])), 0
    for w in wind:
        if hours_at(w["at"]) < start or w["speedKmh"] is None or w["directionDeg"] is None: continue
        gone += 0.1 * w["speedKmh"] * max(0, math.cos(math.radians(w["directionDeg"] + 180 - course)))
        if gone >= km: return max(0, rnd(hours_at(w["at"]) + 1 - now, 1))
    return None


def assess(fire, site, wind, now, cfg):
    """(near the site, threat or None) for one fire and one site."""
    spot = min(fire, key=lambda d: distance_km(d, site))
    km = rnd(max(0, distance_km(spot, site) - site["radiusKm"]), 1)
    if km > cfg["watchKm"]: return False, None
    newest = max(d["at"] for d in fire)
    if now - hours_at(newest) > 14: return True, None  # later passes did not see it again
    satellites = list(dict.fromkeys(d["satellite"] for d in fire))
    sure = len(satellites) >= 2 or any(d["confidence"] == "high" for d in fire) or sum(d["confidence"] != "low" for d in fire) >= 3
    hours = arrival(spot, site, km, wind, now)
    if km <= 1 or (sure and hours is not None and hours <= cfg["criticalHours"]): level = "critical"
    elif km <= site["alertKm"] or (hours is not None and hours <= cfg["warningHours"]): level = "warning"
    else: level = "watch"
    return True, {"level": level, "km": km, "hours": hours, "sure": sure, "satellites": satellites, "newest": newest, "count": len(fire), "frp": rnd(max(d["frpMw"] for d in fire), 1), "latitude": spot["latitude"], "longitude": spot["longitude"]}


def describe(site, worst, wind, silent):
    """(where, details) in words."""
    km, hours = worst["km"], worst["hours"]
    where = f"inside {site['name']}" if km == 0 else f"{num(km)} km {compass(bearing(site, worst))} of {site['name']}"
    if km == 0: blow = ""
    elif not wind: blow = "There is no wind data. "
    elif hours is None: blow = "The wind is not expected to bring it there within 12 hours. "
    else: blow = "With this wind it may already be there. " if hours == 0 else f"With this wind it may arrive in about {num(hours)} hours. "
    text = f"{worst['count']} detection(s) by {', '.join(worst['satellites'])}, last at {worst['newest'][:16].replace('T', ' ')} UTC, up to {num(worst['frp'])} MW. {'' if worst['sure'] else 'Not confirmed by a second satellite. '}{blow}"
    missing = f"No recent data from {', '.join(silent)}. " if silent else ""
    return where, f"{text}{missing}Map: https://firms.modaps.eosdis.nasa.gov/map/#d:24hrs;@{num(worst['longitude'])},{num(worst['latitude'])},12.0z"


def run(data):
    cfg, now, rank = data["settings"], hours_at(data["now"]), LEVELS.index
    # Each satellite passes about twice a day and its file follows within 3 hours.
    silent = [f["name"] for f in data["feeds"] if f["newestAt"] is None or now - hours_at(f["newestAt"]) > 18]
    events, rows, assessed, last = [], [], [], {o["siteId"]: o for o in data["open"]}

    def emit(action, site, level, title, text, spot=None):
        before, over, spot = last.get(site["id"]), action == "over", spot or {}
        peak = before["level"] if before and rank(before["level"]) > rank(level) else level
        events.append({"siteId": site["id"], "action": action, "level": level, "route": "over" if over else ROUTES[level], "icon": ":white_check_mark:" if over else ICONS[level],
                       "title": title, "text": text, "email": site["email"], "phone": site["phone"]})
        rows.append({"siteId": site["id"], "at": data["now"], "action": action, "level": "clear" if over else peak, "distanceKm": spot.get("km"), "latitude": spot.get("latitude"), "longitude": spot.get("longitude")})

    # The watch itself can fail. That is an incident like any other.
    def check_self(name, broken, level, title, text, fixed):
        me = {"id": name, "email": cfg["dutyEmail"], "phone": cfg["dutyPhone"]}
        if broken and name not in last: emit("new", me, level, title, text)
        if not broken and name in last: emit("over", me, last[name]["level"], fixed, "The fire watch is complete again.")
    check_self("_feeds", len(silent) == len(data["feeds"]), "critical", "Fire watch is blind", "No satellite file has a detection from the last 18 hours. Watch the sites by other means until this is fixed.", "Satellite data is back")
    check_self("_sites", bool(data["rejected"]), "warning", "Some sites are not watched for fire", f"Correct these rows in the Sites tab: {'; '.join(data['rejected'])}.", "All sites are watched again")

    # A flare or kiln burns every day. It counts only when it is far stronger than usual.
    glowing = lambda d: any(distance_km(d, h) <= h["radiusKm"] and d["frpMw"] <= h["maxFrpMw"] for h in data["heatSources"])
    fires = [f for f in cluster([d for d in data["detections"] if not glowing(d)], cfg["clusterKm"]) if any(d["confidence"] != "low" for d in f)]
    for site in data["sites"]:
        wind = data["wind"].get(site["id"], [])
        found = [assess(f, site, wind, now, cfg) for f in fires]
        worst = min((t for _, t in found if t), key=lambda t: (-rank(t["level"]), t["km"]), default=None)
        assessed.append({"siteId": site["id"], "level": worst["level"] if worst else "clear", "distanceKm": worst and worst["km"], "arrivalHours": worst and worst["hours"], "sure": worst and worst["sure"]})
        before = last.get(site["id"])
        if not worst:
            # Close only when two satellites could have seen a fire and did not.
            if before and not any(near for near, _ in found) and len(data["feeds"]) - len(silent) >= 2:
                emit("over", site, before["level"], f"Fire near {site['name']} is no longer seen", "No satellite has seen it for 24 hours. It may still smoulder, so check on the ground before you stand down.")
            continue
        if not before: action, what = "new", "Fire"
        elif rank(worst["level"]) > rank(before["level"]) or worst["km"] < before["distanceKm"] / 2: action, what = "worse", "Fire threat has grown"
        elif worst["level"] == before["level"] and distance_km(worst, before) > 10: action, what = "another", "Another fire"
        else: continue
        where, text = describe(site, worst, wind, silent)
        emit(action, site, worst["level"], f"{what} {where}", text, worst)
    return {"events": events, "rows": rows, "assessed": assessed, "silent": silent}


# Act

def pagerduty(k, step, body):
    # As in n8n, the credential adds the key last. The recorded request leaves it out.
    k.send(step, "POST", "https://events.pagerduty.com/v2/enqueue", {**body, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else body)


def act(k, _data, out):
    for e in out["events"]:
        key = f"fire-{e['siteId']}"
        k.slack("Post to fire watch", k.setting("SLACK_CHANNEL", "#fire-watch"), f"{e['icon']} *{e['title']}*\n{e['text']}")
        if e["route"] == "page":
            pagerduty(k, "Page on-call", {"event_action": "trigger", "dedup_key": key, "payload": {"summary": e["title"], "source": e["siteId"], "severity": "critical", "custom_details": {"text": e["text"]}}})
            account = k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID")
            k.send("Text site contact", "POST", f"https://api.twilio.com/2010-04-01/Accounts/{account}/Messages.json", {"From": k.setting("SMS_FROM", "+15005550006"), "To": e["phone"], "Body": f"{e['title']}. {e['text']}"},
                   headers={"content-type": "application/x-www-form-urlencoded"}, auth="basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN")
        elif e["route"] == "email": k.gmail("Email site contact", e["email"], e["title"], e["text"])
        elif e["route"] == "over":
            if e["level"] == "critical": pagerduty(k, "Close the page", {"event_action": "resolve", "dedup_key": key})
            if e["level"] != "watch": k.gmail("Email all clear", e["email"], e["title"], e["text"])
    # Written last, so a failed alert is tried again in the next run.
    k.sheet_append("Append incident log", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Incidents", COLUMNS, out["rows"])


if __name__ == "__main__":
    main(build_input, run, act)
