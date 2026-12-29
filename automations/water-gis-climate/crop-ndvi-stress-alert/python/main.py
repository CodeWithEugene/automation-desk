"""Field NDVI against the same field in earlier seasons. See ../README.md."""
import json
import math
import sys
from datetime import date, datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

LOG_COLUMNS = ["loggedAt", "fieldId", "sownOn", "event", "level", "ndvi", "usual", "drop", "z"]
NEAR_DAYS = 8  # images this close in days after sowing describe the same growth stage
OPENING = ("visit", "grouped", "worse", "escalate")
LABELS = {"visit": "to visit", "grouped": "covered by a sample visit", "worse": "getting worse", "escalate": "without a visit", "open": "waiting for news",
          "watch": "low once, watching", "muted": "low but checked", "cleared": "bare all at once", "recovered": "recovered", "ok": "normal"}
EVALSCRIPT = "\n".join([
    "//VERSION=3",
    'function setup() { return { input: ["B04", "B08", "SCL", "dataMask"], output: [{ id: "green", bands: 1 }, { id: "clear", bands: 1 }, { id: "dataMask", bands: 1 }] }; }',
    "function evaluatePixel(s) {",
    "  const clear = [4, 5, 7].includes(s.SCL) && s.B08 + s.B04 > 0 ? 1 : 0;",
    "  return { green: [clear ? (s.B08 - s.B04) / (s.B08 + s.B04) : 0], clear: [clear], dataMask: [s.dataMask] };",
    "}"])


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def plus(day, days): return (date.fromisoformat(day) + timedelta(days=days)).isoformat()
def days_since(day, start): return (date.fromisoformat(day) - date.fromisoformat(start)).days


# Collect

def plan(table, seasons, today, min_seasons):
    """The fields that can be judged, one image window per season, and the fields that cannot be judged."""
    fields, windows, skipped = [], [], []
    for f in table:
        if not f["id"] or f["harvestedOn"]: continue
        skip = lambda reason, name=f["name"]: skipped.append({"name": name, "reason": reason})
        try: geometry = json.loads(f["polygon"])
        except ValueError: geometry = None
        if not isinstance(geometry, dict) or geometry.get("type") != "Polygon": skip("the outline is not a GeoJSON polygon"); continue
        day = days_since(today, f["sownOn"])
        if not f["judgeFromDay"] <= day <= f["judgeToDay"]: skip(f"day {day}, judged from day {f['judgeFromDay']} to {f['judgeToDay']}"); continue
        # The same crop in the same field, compared at the same number of days after sowing.
        same = sorted(s["sownOn"] for s in seasons if s["fieldId"] == f["id"] and s["crop"] == f["crop"] and s["sownOn"] < f["sownOn"])[-5:]
        if len(same) < min_seasons: skip(f"{len(same)} earlier {f['crop']} season(s) on record, {min_seasons} needed"); continue
        fields.append({**{c: f[c] for c in ("id", "name", "crop", "latitude", "longitude", "sownOn")}, "day": day, "scoutPhone": f["scoutPhone"]})
        windows.append({"fieldId": f["id"], "sownOn": f["sownOn"], "from": plus(today, -25), "to": plus(today, 1), "geometry": geometry})
        windows += [{"fieldId": f["id"], "sownOn": s, "from": plus(s, day - 33), "to": plus(s, day + 9), "geometry": geometry} for s in same]
    return fields, windows, skipped


def read_images(window, reply):
    out = []
    for entry in reply["data"]:
        green, clear = (entry["outputs"][o]["bands"]["B0"]["stats"]["mean"] for o in ("green", "clear"))
        if not isinstance(clear, (int, float)) or not clear > 0: continue  # "NaN" when the field was outside the image
        day = entry["interval"]["from"][:10]
        out.append({"date": day, "day": days_since(day, window["sownOn"]), "ndvi": rnd(green / clear, 3), "clearPct": rnd(clear * 100)})
    return out


def water(reply):
    if "daily" not in reply: return None
    rain, demand = reply["daily"]["precipitation_sum"], reply["daily"]["et0_fao_evapotranspiration"]
    return None if None in rain or None in demand else {"rainMm": rnd(sum(rain), 1), "demandMm": rnd(sum(demand), 1)}


