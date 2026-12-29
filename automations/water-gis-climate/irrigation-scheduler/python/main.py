"""Daily irrigation plan from a soil water balance. See ../README.md."""
import math
import re
import sys
import time
from datetime import date, datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

M3_PER_MM_HA = 10  # 1 mm of water on 1 hectare
BLOCKS = """SELECT b.id, b.name, b.crop, b.area_ha::float8 AS "areaHa", b.field_capacity::float8 AS "fieldCapacity", b.wilting_point::float8 AS "wiltingPoint", b.root_depth_m::float8 AS "rootDepthM", b.depletion_fraction::float8 AS "depletionFraction",
  b.sown_on::text AS "sownOn", b.kc_ini::float8 AS "kcIni", b.kc_mid::float8 AS "kcMid", b.kc_end::float8 AS "kcEnd", b.days_ini AS "daysIni", b.days_dev AS "daysDev", b.days_mid AS "daysMid", b.days_late AS "daysLate",
  b.rate_mm_h::float8 AS "rateMmPerHour", b.efficiency::float8 AS "efficiency", b.critical, b.script, b.meter_entity AS "meterEntity", b.moisture_entity AS "moistureEntity",
  l.day::text AS "ledgerDay", l.depletion_mm::float8 AS "depletionMm", l.meter_m3::float8 AS "lastMeterM3", coalesce(o.volume_m3, 0)::float8 AS "orderedM3"
FROM irrigation_blocks b
LEFT JOIN LATERAL (SELECT * FROM irrigation_ledger WHERE block_id = b.id ORDER BY day DESC LIMIT 1) l ON true
LEFT JOIN LATERAL (SELECT sum(volume_m3) AS volume_m3 FROM irrigation_orders WHERE block_id = b.id AND day > l.day AND day < $1::date) o ON true
WHERE b.active ORDER BY b.id"""
SAVE_ORDERS = """INSERT INTO irrigation_orders (block_id, day, minutes, volume_m3)
SELECT "blockId", day, minutes, "volumeM3" FROM jsonb_to_recordset($1::jsonb) AS r("blockId" text, day date, minutes int, "volumeM3" numeric)
ON CONFLICT (block_id, day) DO NOTHING RETURNING block_id AS "blockId\""""
SAVE_BALANCE = """INSERT INTO irrigation_ledger (block_id, day, depletion_mm, delivered_m3, meter_m3)
SELECT "blockId", day, "depletionMm", "deliveredM3", "meterM3" FROM jsonb_to_recordset($1::jsonb) AS r("blockId" text, day date, "depletionMm" numeric, "deliveredM3" numeric, "meterM3" numeric)
ON CONFLICT (block_id, day) DO NOTHING RETURNING block_id"""


def farm_url(k): return k.setting("HOME_ASSISTANT_URL", "https://farm.example.com")
def plus(day, n): return (date.fromisoformat(day) + timedelta(days=n)).isoformat()
def days_between(a, b): return (date.fromisoformat(a) - date.fromisoformat(b)).days
def reading(state):
    """The number in a Home Assistant state, or None for a missing or unavailable entity."""
    return float(state) if state is not None and re.fullmatch(r"-?\d+(\.\d+)?", state, re.ASCII) else None


# Collect

def build_input(k):
    now = k.now()
    today = (datetime.fromisoformat(now.replace("Z", "+00:00")) + timedelta(hours=k.setting("UTC_OFFSET_HOURS", 3))).date().isoformat()
    if k.sql_rows("Read today's run", "SELECT day::text AS day FROM irrigation_runs WHERE day = $1::date", [today]): k.stop(f"{today} is already planned")
    blocks = k.sql_rows("Read blocks", BLOCKS, [today])
    gauge = k.sql_rows("Read rain gauge", 'SELECT day::text AS day, avg(rain_mm)::float8 AS "rainMm" FROM rain_gauge WHERE day > $1::date - 9 GROUP BY day ORDER BY day', [today])
    used = k.sql_rows("Read water used", "SELECT coalesce(sum(delivered_m3), 0)::float8 AS \"usedM3\" FROM irrigation_ledger WHERE day >= date_trunc('month', $1::date)", [today])
    entities = k.fetch("Read meters and sensors", "GET", farm_url(k) + "/api/states", auth="bearer:HOME_ASSISTANT_TOKEN", soft=True)
    states = {e["entity_id"]: e["state"] for e in entities} if isinstance(entities, list) else {}
    daily = k.fetch("Fetch weather", "GET", "https://api.open-meteo.com/v1/forecast", query={
        "latitude": k.setting("LATITUDE", -0.75), "longitude": k.setting("LONGITUDE", 36.4), "daily": "et0_fao_evapotranspiration,precipitation_sum,precipitation_probability_max",
        "past_days": "7", "forecast_days": "4", "timezone": k.setting("FARM_TIMEZONE", "Africa/Nairobi")})["daily"]
    return {"now": now, "today": today, "gauge": gauge, "usedM3": used[0]["usedM3"],
            "blocks": [{**b, "meterM3": reading(states.get(b["meterEntity"])), "moisturePct": reading(states.get(b["moistureEntity"]))} for b in blocks],
            "weather": [{"day": d, "et0Mm": e, "rainMm": r, "rainChancePct": c} for d, e, r, c in zip(daily["time"], daily["et0_fao_evapotranspiration"], daily["precipitation_sum"], daily["precipitation_probability_max"], strict=True)],
            "settings": {"pumpHours": k.setting("PUMP_HOURS", 8), "monthlyPermitM3": k.setting("MONTHLY_PERMIT_M3", 6000), "autoM3": k.setting("AUTO_M3", 500), "minRunMinutes": k.setting("MIN_RUN_MINUTES", 30), "leakM3": k.setting("LEAK_M3", 5)}}


