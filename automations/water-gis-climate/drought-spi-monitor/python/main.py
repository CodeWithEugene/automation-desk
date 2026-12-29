"""Drought monitor with the standardised precipitation index. See ../README.md."""
import calendar
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

STAGES = ["normal", "watch", "warning", "emergency"]
WELL = {"low": "much below normal", "below": "below normal", "ok": "normal or higher"}
RULES = {"baselineStart": 1991, "baselineEnd": 2020, "minYears": 30, "dryMm": 1, "minMeanMmPerMonth": 10, "maxSourceGap": 1, "wellMinYears": 10, "wellMaxAgeMonths": 1}
READ_STAGES = """SELECT DISTINCT ON (area_id) area_id, to_char(month, 'YYYY-MM') AS month, stage FROM drought_status
    WHERE decision <> 'blocked' ORDER BY area_id, drought_status.month DESC"""
READ_RAIN = "SELECT area_id, source, json_object_agg(to_char(month, 'YYYY-MM'), mm::float8 ORDER BY month) AS months FROM rain_monthly GROUP BY area_id, source"
SAVE_RAIN = """INSERT INTO rain_monthly (area_id, source, month, mm) SELECT "areaId", source, (month || '-01')::date, mm
    FROM json_to_recordset($1::json) AS r("areaId" text, source text, month text, mm numeric)
    ON CONFLICT (area_id, source, month) DO UPDATE SET mm = excluded.mm RETURNING area_id"""
SAVE_STATUS = """INSERT INTO drought_status (month, area_id, stage, proposed, decision, spi3, spi6, spi12, nasa_spi3, nasa_spi6, nasa_spi12, well, reasons)
    SELECT (month || '-01')::date, "areaId", stage, proposed, decision, spi3, spi6, spi12, "nasaSpi3", "nasaSpi6", "nasaSpi12", well, reasons
    FROM json_to_recordset($1::json) AS r(month text, "areaId" text, stage int, proposed int, decision text, spi3 numeric, spi6 numeric, spi12 numeric, "nasaSpi3" numeric, "nasaSpi6" numeric, "nasaSpi12" numeric, well text, reasons text)
    ON CONFLICT (area_id, month) DO UPDATE SET stage = excluded.stage, proposed = excluded.proposed, decision = excluded.decision, spi3 = excluded.spi3, spi6 = excluded.spi6, spi12 = excluded.spi12,
    nasa_spi3 = excluded.nasa_spi3, nasa_spi6 = excluded.nasa_spi6, nasa_spi12 = excluded.nasa_spi12, well = excluded.well, reasons = excluded.reasons RETURNING area_id"""


def month_index(m): return int(m[:4]) * 12 + int(m[5:7]) - 1
def month_name(i): return f"{i // 12}-{i % 12 + 1:02d}"
def days_in(m): return calendar.monthrange(int(m[:4]), int(m[5:7]))[1]


# Collect

def monthly_totals(area, end, era5, nasa):
    """One row per source and complete month. A month with a missing day stays out."""
    sums = {}
    for day, rain in zip(era5["daily"]["time"], era5["daily"]["precipitation_sum"], strict=True):
        s = sums.setdefault(day[:7], [0.0, 0])
        if rain is not None: s[0] += rain; s[1] += 1
    rows = [{"areaId": area["id"], "source": "era5", "month": m, "mm": rnd(mm, 1)} for m, (mm, days) in sums.items() if days == days_in(m)]
    # NASA gives mm per day. -999 means no data and month 13 is the yearly mean.
    for key, rate in sorted(nasa["properties"]["parameter"]["PRECTOTCORR"].items()):
        month = f"{key[:4]}-{key[4:]}"
        if rate >= 0 and key[4:] != "13" and month <= end[:7]: rows.append({"areaId": area["id"], "source": "nasa", "month": month, "mm": rnd(rate * days_in(month), 1)})
    return rows