def build_input(k):
    tabs = {tab: k.sheet_rows(step, sheet(k), tab) for step, tab in (("Read fields", "Fields"), ("Read earlier seasons", "Seasons"), ("Read alert log", "Alerts"), ("Read scout visits", "Visits"))}
    now, min_seasons = k.now(), k.setting("MIN_SEASONS", 2)
    planned, windows, skipped = plan(tabs["Fields"], tabs["Seasons"], now[:10], min_seasons)
    images = [k.fetch("Measure greenness", "POST", "https://sh.dataspace.copernicus.eu/statistics/v1", item=i, soft=True, auth="bearer:CDSE_ACCESS_TOKEN", body={
        "input": {"bounds": {"geometry": w["geometry"]}, "data": [{"type": "sentinel-2-l2a", "dataFilter": {"mosaickingOrder": "leastCC"}}]},
        "aggregation": {"timeRange": {"from": w["from"] + "T00:00:00Z", "to": w["to"] + "T00:00:00Z"}, "aggregationInterval": {"of": "P1D"}, "resx": 0.00009, "resy": 0.00009, "evalscript": EVALSCRIPT}})
        for i, w in enumerate(windows)]
    weather = []
    if planned:
        weather = k.fetch("Fetch rain and water demand", "GET", "https://api.open-meteo.com/v1/forecast", soft=True, query={
            "latitude": ",".join(str(f["latitude"]) for f in planned), "longitude": ",".join(str(f["longitude"]) for f in planned),
            "daily": "precipitation_sum,et0_fao_evapotranspiration", "past_days": "21", "forecast_days": "0", "timezone": "UTC"})
        if isinstance(weather, dict): weather = [weather]  # a single field, or an error
    fields = []
    for i, f in enumerate(planned):
        mine = [(w, reply) for w, reply in zip(windows, images) if w["fieldId"] == f["id"]]
        failed = any("error" in reply for _, reply in mine)
        fields.append({**{c: f[c] for c in f if c not in ("latitude", "longitude")}, "failed": failed, "current": [] if failed else read_images(*mine[0]),
                       "seasons": [] if failed else [{"sownOn": w["sownOn"], "images": read_images(w, reply)} for w, reply in mine[1:]], "weather": water(weather[i]) if i < len(weather) else None,
                       "events": [{c: e[c] for c in ("loggedAt", "event", "level", "drop")} for e in tabs["Alerts"] if e["fieldId"] == f["id"] and e["sownOn"] == f["sownOn"]],
                       "visits": [{c: v[c] for c in ("visitedOn", "outcome")} for v in tabs["Visits"] if v["fieldId"] == f["id"] and v["visitedOn"] >= f["sownOn"]]})
    return {"now": now, "fields": fields, "skipped": skipped, "settings": {
        "visitFormUrl": k.setting("VISIT_FORM_URL", "https://forms.example.com/field-visit"), "minClearPct": k.setting("MIN_CLEAR_PCT", 70), "minSeasons": min_seasons, "stressZ": k.setting("STRESS_Z", -1.5), "severeZ": k.setting("SEVERE_Z", -2.5),
        "stressDrop": k.setting("STRESS_DROP", 0.08), "severeDrop": k.setting("SEVERE_DROP", 0.15), "sdFloor": k.setting("SD_FLOOR", 0.04), "answerDays": k.setting("ANSWER_DAYS", 4), "muteDays": k.setting("MUTE_DAYS", 21)}}


# Decide

def score(image, seasons, s):
    """How far one image is below the same field in earlier seasons at the same age."""
    near = [[o["ndvi"] for o in season["images"] if o["clearPct"] >= s["minClearPct"] and abs(o["day"] - image["day"]) <= NEAR_DAYS] for season in seasons]
    values = [sum(v) / len(v) for v in near if v]
    if len(values) < s["minSeasons"]: return None
    mean = sum(values) / len(values)
    sd = math.sqrt(sum((v - mean) ** 2 for v in values) / (len(values) - 1))
    drop, z = rnd(mean - image["ndvi"], 3), rnd((image["ndvi"] - mean) / max(sd, s["sdFloor"]), 2)
    level = "severe" if z <= s["severeZ"] and drop >= s["severeDrop"] else "stress" if z <= s["stressZ"] and drop >= s["stressDrop"] else "ok"
    return {"ndvi": image["ndvi"], "usual": rnd(mean, 2), "drop": drop, "z": z, "level": level, "day": image["day"]}