# Decide

def total_water(b): return rnd((b["fieldCapacity"] - b["wiltingPoint"]) * b["rootDepthM"] * 1000, 6)


def crop_factor(b, day):
    """Crop coefficient from the four growth stages of FAO-56. None before sowing and after harvest."""
    age = days_between(day, b["sownOn"])
    dev = b["daysIni"]; mid = dev + b["daysDev"]; late = mid + b["daysMid"]
    if age < 0 or age > late + b["daysLate"]: return None
    if age < dev: return b["kcIni"]
    if age < mid: return b["kcIni"] + (age - dev) / b["daysDev"] * (b["kcMid"] - b["kcIni"])
    if age < late: return b["kcMid"]
    return b["kcMid"] + (age - late) / b["daysLate"] * (b["kcEnd"] - b["kcMid"])


def allowed(b, demand):
    """How far the root zone may dry out before the crop suffers. Less on days with high demand."""
    return min(0.8, max(0.1, b["depletionFraction"] + 0.04 * (5 - demand))) * total_water(b)


def check_delivery(b, leak):
    """(delivered m3, fault or None, urgent): what the meter says happened since the last run, compared with the order."""
    ordered = b["orderedM3"]
    flow = None if b["meterM3"] is None or b["lastMeterM3"] is None else rnd(b["meterM3"] - b["lastMeterM3"], 1)
    if flow is None or flow < 0: return ordered, f"gave no usable meter reading. The ordered {num(ordered)} m3 are assumed", False
    if ordered == 0: return (flow, f"used {num(flow)} m3 without an order. A valve may be stuck open or a pipe broken", True) if flow > leak else (flow, None, False)
    if flow > ordered * 1.25: return flow, f"used {num(flow)} m3 although {num(ordered)} m3 were ordered. The valve may not close", True
    if flow < ordered * 0.8: return flow, f"got {num(flow)} m3 of the {num(ordered)} m3 ordered. Check the pump, filter and valve", False
    return flow, None, False


def balance(b, gap, today, sky, delivered):
    """Root zone depletion at the end of yesterday, day by day since the last ledger row."""
    total, dry = total_water(b), b["depletionMm"]
    for i in range(gap, 0, -1):
        w = sky[plus(today, -i)]
        factor = crop_factor(b, w["day"])
        demand = (b["kcIni"] if factor is None else factor) * w["et0Mm"]
        limit = allowed(b, demand)
        stress = (total - dry) / (total - limit) if dry > limit else 1
        rain = 0 if w["rainMm"] < 0.2 * w["et0Mm"] else w["rainMm"]  # a light shower evaporates
        irrigation = delivered / (b["areaHa"] * M3_PER_MM_HA) * b["efficiency"] if i == gap else 0
        dry = min(total, max(0, dry + stress * demand - rain - irrigation))
    return rnd(dry, 1)


def allocate(needs, table, lines, today, cfg, permit):
    """One pump, one permit. Blocks in a sensitive stage come first, then the driest."""
    orders, shortages, pump, start = [], [], cfg["pumpHours"] * 60, 0
    for n in sorted(needs, key=lambda n: (not n["b"]["critical"], -n["urgency"], n["b"]["id"])):
        b, minutes, per_hour = n["b"], n["minutes"], n["perHour"]
        possible = min(minutes, pump, max(0, math.floor(permit / per_hour * 60)))
        given = possible if possible == minutes or possible >= cfg["minRunMinutes"] else 0
        volume = rnd(given / 60 * per_hour, 1)
        if given < minutes:
            table[b["id"]]["status"] = "partial" if given else "postponed"
            shortages.append(f"{b['name']} gets {num(given)} of {minutes} minutes, because the {'pump has no time left' if pump <= permit / per_hour * 60 else 'monthly permit is nearly used'}")
        lines.append(f"- {b['name']} ({b['crop']}): {n['facts']}. " + (f"Water for {num(given)} minutes, {num(volume)} m3." if given else "Postponed."))
        if not given: continue
        orders.append({"blockId": b["id"], "day": today, "name": b["name"], "script": b["script"], "meterEntity": b["meterEntity"], "meterM3": b["meterM3"], "minutes": given, "startAfter": start, "volumeM3": volume, "expectedM3": rnd(per_hour / 4, 1)})
        pump -= given; permit -= volume; start += given
    return orders, shortages


