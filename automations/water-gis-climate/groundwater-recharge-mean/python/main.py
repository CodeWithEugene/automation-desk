"""Mean groundwater recharge from climate and soil layers. See ../README.md."""
import math
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

RUN_COLUMNS = ["period", "status", "meanAnnualRechargeMm", "lowMm", "highMm", "reasons", "loggedAt"]
ZONE_COLUMNS = ["period", "zone", "areaKm2", "rainfallMm", "capacityMm", "soilSource", "annualRechargeMm", "basinMeanMm"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def texture(soil):
    """Thickness-weighted mean over the top metre. SoilGrids stores clay and sand in g/kg and organic carbon in dg/kg."""
    def mean(name):
        layer = next(l for l in soil["properties"]["layers"] if l["name"] == name)
        depths = [d for d in layer["depths"] if d["range"]["bottom_depth"] <= 100]
        if not depths or any(d["values"]["mean"] is None for d in depths): return None
        thick = lambda d: d["range"]["bottom_depth"] - d["range"]["top_depth"]
        return sum(d["values"]["mean"] * thick(d) for d in depths) / sum(map(thick, depths))
    clay, sand, carbon = mean("clay"), mean("sand"), mean("soc")
    if None in (clay, sand, carbon): return None
    return {"clayPct": rnd(clay / 10, 1), "sandPct": rnd(sand / 10, 1), "organicCarbonPct": rnd(carbon / 100, 2)}


def monthly(zone, daily, nasa):
    months = {}
    for day, rain, pet in zip(daily["time"], daily["precipitation_sum"], daily["et0_fao_evapotranspiration"], strict=True):
        total = months.setdefault(day[:7], [0.0, 0.0, 0])
        total[0] += math.nan if rain is None else rain
        total[1] += math.nan if pet is None else pet
        total[2] += 1
    rate = nasa["properties"]["parameter"]["PRECTOTCORR"]  # mm per day; -999 means no data
    tidy = lambda n: None if math.isnan(n) else rnd(n, 1)
    rows = []
    for month, (rain, pet, days) in months.items():
        r = rate.get(month.replace("-", ""), -999)
        rows.append({"zoneId": zone["id"], "month": month, "precipMm": tidy(rain), "petMm": tidy(pet), "nasaPrecipMm": rnd(r * days, 1) if r >= 0 else None})
    return rows


def build_input(k):
    zones, now = k.sheet_rows("Read zones", sheet(k), "Zones"), k.now()
    first = date(int(now[:4]), int(now[5:7]), 1)
    start, end = first.replace(year=first.year - 1).isoformat(), (first - timedelta(days=1)).isoformat()
    period = f"{start[:7]} to {end[:7]}"

    published = sorted((r for r in k.sheet_rows("Read earlier runs", sheet(k), "Runs") if r["status"] == "published"), key=lambda r: r["period"])
    if any(r["period"] == period for r in published):
        k.sheet_append("Log skipped run", sheet(k), "Runs", RUN_COLUMNS, [{"period": period, "status": "skipped", "reasons": "Already published", "loggedAt": now}])
        k.stop(f"{period} is already published")
    earlier = [r for r in published if r["period"] < period]
    previous = {"period": earlier[-1]["period"], "meanAnnualRechargeMm": earlier[-1]["meanAnnualRechargeMm"]} if earlier else None

    daily = k.fetch("Fetch daily climate", "GET", "https://archive-api.open-meteo.com/v1/archive", query={
        "latitude": ",".join(str(z["latitude"]) for z in zones), "longitude": ",".join(str(z["longitude"]) for z in zones),
        "start_date": start, "end_date": end, "daily": "precipitation_sum,et0_fao_evapotranspiration", "timezone": "UTC"})
    daily = daily if isinstance(daily, list) else [daily]  # a single zone comes back as an object
    number = lambda v: None if v in ("", None) else float(v)
    out, climate = [], []
    for i, zone in enumerate(zones):
        nasa = k.fetch("Fetch NASA rainfall", "GET", "https://power.larc.nasa.gov/api/temporal/monthly/point", item=i, query={
            "parameters": "PRECTOTCORR", "community": "AG", "latitude": zone["latitude"], "longitude": zone["longitude"], "start": start[:4], "end": end[:4], "format": "JSON"})
        soil = k.fetch("Fetch soil texture", "GET", "https://rest.isric.org/soilgrids/v2.0/properties/query", item=i, query={
            "lat": zone["latitude"], "lon": zone["longitude"], "property": ["clay", "sand", "soc"], "value": "mean"})
        climate += monthly(zone, daily[i]["daily"], nasa)
        out.append({"id": zone["id"], "areaKm2": zone["areaKm2"], "rootDepthM": zone["rootDepthM"], "fieldCapacity": number(zone["fieldCapacity"]),
                    "wiltingPoint": number(zone["wiltingPoint"]), "soil": texture(soil)})
    return {"now": now, "period": period, "previous": previous, "zones": out, "climate": climate, "settings": {
        "initialStorageFraction": k.setting("INITIAL_STORAGE_FRACTION", 1), "maxSourceGapPct": k.setting("MAX_SOURCE_GAP_PCT", 25), "maxChangePct": k.setting("MAX_CHANGE_PCT", 30)}}


# Decide

def soil_of(zone):
    """(field capacity, wilting point, source). The zone table wins; SoilGrids texture fills gaps through Saxton and Rawls (2006)."""
    if zone["fieldCapacity"] is not None and zone["wiltingPoint"] is not None: return zone["fieldCapacity"], zone["wiltingPoint"], "zone table"
    if not zone["soil"]: return None
    s, c, om = zone["soil"]["sandPct"] / 100, zone["soil"]["clayPct"] / 100, zone["soil"]["organicCarbonPct"] * 1.724
    w = -0.024 * s + 0.487 * c + 0.006 * om + 0.005 * s * om - 0.013 * c * om + 0.068 * s * c + 0.031
    f = -0.251 * s + 0.195 * c + 0.011 * om + 0.006 * s * om - 0.027 * c * om + 0.452 * s * c + 0.299
    return f + 1.283 * f * f - 0.374 * f - 0.015, w + 0.14 * w - 0.02, "SoilGrids"


def check_zone(zone, soil, rows):
    issues = []
    if not zone["areaKm2"] > 0: issues.append("area must be above 0")
    if not zone["rootDepthM"] > 0: issues.append("root depth must be above 0")
    if not soil: issues.append("no soil values in the zone table or SoilGrids")
    elif not soil[0] > soil[1]: issues.append("field capacity must exceed wilting point")
    if len(rows) < 12: issues.append(f"only {len(rows)} months of climate data, need 12")
    index = lambda month: int(month[:4]) * 12 + int(month[5:7])
    for i, r in enumerate(rows):
        if i and index(r["month"]) != index(rows[i - 1]["month"]) + 1: issues.append(f"gap or duplicate before {r['month']}")
        if r["precipMm"] is None or r["precipMm"] < 0: issues.append(f"invalid rainfall in {r['month']}")
        if r["petMm"] is None or not 0 <= r["petMm"] <= 500: issues.append(f"evapotranspiration outside 0-500 mm in {r['month']}")
    return [{"zoneId": zone["id"], "problem": p} for p in issues]


def recharge(capacity, rows, start, pet_factor=1.0):
    """Thornthwaite-Mather monthly soil water balance. Returns recharge in mm per year."""
    storage, total = capacity * start, 0.0
    for r in rows:
        surplus = r["precipMm"] - r["petMm"] * pet_factor
        if surplus >= 0:
            total += max(0.0, storage + surplus - capacity)
            storage = min(capacity, storage + surplus)
        else:
            storage *= math.exp(surplus / capacity)
    return total / len(rows) * 12


def run(data):
    period, previous, cfg = data["period"], data["previous"], data["settings"]
    parts = [(z, soil_of(z), sorted((r for r in data["climate"] if r["zoneId"] == z["id"]), key=lambda r: r["month"])) for z in data["zones"]]
    issues = [i for p in parts for i in check_zone(*p)] if parts else [{"zoneId": None, "problem": "no zones supplied"}]
    if issues:
        text = "; ".join(f"{i['zoneId'] or 'input'}: {i['problem']}" for i in issues)
        return {"status": "blocked", "period": period, "meanAnnualRechargeMm": None, "lowMm": None, "highMm": None, "rows": [], "reasons": [], "issues": issues,
                "message": f"Recharge run for {period} is blocked. {text}"}

    reasons, results, start = [], [], cfg["initialStorageFraction"]
    for zone, (field, wilt, source), rows in parts:
        capacity = (field - wilt) * zone["rootDepthM"] * 1000
        rain = sum(r["precipMm"] for r in rows)
        if any(r["nasaPrecipMm"] is None for r in rows): reasons.append(f"{zone['id']}: NASA rainfall is incomplete, so rainfall has no cross-check")
        elif rain > 0:
            gap = rnd((sum(r["nasaPrecipMm"] for r in rows) / rain - 1) * 100)
            if abs(gap) > cfg["maxSourceGapPct"]: reasons.append(f"{zone['id']}: NASA rainfall differs from Open-Meteo by {gap}% (limit {cfg['maxSourceGapPct']}%)")
        results.append((zone, source, capacity, rain, [recharge(capacity, rows, start, f) for f in (1.0, 1.1, 0.9)]))
    area = sum(z["areaKm2"] for z in data["zones"])
    mean, low, high = (rnd(sum(r[4][i] * r[0]["areaKm2"] for r in results) / area, 1) for i in range(3))

    if previous and previous["meanAnnualRechargeMm"] > 0:
        change = rnd((mean / previous["meanAnnualRechargeMm"] - 1) * 100)
        if abs(change) > cfg["maxChangePct"]: reasons.append(f"The mean moved {change}% since {previous['period']} (limit {cfg['maxChangePct']}%)")
    return {
        "status": "review" if reasons else "ok", "period": period, "meanAnnualRechargeMm": mean, "lowMm": low, "highMm": high,
        "rows": [dict(zip(ZONE_COLUMNS, (period, z["id"], z["areaKm2"], rnd(rain, 1), rnd(cap, 1), source, rnd(r[0], 1), mean))) for z, source, cap, rain, r in results],
        "reasons": reasons, "issues": [],
        "message": f"Mean annual recharge for {period} is {num(mean)} mm ({num(low)} to {num(high)} mm if evapotranspiration is off by 10%), over {num(rnd(area, 1))} km2 in {len(results)} zone(s).",
    }


# Act

def open_issue(k, step, summary, text):
    k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": text}})


def act(k, data, out):
    channel, period = k.setting("SLACK_CHANNEL", "#water-data"), out["period"]
    log = lambda step, status, reasons: k.sheet_append(step, sheet(k), "Runs", RUN_COLUMNS, [{
        **{c: out[c] for c in ("meanAnnualRechargeMm", "lowMm", "highMm") if status == "published"}, "period": period, "status": status, "reasons": reasons, "loggedAt": data["now"]}])
    if out["status"] == "blocked":
        k.slack("Alert data owner", channel, f":warning: {out['message']}")
        open_issue(k, "Open data issue", f"Recharge run blocked for {period}", out["message"])
        return log("Log blocked run", "blocked", out["message"])
    if out["status"] == "review":
        listed = "\n".join(f"- {r}" for r in out["reasons"])
        if not k.approval("Ask hydrologist", channel, f"{out['message']}\n\nWhy this needs a look:\n{listed}\n\nPublish it?"):
            open_issue(k, "Open review task", f"Recharge figure rejected for {period}", "\n".join(out["reasons"]))
            return log("Log rejected run", "rejected", "; ".join(out["reasons"]))

    k.sheet_append("Append zone results", sheet(k), "Recharge", ZONE_COLUMNS, out["rows"])
    k.slack("Post the figure", channel, out["message"])
    zones = [f"{z['zone']}: {num(z['annualRechargeMm'])} mm on {num(z['areaKm2'])} km2 (capacity {num(z['capacityMm'])} mm, soil from {z['soilSource']})" for z in out["rows"]]
    notes = ["Reviewed and approved despite:", *out["reasons"]] if out["reasons"] else ["No checks were raised."]
    k.gmail("Email the report", k.setting("REPORT_TO", "water-team@example.com"), f"Groundwater recharge, {period}", "\n".join([out["message"], "", *zones, "", *notes]))
    return log("Log published run", "published", "; ".join(out["reasons"]))  # last, so a failed run is retried


if __name__ == "__main__":
    main(build_input, run, act)