def build_input(k):
    sheet, channel, now = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("SLACK_CHANNEL", "#drought"), k.now()
    first_month, refresh = k.setting("FIRST_MONTH", "1990-01"), k.setting("REFRESH_MONTHS", 4)
    month = month_name(month_index(now[:7]) - 1)
    rows = k.sheet_rows("Read areas", sheet, "Areas")
    last = {r["area_id"]: r for r in k.sql_rows("Read last stages", READ_STAGES)}
    areas = [a for a in rows if a["id"] and last.get(a["id"], {}).get("month") != month]
    if not areas:
        k.slack("Say it is done", channel, f"The drought check for {month} is already complete for every area.")
        k.stop(f"{month} is complete")

    stored = {(r["area_id"], r["source"]): r["months"] for r in k.sql_rows("Read rain archive", READ_RAIN)}
    wells = k.sheet_rows("Read well levels", sheet, "Wells")
    end, fresh = f"{month}-{days_in(month):02d}", []
    for i, a in enumerate(areas):
        # A new area gets the full record, others the last months, because ERA5 is revised.
        complete = all(first_month in stored.get((a["id"], s), {}) for s in ("era5", "nasa"))
        start = (month_name(month_index(month) - refresh + 1) if complete else first_month) + "-01"
        place = {"latitude": a["latitude"], "longitude": a["longitude"]}
        era5 = k.fetch("Fetch ERA5 rain", "GET", "https://archive-api.open-meteo.com/v1/archive", item=i, query={
            **place, "start_date": start, "end_date": end, "daily": "precipitation_sum", "models": "era5", "timezone": "UTC"})
        nasa = k.fetch("Fetch NASA rain", "GET", "https://power.larc.nasa.gov/api/temporal/monthly/point", item=i, query={
            "parameters": "PRECTOTCORR", "community": "AG", **place, "start": start[:4], "end": end[:4], "format": "JSON"})
        fresh.append(monthly_totals(a, end, era5, nasa))
    for rows in fresh: k.sql_write("Save rain archive", SAVE_RAIN, [rows])  # per area, because psql gets its values through size-limited variables

    for r in (r for rows in fresh for r in rows): stored.setdefault((r["areaId"], r["source"]), {})[r["month"]] = r["mm"]
    months = [month_name(i) for i in range(month_index(first_month), month_index(month) + 1)]
    series = lambda area, source: {"start": first_month, "mm": [stored.get((area, source), {}).get(m) for m in months]}
    out = []
    for a in areas:
        well = str(a.get("wellId") or "")
        out.append({"id": a["id"], "name": a["name"], "contact": a.get("contactEmail") or "", "wellId": well, "previousStage": last.get(a["id"], {}).get("stage", 0),
                    "era5": series(a["id"], "era5"), "nasa": series(a["id"], "nasa"),
                    "wells": [{"month": w["month"], "depthM": w["depthM"]} for w in wells if well and str(w["wellId"]) == well and isinstance(w["depthM"], (int, float))]})
    return {"now": now, "month": month, "areas": out, "settings": k.setting("RULES", RULES)}


# Decide: the statistics. The same algorithms as in logic.js, so that all versions give the same index.

def add(values):
    """A plain loop, because Python's sum() corrects rounding errors that the other versions keep."""
    s = 0.0
    for v in values: s += v
    return s


def ln_gamma(z):
    """Log of the gamma function (Lanczos, g = 7)."""
    c = [676.5203681218851, -1259.1392167224028, 771.32342877765313, -176.61502916214059, 12.507343278686905, -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7]
    s, t = 0.99999999999980993, z + 6.5
    for i, v in enumerate(c): s += v / (z + i)
    return 0.5 * math.log(2 * math.pi) + (z - 0.5) * math.log(t) - t + math.log(s)