def run(data):
    today, cfg = data["today"], data["settings"]
    yesterday, gauge = plus(today, -1), {g["day"]: g["rainMm"] for g in data["gauge"]}
    sky = {w["day"]: {**w, "rainMm": w["rainMm"] if gauge.get(w["day"]) is None else gauge[w["day"]]} for w in data["weather"]}
    known = lambda day: day in sky and sky[day]["et0Mm"] is not None and sky[day]["rainMm"] is not None
    plans = []
    for b in data["blocks"]:
        gap = None if b["ledgerDay"] is None else days_between(yesterday, b["ledgerDay"])
        plans.append((b, crop_factor(b, today), gap, gap is None or gap > 7))
    missing = sorted({plus(today, -i) for _, kc, gap, stale in plans if kc is not None and not stale for i in range(gap + 1) if not known(plus(today, -i))})
    if missing:
        return {"problem": f"No irrigation plan for {today}. Weather is missing for {', '.join(missing)}.", "mode": "none", "orders": [], "faults": [], "ledger": [], "soilCheckText": "", "question": "", "report": "", "blocks": []}

    faults, ledger, soil_checks, needs, lines, table, used = [], [], [], [], [], {}, data["usedM3"]
    et0_today, rain_today = ((sky.get(today) or {}).get(c) or 0 for c in ("et0Mm", "rainMm"))
    chance = lambda day: sky.get(day, {}).get("rainChancePct") or 0
    wet_ahead = any(chance(plus(today, i)) >= 50 for i in range(4))
    for b, kc, gap, stale in plans:
        row = table[b["id"]] = {"id": b["id"], "status": "idle", "depletionMm": None, "limitMm": None}
        say = lambda text, name=f"{b['name']} ({b['crop']})": lines.append(f"- {name}: {text}")
        if kc is None: say("no crop in the ground."); continue
        if stale:
            soil_checks.append(f"{b['name']}: " + ("no soil balance yet" if gap is None else f"the last soil balance is {gap} days old"))
            say("needs a soil check first."); row["status"] = "measure"; continue
        delivered, fault, urgent = check_delivery(b, cfg["leakM3"]) if gap > 0 else (0, None, False)
        if yesterday[:7] == today[:7]: used += delivered  # the permit counts per month
        if fault: faults.append({"blockId": b["id"], "urgent": urgent, "title": f"Irrigation fault in {b['name']}", "text": f"{b['name']} {fault}."})

        total, dry = total_water(b), balance(b, gap, today, sky, delivered)
        if gap > 0: ledger.append({"blockId": b["id"], "day": yesterday, "depletionMm": dry, "deliveredM3": delivered, "meterM3": b["lastMeterM3"] if b["meterM3"] is None else b["meterM3"]})
        demand = kc * et0_today
        limit = rnd(allowed(b, demand), 1)
        row.update(depletionMm=dry, limitMm=limit)
        facts = f"{num(dry)} mm below full, limit {num(limit)} mm"
        if b["moisturePct"] is not None:
            sensed = rnd(min(total, max(0, (b["fieldCapacity"] - b["moisturePct"] / 100) * b["rootDepthM"] * 1000)), 1)
            if abs(sensed - dry) > total * 0.25:
                soil_checks.append(f"{b['name']}: the balance says {num(dry)} mm below full, the sensor says {num(sensed)} mm")
                say(f"{facts}. The soil sensor disagrees, so it is not watered."); row["status"] = "measure"; continue
        if urgent: say(f"{facts}. On hold until the valve is checked."); row["status"] = "hold"; continue
        row["status"] = "ok"
        if dry + demand <= limit: say(f"{facts}. Enough water."); continue
        rain = rain_today * 0.5 if chance(today) >= 70 and rain_today >= 0.2 * et0_today else 0  # half, because forecasts overshoot
        if rain > 0 and dry + demand - rain <= limit and dry <= limit * 1.1: say(f"{facts}. Rain is likely today, so it waits a day."); row["status"] = "wait"; continue
        net = dry - (total * 0.1 if wet_ahead else 0)  # room for rain
        if net <= 0: say(f"{facts}. Too little room for water."); continue
        row["status"] = "water"
        needs.append({"b": b, "minutes": math.ceil(rnd(net / b["efficiency"] / b["rateMmPerHour"] * 60, 6)), "perHour": b["rateMmPerHour"] * b["areaHa"] * M3_PER_MM_HA, "facts": facts, "urgency": dry / limit})

    orders, shortages = allocate(needs, table, lines, today, cfg, cfg["monthlyPermitM3"] - used)
    volume = rnd(sum(o["volumeM3"] for o in orders), 1)
    mode = "none" if not orders else "ask" if shortages or volume > cfg["autoM3"] else "auto"
    head = f"Irrigation {today}. Water demand {num(et0_today)} mm, rain chance {num(chance(today))}%."
    report = "\n".join([head, *lines, f"Permit: {num(rnd(used, 1))} of {num(cfg['monthlyPermitM3'])} m3 used this month before today.", *(f"Short: {t}." for t in shortages)])
    listed = "\n".join(f"- {t}" for t in soil_checks)
    return {"problem": "", "mode": mode, "orders": orders, "faults": faults, "ledger": ledger, "blocks": list(table.values()), "report": report,
            "soilCheckText": f":test_tube: Please measure soil moisture and enter it in the ledger.\n{listed}" if soil_checks else "",
            "question": f"{report}\n\nStart {len(orders)} block(s) with {num(volume)} m3 in total?" if mode == "ask" else ""}