def judge(f, now, s):
    if f["failed"]: return {"status": None, "reason": "the image service did not answer"}
    clear = sorted((o for o in f["current"] if o["clearPct"] >= s["minClearPct"]), key=lambda o: o["day"])
    if not clear: return {"status": None, "reason": "no clear image in 25 days"}
    last, before = score(clear[-1], f["seasons"], s), score(clear[-2], f["seasons"], s) if len(clear) > 1 else None
    if not last: return {"status": None, "reason": "too few clear images in earlier seasons"}
    result = lambda status: {**last, "status": status}

    if len(clear) > 1 and last["ndvi"] <= 0.25 and rnd(clear[-2]["ndvi"] - last["ndvi"], 3) >= 0.3:
        return result("open" if any(e["event"] == "cleared" for e in f["events"]) else "cleared")

    # The log is a list of events. Anything after the last recovery is still open, unless a scout found no problem.
    newest = None
    for e in f["events"]:
        if e["event"] == "recovered": newest = None
        elif e["event"] in OPENING: newest = e
    seen = sorted(f["visits"], key=lambda v: v["visitedOn"])[-1] if f["visits"] else None
    answered = bool(newest and seen and seen["visitedOn"] >= newest["loggedAt"][:10])
    dismissed = answered and seen["outcome"] == "no problem"
    is_open = bool(newest) and not dismissed

    if last["level"] == "ok":
        if is_open and last["z"] > -1 and before and before["z"] > -1: return result("recovered")
        return result("open" if is_open else "ok")
    if not is_open and (not before or before["level"] == "ok"): return result("watch")  # one low image can be haze
    if dismissed and days_since(now[:10], seen["visitedOn"]) <= s["muteDays"] and last["drop"] < rnd(newest["drop"] + 0.05, 3): return result("muted")
    if not is_open: return result("visit")
    if last["level"] == "severe" and newest["level"] == "stress" and before and before["level"] != "ok": return result("worse")
    moment = lambda text: datetime.fromisoformat(text.replace("Z", "+00:00"))
    late = (moment(now) - moment(newest["loggedAt"])).total_seconds() / 86400 >= s["answerDays"]
    return result("escalate" if newest["event"] in ("visit", "worse") and not answered and late else "open")


def hint(w):
    if not w: return "No weather data."
    facts = f"{num(w['rainMm'])} mm of rain against {num(w['demandMm'])} mm of water demand in 21 days"
    if w["rainMm"] < w["demandMm"] * 0.3: return f"Dry: {facts}. Check soil moisture and irrigation first."
    if w["rainMm"] > w["demandMm"] * 2: return f"Very wet: {facts}. Check for standing water first."
    return f"Weather does not explain it: {facts}. Check pests, disease and nutrients first."


def shared_causes(known):
    """Crops with many low fields. Keeps two visits per crop and marks the others as grouped."""
    shared = []
    for crop in sorted({j["f"]["crop"] for j in known}):
        group = [j for j in known if j["f"]["crop"] == crop]
        low = [j for j in group if j["level"] in ("stress", "severe") and j["status"] != "watch"]
        fresh = sorted((j for j in group if j["status"] == "visit"), key=lambda j: (j["z"], j["f"]["id"]))
        if len(group) < 4 or len(low) * 2 < len(group) or len(fresh) < 3: continue
        for j in fresh[2:]: j["status"] = "grouped"
        listed = "\n".join(f"- {j['f']['name']}: {num(j['ndvi'])} now, {num(j['usual'])} usual, z {num(j['z'])}. {hint(j['f']['weather'])}" for j in low)
        shared.append({"crop": crop, "subject": f"{len(low)} of {len(group)} {crop} fields are below normal",
                       "text": f"{len(low)} of {len(group)} {crop} fields are less green than in earlier seasons at the same age. A shared cause such as weather, seed or fertiliser is likely.\n\n{listed}\n\n"
                               f"Scouts were sent only to the two worst new ones: {fresh[0]['f']['name']} and {fresh[1]['f']['name']}."})
    return shared