def gamma_cdf(a, x):
    """Share of a gamma distribution with shape a and scale 1 that lies below x: a series for small x, a continued fraction (Lentz) for large x."""
    front = math.exp(a * math.log(x) - x - ln_gamma(a))
    if x < a + 1:
        term = total = 1 / a
        n = 1
        while n < 1000 and term > total * 1e-15:
            term *= x / (a + n)
            total += term
            n += 1
        return total * front
    b = x + 1 - a
    c, d = 1e300, 1 / b
    h = d
    for i in range(1, 1000):
        an = -i * (i - a)
        b += 2
        d = 1 / (an * d + b)
        c = b + an / c
        h *= d * c
        if abs(d * c - 1) < 1e-15: break
    return 1 - front * h


def normal_quantile(p):
    """Inverse of the standard normal distribution (Acklam). The relative error is below 1.2e-9."""
    def poly(cs, x):
        s = 0.0
        for c in cs: s = s * x + c
        return s
    tail = lambda q: (poly([-7.784894002430293e-3, -3.223964580411365e-1, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783], q)
                      / poly([7.784695709041462e-3, 3.224671290700398e-1, 2.445134137142996, 3.754408661907416, 1], q))
    if p < 0.02425: return tail(math.sqrt(-2 * math.log(p)))
    if p > 1 - 0.02425: return -tail(math.sqrt(-2 * math.log(1 - p)))
    q, r = p - 0.5, (p - 0.5) * (p - 0.5)
    return (poly([-39.69683028665376, 220.9460984245205, -275.9285104469687, 138.357751867269, -30.66479806614716, 2.506628277459239], r) * q
            / poly([-54.47609879822406, 161.5858368580409, -155.6989798598866, 66.80131188771972, -13.28068155288572, 1], r))


def rain_total(series, k, i):
    """Rain over the k months that end at month i. None when a month is missing."""
    at = i - month_index(series["start"])
    if at - k + 1 < 0 or at >= len(series["mm"]): return None
    part = series["mm"][at - k + 1:at + 1]
    return None if None in part else add(part)


def fit_month(series, k, month, cfg):
    """Gamma fit (Thom's maximum likelihood estimate) for one calendar month over the baseline years. Dry totals are counted apart, because a gamma has no zero."""
    known = [v for y in range(cfg["baselineStart"], cfg["baselineEnd"] + 1) if (v := rain_total(series, k, y * 12 + month)) is not None]
    wet = [v for v in known if v >= cfg["dryMm"]]
    n, dry = len(known), len(known) - len(wet)
    if n < cfg["minYears"]: return {"problem": f"only {n} complete baseline years, need {cfg['minYears']}"}
    floor = (dry + 1) / (2 * (n + 1))
    mean = add(wet) / (len(wet) or 1)
    if normal_quantile(floor) > -1 or mean * len(wet) / n < cfg["minMeanMmPerMonth"] * k: return {"dryTime": True}
    spread = math.log(mean) - add(math.log(v) for v in wet) / len(wet)
    if not spread > 1e-9: return {"problem": "every baseline year has the same rain, so the record looks wrong"}
    shape = (1 + math.sqrt(1 + 4 * spread / 3)) / (4 * spread)
    return {"shape": shape, "scale": mean / shape, "dryShare": dry / (n + 1), "floor": floor}


def index_for(series, k, cfg):
    fits = {}

    def at(i):
        """(SPI, rain, fit) for the k months that end at month i."""
        if i % 12 not in fits: fits[i % 12] = fit_month(series, k, i % 12, cfg)
        fit, mm = fits[i % 12], rain_total(series, k, i)
        if "shape" not in fit or mm is None: return None, mm, fit
        p = fit["floor"] if mm < cfg["dryMm"] else fit["dryShare"] + (1 - fit["dryShare"]) * gamma_cdf(fit["shape"], mm / fit["scale"])
        return max(-3, min(3, rnd(normal_quantile(max(1e-6, min(1 - 1e-6, p))), 2))), mm, fit
    return at


# Decide: the drought