# Act

def text_technician(k, step, body):
    account = k.setting("TWILIO_ACCOUNT_SID", "EXAMPLE_SID")
    k.send(step, "POST", f"https://api.twilio.com/2010-04-01/Accounts/{account}/Messages.json", {"From": k.setting("SMS_FROM", "+15005550006"), "To": k.setting("TECHNICIAN_PHONE", "+15005550021"), "Body": body},
           headers={"content-type": "application/x-www-form-urlencoded"}, auth="basic:TWILIO_ACCOUNT_SID:TWILIO_AUTH_TOKEN")


def start_orders(k, orders):
    """Start the valves, wait, and say whether water flows in the first block."""
    # Only a new order comes back, so nothing is started twice.
    saved = {r["blockId"] for r in k.sql_write("Save orders", SAVE_ORDERS, [orders])}
    fresh = [o for o in orders if o["blockId"] in saved]
    if not fresh: return "These orders were already sent by an earlier run today, so nothing was started again."
    for o in fresh:
        k.send("Start valves", "POST", farm_url(k) + "/api/services/script/turn_on", {"entity_id": o["script"], "variables": {"minutes": o["minutes"], "start_after": o["startAfter"]}}, auth="bearer:HOME_ASSISTANT_TOKEN")
    first = fresh[0]
    if k.live: time.sleep(15 * 60)
    meter = reading(k.fetch("Read first meter", "GET", f"{farm_url(k)}/api/states/{first['meterEntity']}", auth="bearer:HOME_ASSISTANT_TOKEN", soft=True).get("state"))
    flowed = None if meter is None or first["meterM3"] is None else rnd(meter - first["meterM3"], 1)
    if flowed is not None and flowed >= first["expectedM3"] / 2: return f"Water is flowing in {first['name']}: {num(flowed)} m3 in the first 15 minutes."
    if flowed is None: line = f"{first['name']} was started, but its water meter cannot be read. Check on site that water is flowing."
    else: line = f"{first['name']} was started, but only {num(flowed)} m3 passed in 15 minutes instead of about {num(first['expectedM3'])} m3. Check the pump, filter and valve."
    text_technician(k, "Text about no flow", line)
    return line


def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#irrigation")
    if out["problem"]: k.slack("Report missing weather", channel, f":warning: {out['problem']}"); return
    # Asked first: a live run stops here until somebody decides, so nothing is sent twice.
    approved = out["mode"] == "ask" and k.approval("Ask the grower", channel, out["question"])
    for f in out["faults"]:
        k.send("Open repair ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": f["title"], "description": f["text"]}})
        if f["urgent"]: text_technician(k, "Text technician now", f["text"])
    if out["soilCheckText"]: k.slack("Ask for soil checks", channel, out["soilCheckText"])

    if out["mode"] == "none": answer, line = "nothing to water", "Nothing is watered today."
    elif out["mode"] == "ask" and not approved: answer, line = "not approved", "Nobody approved the plan, so nothing was started."
    else: answer, line = "approved" if approved else "started without asking", start_orders(k, out["orders"])
    text = f"{out['report']}\n{line}"
    k.slack("Post daily report", channel, text)
    # Saved near the end, so a run that fails is repeated with the same figures.
    k.sql_write("Save soil balance", SAVE_BALANCE, [out["ledger"]])
    k.sql_write("Close the day", "INSERT INTO irrigation_runs (day, answer, report) VALUES ($1::date, $2, $3) ON CONFLICT (day) DO NOTHING RETURNING day", [data["today"], answer, text])


if __name__ == "__main__":
    main(build_input, run, act)