def messages(j, s):
    """Text for the team and a short one for the scout."""
    f, status = j["f"], j["status"]
    who, numbers, form = f"{f['name']} ({f['crop']})", f"NDVI {num(j['ndvi'])} on day {j['day']}, usually {num(j['usual'])}", f"Report: {s['visitFormUrl']}"
    if status == "visit": return f"{who} needs a visit. {numbers} ({j['level']}). {hint(f['weather'])}", f"Please visit {f['name']}. {numbers}. {hint(f['weather'])} {form}"
    if status == "worse": return f"{who} went from stress to severe. {numbers}. {hint(f['weather'])}", f"{f['name']} is getting worse. {numbers}. Please go today. {form}"
    if status == "escalate": return f"Nobody has reported a visit to {who}, which was asked for more than {s['answerDays']} days ago. {numbers} ({j['level']}). Scout: {f['scoutPhone']}. {hint(f['weather'])}", ""
    if status == "recovered": return f"{who} is back to normal. {numbers}.", ""
    return f"{who} turned bare between two images. {numbers}.", f"{f['name']} looks bare since the last image. Was it harvested or cut? If not, please go and look. {form}"


def run(data):
    now, s = data["now"], data["settings"]
    judged = [{"f": f, **judge(f, now, s)} for f in data["fields"]]
    known = [j for j in judged if j["status"]]
    shared = shared_causes(known)
    actions, rows = [], []
    for j in known:
        f, status = j["f"], j["status"]
        if status in ("open", "watch", "muted", "ok"): continue
        rows.append({"fieldId": f["id"], "sownOn": f["sownOn"], "event": status, **{c: j[c] for c in ("level", "ndvi", "usual", "drop", "z")}})
        if status == "grouped": continue
        text, sms = messages(j, s)
        actions.append({"action": status, "fieldId": f["id"], "name": f["name"], "phone": f["scoutPhone"], "text": text, "sms": sms})
    totals = {key: sum(j["status"] == key for j in known) for key in LABELS}
    counts = ", ".join(f"{n} {LABELS[key]}" for key, n in totals.items() if n) or "no field could be judged"
    missed = data["skipped"] + [{"name": j["f"]["name"], "reason": j["reason"]} for j in judged if not j["status"]]
    listed = "\n".join(f"- {m['name']}: {m['reason']}" for m in missed)
    return {"fields": [{"id": j["f"]["id"], "status": j["status"] or "not judged", **{c: j.get(c) for c in ("level", "usual", "drop", "z")}} for j in judged],
            "actions": actions, "shared": shared, "rows": rows, "summary": f"Field check {now[:10]}: {counts}." + (f"\nNot judged:\n{listed}" if missed else "")}


# Act

def text_message(k, step, to, body):
    account = k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID")
    k.send(step, "POST", f"https://api.twilio.com/2010-04-01/Accounts/{account}/Messages.json", {"From": k.setting("SMS_FROM", "+15005550006"), "To": to, "Body": body},
           headers={"content-type": "application/x-www-form-urlencoded"}, auth="basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN")


def act(k, data, out):
    channel, agronomist = k.setting("SLACK_CHANNEL", "#agronomy"), k.setting("AGRONOMIST_EMAIL", "agronomist@example.com")
    for a in out["actions"]:
        if a["action"] == "visit":
            text_message(k, "Text the scout", a["phone"], a["sms"])
            k.slack("Post new visit", channel, f":seedling: {a['text']}")
        elif a["action"] == "worse":
            text_message(k, "Text the scout again", a["phone"], a["sms"])
            k.gmail("Email agronomist", agronomist, f"Getting worse: {a['name']}", a["text"])
        elif a["action"] == "escalate": k.gmail("Email farm manager", k.setting("MANAGER_EMAIL", "farm-manager@example.com"), f"No visit yet: {a['name']}", a["text"])
        elif a["action"] == "recovered": k.slack("Post recovery", channel, f":white_check_mark: {a['text']}")
        else: text_message(k, "Ask if it was harvested", a["phone"], a["sms"])
    for c in out["shared"]: k.gmail("Email shared cause", agronomist, c["subject"], c["text"])
    k.slack("Post summary", channel, out["summary"])
    k.sheet_append("Append alert log", sheet(k), "Alerts", LOG_COLUMNS, [{"loggedAt": data["now"], **r} for r in out["rows"]])


if __name__ == "__main__":
    main(build_input, run, act)