def assess_scale(area, k, now, cfg):
    """WMO: a drought starts when the index, staying negative, reaches -1 and ends when it turns positive."""
    at = index_for(area["era5"], k, cfg)
    spi, mm, fit = at(now)
    # A dry season without a usable index inside the event does not end it.
    size, worst, first, i = 0.0, 0, now, now
    while spi is not None:
        value, rain, past = at(i)
        if rain is None or (value is None and "dryTime" not in past) or (value is not None and value > 0): break
        if value is not None: size, worst, first = size - value, min(worst, value), i
        i -= 1
    active = worst <= -1
    return {"months": k, "spi": spi, "nasaSpi": index_for(area["nasa"], k, cfg)(now)[0], "totalMm": None if mm is None else rnd(mm, 1), "dryTime": "dryTime" in fit, "problem": fit.get("problem"),
            "inDrought": active, "severity": 0 if spi is None else 3 if spi <= -2 else 2 if spi <= -1.5 else 1 if spi <= -1 else 0,
            "since": month_name(first) if active else None, "magnitude": rnd(size, 2) if active else None}


def percentile(ordered, p):
    """Percentile as in the NIST handbook, the method that USGS uses for well levels."""
    at = p * (len(ordered) + 1)
    k = math.floor(at)
    if k < 1: return ordered[0]
    if k >= len(ordered): return ordered[-1]
    return ordered[k - 1] + (at - k) * (ordered[k] - ordered[k - 1])


def well_class(wells, now, cfg):
    """The newest reading against the same calendar month in other years. Depth grows downwards, so levels are negative depths."""
    past = sorted((w for w in wells if month_index(w["month"]) <= now), key=lambda w: w["month"])
    if not past or now - month_index(past[-1]["month"]) > cfg["wellMaxAgeMonths"]: return None
    recent = past[-1]
    others = sorted(-w["depthM"] for w in wells if w["month"] < recent["month"] and w["month"][5:] == recent["month"][5:])
    if len(others) < cfg["wellMinYears"]: return None
    level = -recent["depthM"]
    return "low" if level < percentile(others, 0.1) else "below" if level < percentile(others, 0.25) else "ok"


def assess(area, now, cfg):
    name, previous = area["name"], area["previousStage"]
    base = {"areaId": area["id"], "name": name, "contact": area["contact"], "previousStage": previous}
    scales = [assess_scale(area, k, now, cfg) for k in (3, 6, 12)]
    found = ["rain is missing in the last 12 months" if s["totalMm"] is None else s["problem"] for s in scales]
    problems = list(dict.fromkeys(p for p in found if p))
    if problems:
        return {**base, "stage": previous, "decision": "blocked", "well": None, "wellRequest": False, "reasons": problems, "scales": scales,
                "line": f"{name}: not assessed, {'; '.join(problems)}. The stage stays at {STAGES[previous]}."}

    s3, s6, s12 = scales
    well = well_class(area["wells"], now, cfg)
    stage = 1 if any(s["inDrought"] for s in scales) else 0
    if s12["inDrought"] or (s3["severity"] >= 2 and s6["severity"] >= 2): stage = 2
    if s12["inDrought"] and s12["severity"] >= 2 and well == "low": stage = 3

    reasons = []
    for s in scales:
        if s["inDrought"]: reasons.append(f"{s['months']}-month rain has been in drought since {s['since']} (SPI {num(s['spi'])}, magnitude {num(s['magnitude'])})")
        if s["dryTime"]: reasons.append(f"{s['months']}-month rain is always low at this time of year, so its SPI is not used")
    apart = [s for s in scales if s["spi"] is not None and s["nasaSpi"] is not None and abs(rnd(s["spi"] - s["nasaSpi"], 2)) >= cfg["maxSourceGap"]]
    reasons += [f"the sources disagree on {s['months']}-month rain: SPI {num(s['spi'])} from ERA5, {num(s['nasaSpi'])} from NASA POWER" for s in apart]
    if stage and all(s["nasaSpi"] is None for s in scales): reasons.append("NASA POWER has no value, so the rain has no second source")
    if well and stage: reasons.append(f"the well is {WELL[well]} for the month")
    if well == "low" and not s12["inDrought"]: reasons.append("the well is much below normal without a 12-month rain drought, so check pumping before blaming the weather")

    changed = stage != previous
    spis = ", ".join(f"SPI-{s['months']} {'not used' if s['spi'] is None else num(s['spi'])}" for s in scales)
    return {**base, "stage": stage, "decision": "hold" if not changed else "ask" if max(stage, previous) >= 2 or apart else "auto", "well": well,
            "wellRequest": stage >= 2 and area["wellId"] != "" and well is None, "reasons": reasons, "scales": scales,
            "line": f"{name}: {STAGES[stage]}{f' (was {STAGES[previous]})' if changed else ''}. {spis}{f', well {WELL[well]}' if well else ''}."}


def run(data):
    month = data["month"]
    results = [assess(a, month_index(month), data["settings"]) for a in data["areas"]]
    asks = ["\n".join([r["line"], *(f"- {x}" for x in r["reasons"])]) for r in results if r["decision"] == "ask"]
    return {
        "month": month, "areas": results,
        "blocked": [{"areaId": r["areaId"], "name": r["name"], "title": f"Drought data problem in {r['name']}, {month}", "text": r["line"]} for r in results if r["decision"] == "blocked"],
        "wellRequests": [{"areaId": r["areaId"], "name": r["name"], "title": f"Measure the monitoring well in {r['name']}",
                          "text": f"{r['name']} is at drought stage {STAGES[r['stage']]} and has no usable well reading for {month}. Please measure depth to water and add it to the Wells tab."} for r in results if r["wellRequest"]],
        "question": f"Drought stages for {month} need your decision.\n\n" + "\n\n".join(asks) + "\n\nPublish these changes?" if asks else None,
    }


# Act

def open_task(k, step, summary, text):
    k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": text}})


def act(k, _data, out):
    channel, month = k.setting("SLACK_CHANNEL", "#drought"), out["month"]
    approved = out["question"] is not None and k.approval("Ask drought lead", channel, out["question"])
    lines, rows = [], []
    for a in out["areas"]:
        decision = a["decision"] if a["decision"] != "ask" else "approved" if approved else "rejected"
        stage = a["previousStage"] if decision == "rejected" else a["stage"]  # a refused area keeps its earlier stage
        detail = "\n".join([a["line"], *(f"- {r}" for r in a["reasons"])])
        if decision in ("auto", "approved"):
            subject = f"Drought stage for {a['name']}: {STAGES[stage]}"
            if a["contact"]: k.gmail("Email area contact", a["contact"], subject, detail)
            else: k.slack("Report missing contact", channel, f"{subject}. Nobody was told, because the Areas tab has no contact.")
        if decision == "rejected": open_task(k, "Open review task", f"Drought stage refused for {a['name']}, {month}", "\n".join([a["line"], *a["reasons"]]))
        lines.append(f"{a['name']}: stays at {STAGES[stage]}, the change to {STAGES[a['stage']]} was refused." if decision == "rejected" else a["line"])
        spi = {f"{prefix}{s['months']}": s[key] for prefix, key in (("spi", "spi"), ("nasaSpi", "nasaSpi")) for s in a["scales"]}
        rows.append({"month": month, "areaId": a["areaId"], "stage": stage, "proposed": a["stage"], "decision": decision, **spi, "well": a["well"], "reasons": "; ".join(a["reasons"])})
    bulletin = "\n".join([f"Drought bulletin for {month}", *lines])
    k.slack("Post bulletin", channel, bulletin)
    k.gmail("Email bulletin", k.setting("BULLETIN_TO", "water-team@example.com"), f"Drought bulletin, {month}", bulletin)
    for b in out["blocked"]: open_task(k, "Open data task", b["title"], b["text"])
    for w in out["wellRequests"]: open_task(k, "Request well reading", w["title"], w["text"])
    k.sql_write("Save drought status", SAVE_STATUS, [rows])  # last, so a failed run is repeated


if __name__ == "__main__":
    main(build_input, run, act)
