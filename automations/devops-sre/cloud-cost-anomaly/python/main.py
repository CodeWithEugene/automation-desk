"""Find unusual Google Cloud costs and say what caused them. See ../README.md."""
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

DAILY = ("SELECT project, service, currency, STRING_AGG(FORMAT('%s=%.2f', day, total), ',' ORDER BY day) AS days FROM (SELECT FORMAT_DATE('%F', DATE(usage_start_time)) AS day, "
         "IFNULL(project.id, '(no project)') AS project, service.description AS service, ANY_VALUE(currency) AS currency, SUM(cost) AS total FROM `{table}` WHERE cost_type = 'regular' "
         "AND DATE(usage_start_time) BETWEEN @start AND @end AND DATE(_PARTITIONTIME) >= @start GROUP BY 1, 2, 3) GROUP BY 1, 2, 3 HAVING MAX(total) >= 1 ORDER BY 1, 2")
SKUS = ("SELECT FORMAT_DATE('%F', day) AS day, project, service, sku, ROUND(SUM(IF(fresh, cost, 0)), 2) AS cost, SUM(IF(fresh, units, 0)) AS units, ROUND(SUM(IF(fresh, 0, cost)), 2) AS cost_before, "
        "SUM(IF(fresh, 0, units)) AS units_before FROM (SELECT IF(DATE(usage_start_time) >= @recent, DATE(usage_start_time), DATE_ADD(DATE(usage_start_time), INTERVAL 7 DAY)) AS day, "
        "DATE(usage_start_time) >= @recent AS fresh, IFNULL(project.id, '(no project)') AS project, service.description AS service, sku.description AS sku, cost, usage.amount_in_pricing_units AS units "
        "FROM `{table}` WHERE cost_type = 'regular' AND DATE(_PARTITIONTIME) >= DATE_SUB(@recent, INTERVAL 7 DAY) AND (DATE(usage_start_time) BETWEEN @recent AND @end OR DATE(usage_start_time) "
        "BETWEEN DATE_SUB(@recent, INTERVAL 7 DAY) AND DATE_SUB(@end, INTERVAL 7 DAY))) GROUP BY 1, 2, 3, 4 HAVING cost - cost_before >= 5 ORDER BY cost - cost_before DESC LIMIT 500")
WINDOW = 63


def shift(day, n): return (date.fromisoformat(day) + timedelta(days=n)).isoformat()
def between(start, day): return (date.fromisoformat(day) - date.fromisoformat(start)).days


# Collect

def query(k, step, sql, names):
    """Runs one BigQuery query and returns its rows as lists of text."""
    project = k.setting("BILLING_PROJECT", "billing-admin")
    table = k.setting("BILLING_TABLE", "billing-admin.billing.gcp_billing_export_v1_XXXXXX_XXXXXX_XXXXXX")
    r = k.fetch(step, "POST", f"https://bigquery.googleapis.com/bigquery/v2/projects/{project}/queries", auth="bearer:GOOGLE_CLOUD_ACCESS_TOKEN", body={
        "query": sql.replace("{table}", table), "useLegacySql": False, "parameterMode": "NAMED", "location": k.setting("BIGQUERY_LOCATION", "EU"), "timeoutMs": 60000,
        "queryParameters": [{"name": n, "parameterType": {"type": "DATE"}, "parameterValue": {"value": v}} for n, v in names.items()]})
    if not r.get("jobComplete") or r.get("pageToken"): raise RuntimeError(f"{step} did not return a complete answer")
    return [[c["v"] for c in row["f"]] for row in r.get("rows") or []]


def build_input(k):
    now, sheet = k.now(), k.setting("SHEET_ID", "YOUR_SHEET_ID")
    cfg = {name: k.setting(env, default) for name, env, default in (
        ("defaultChannel", "DEFAULT_CHANNEL", "#cloud-costs"), ("financeEmail", "FINANCE_EMAIL", "finops@example.com"), ("sensitivity", "SENSITIVITY", 3.5), ("minExcess", "MIN_EXCESS", 25),
        ("newServiceLimit", "NEW_SERVICE_LIMIT", 50), ("dropLimit", "DROP_LIMIT", 100), ("askLimit", "ASK_LIMIT", 200))}
    owners, accepted, history = (k.sheet_rows(step, sheet, tab) for step, tab in (("Read owners", "Owners"), ("Read accepted increases", "Accepted"), ("Read earlier alerts", "Alerts")))
    start, recent, end = (shift(now[:10], -n) for n in (WINDOW, 3, 1))
    series = []
    for project, service, currency, days in query(k, "Query daily costs", DAILY, {"start": start, "end": end}):
        costs = [0.0] * WINDOW
        for part in days.split(","):
            day, cost = part.split("=")
            costs[between(start, day)] = float(cost)
        series.append({"project": project, "service": service, "currency": currency, "costs": costs})
    skus = [{"day": day, "project": project, "service": service, "sku": sku, **dict(zip(("cost", "units", "costBefore", "unitsBefore"), map(float, numbers)))}
            for day, project, service, sku, *numbers in query(k, "Query SKU changes", SKUS, {"recent": recent, "end": end})]
    return {"now": now, "start": start, "series": series, "skus": skus,
            "owners": [{"project": o["project"], "team": o.get("team") or "nobody", "channel": o.get("channel") or cfg["defaultChannel"], "email": o.get("email") or cfg["financeEmail"]} for o in owners if o.get("project")],
            "expected": [{"project": e["project"], "service": e.get("service") or "*", "until": str(e["until"])} for e in accepted if e.get("project")],
            "history": [{**{f: h[f] for f in ("day", "project", "service", "kind")}, "excess": float(h["excess"])} for h in history if h.get("day")], "settings": cfg}


# Decide

def money(n, currency): return f"{n:.2f} {currency}"
def percent(now, before): return f"{rnd((now / before - 1) * 100):+d}%"


def median(values):
    s, m = sorted(values), len(values) // 2
    return s[m] if len(s) % 2 else (s[m - 1] + s[m]) / 2


def month_before(day):
    """The same date one month earlier, or None for a date that month does not have."""
    y, m, d = map(int, day.split("-"))
    try: return date(y - (m == 1), m - 1 or 12, d).isoformat()
    except ValueError: return None


def judge(costs, i, start, cfg):
    """Compares a day with the same weekday in earlier weeks. Median and MAD are not moved by one earlier spike."""
    cost, first = costs[i], next((j for j, c in enumerate(costs) if c > 0), None)
    if first is None or i < first: return None
    if i - first < 14: return {"kind": "new", "cost": cost, "expected": 0, "excess": cost} if cost >= cfg["newServiceLimit"] else None
    peers = costs[i - 7:first - 1 if first else None:-7][:8]
    if len(peers) < 4: peers = costs[i - 14:i]
    expected = median(peers)
    spread = max(1.4826 * median([abs(p - expected) for p in peers]), 0.05 * expected, 1)
    excess = rnd(cost - expected, 2)
    found = {"cost": cost, "expected": rnd(expected, 2), "excess": excess}
    limit = expected + cfg["sensitivity"] * spread
    if cost > limit and excess >= cfg["minExcess"]:
        # Support plans, licences and commitments are charged on one day of each month.
        last = month_before(shift(start, i))
        j = between(start, last) if last else -1
        return {**found, "kind": "monthly" if j >= 0 and costs[j] > limit and costs[j] >= 0.8 * cost else "spike"}
    if cost < expected - cfg["sensitivity"] * spread and cost < expected / 2 and -excess >= cfg["dropLimit"]: return {**found, "kind": "drop"}
    return None


def explain(skus, currency):
    """Says whether the increase comes from more usage, a higher price or something new."""
    if not skus: return "No single SKU explains it."
    top = skus[0]
    why = f"{top['sku']} was not used a week earlier."
    if top["costBefore"] > 0 and top["unitsBefore"] > 0 and top["units"] > 0:
        usage, price = top["units"] / top["unitsBefore"] - 1, (top["cost"] / top["units"]) / (top["costBefore"] / top["unitsBefore"]) - 1
        why = f"Usage of {top['sku']} changed by {percent(1 + usage, 1)}."
        if abs(price) > 0.05 and abs(usage) < 0.1: why = f"The price per unit of {top['sku']} changed by {percent(1 + price, 1)}, usage hardly moved."
    return "\n".join([why, *(f"- {s['sku']}: {money(s['costBefore'], currency)} a week earlier, now {money(s['cost'], currency)}" for s in skus[:3])])


def fresh_days(series, told, data, counts):
    """Unusual days that no earlier run has recorded."""
    costs, start, last = series["costs"], data["start"], len(series["costs"]) - 1
    out = []
    # A day that is still incomplete can only show too little, so an increase is real at once. A drop is trusted only on the third day.
    for i in (last - 2, last - 1, last):
        f, day = judge(costs, i, start, data["settings"]), shift(start, i)
        if not f or (f["kind"] == "drop" and i != last - 2) or any(h["day"] == day for h in told): continue
        if f["kind"] == "monthly": counts["monthly"] += 1
        elif f["kind"] == "drop":
            if not any(h["kind"] == "drop" and h["day"] >= shift(day, -7) for h in told): out.append({"day": day, **f})
        elif any(e["project"] == series["project"] and e["service"] in ("*", series["service"]) and day <= e["until"] for e in data["expected"]): counts["accepted"] += 1
        else: out.append({"day": day, **f})
    return out


def episode_of(told, fresh):
    """The latest run of high days, with gaps of at most one day."""
    high = sorted([{**h, "fresh": f} for f, group in ((False, told), (True, fresh)) for h in group if h["kind"] != "drop"], key=lambda h: h["day"], reverse=True)
    episode = []
    for h in high:
        if not episode or shift(h["day"], 2) >= episode[0]["day"]: episode.insert(0, h)
    return episode


def check_series(s, data, out, counts):
    project, service, currency, cfg = s["project"], s["service"], s["currency"], data["settings"]
    owner = next((o for p in (project, "*") for o in data["owners"] if o["project"] == p), {"team": "nobody", "channel": cfg["defaultChannel"], "email": cfg["financeEmail"]})
    told = [h for h in data["history"] if h["project"] == project and h["service"] == service]
    fresh = fresh_days(s, told, data, counts)
    names = {"project": project, "service": service, "team": owner["team"], "channel": owner["channel"], "email": owner["email"]}
    where = f"*{service}* in *{project}*"
    out["rows"] += [{"day": f["day"], "project": project, "service": service, **{c: f[c] for c in ("kind", "cost", "expected", "excess")}, "alertedOn": data["now"][:10]} for f in fresh]

    drop = next((f for f in fresh if f["kind"] == "drop"), None)
    if drop:
        out["alerts"].append({**names, "day": drop["day"], "kind": "drop", "excess": drop["excess"], "days": 1, "ask": False, "text":
            f":chart_with_downwards_trend: {where} cost {money(drop['cost'], currency)} on {drop['day']}, usually about {money(drop['expected'], currency)}. If nobody switched it off, check that it still runs."})
    episode = episode_of(told, fresh)
    if not episode: return
    total, newest, before = rnd(sum(h["excess"] for h in episode), 2), episode[-1], [h for h in episode if not h["fresh"]]
    if len(before) == len(episode):
        if newest["day"] == shift(data["start"], len(s["costs"]) - 4):
            out["closings"].append({"channel": owner["channel"], "text": f":white_check_mark: {where} is back to normal. The extra cost was {money(total, currency)} over {len(episode)} day(s), the last on {newest['day']}."})
        return
    # Speak on the first day, on the third, and when it doubles. Other days are only recorded.
    peak = max([0, *(h["excess"] for h in before)])
    if before and not len(before) < 3 <= len(episode) and newest["excess"] < 2 * peak: return
    found = sorted((x for x in data["skus"] if x["project"] == project and x["service"] == service and x["day"] == newest["day"]), key=lambda x: x["costBefore"] - x["cost"])
    lead = (f":new: {where} is new and cost {money(newest['cost'], currency)} on {newest['day']}." if newest["kind"] == "new" else
            f":chart_with_upwards_trend: {where} cost {money(newest['cost'], currency)} on {newest['day']}, usually about {money(newest['expected'], currency)}.")
    story = f" Day {len(episode)} of high cost, {money(total, currency)} extra so far." if len(episode) > 1 else ""
    out["alerts"].append({**names, "day": newest["day"], "kind": newest["kind"], "excess": newest["excess"], "days": len(episode), "ask": False, "text": f"{lead}{story}\n{explain(found, currency)}"})


def run(data):
    series, cfg = data["series"], data["settings"]
    out, counts = {"status": "quiet", "message": "", "alerts": [], "closings": [], "rows": []}, {"monthly": 0, "accepted": 0}
    if not any(c > 0 for s in series for c in s["costs"][-2:]):
        return {**out, "status": "stale", "message": f"No cost data for the two days before {data['now'][:10]}. The billing export may have stopped, so nothing was checked."}
    for s in series: check_series(s, data, out, counts)
    out["alerts"].sort(key=lambda a: -a["excess"])
    # One question a day, for the most expensive case.
    for top in out["alerts"][:1]:
        if top["kind"] != "drop" and (top["excess"] >= cfg["askLimit"] or top["days"] >= 3): top["ask"] = True
    if out["alerts"] or out["closings"] or out["rows"]: out["status"] = "report"
    out["message"] = f"{len(series)} series checked: {len(out['alerts'])} alert(s), {len(out['closings'])} back to normal, {counts['monthly']} monthly charge(s), {counts['accepted']} accepted."
    return out


# Act

def activity(k, i, alert):
    """Who created or changed something in the project that day."""
    log = k.fetch("Read admin activity", "POST", "https://logging.googleapis.com/v2/entries:list", auth="bearer:GOOGLE_CLOUD_ACCESS_TOKEN", item=i, soft=True, body={
        "resourceNames": [f"projects/{alert['project']}"], "orderBy": "timestamp desc", "pageSize": 200,
        "filter": f"log_id(\"cloudaudit.googleapis.com/activity\") AND timestamp >= \"{alert['day']}T00:00:00Z\" AND timestamp <= \"{alert['day']}T23:59:59Z\""})
    if log.get("error"): return "The audit log could not be read."
    counts = {}
    for entry in log.get("entries") or []:
        p = entry.get("protoPayload") or {}
        what = f"{(p.get('authenticationInfo') or {}).get('principalEmail') or 'unknown'} {p.get('methodName') or ''}"
        counts[what] = counts.get(what, 0) + 1
    top = sorted(counts.items(), key=lambda c: (-c[1], c[0]))[:3]
    return "\n".join(["Changes in the project that day:", *(f"- {what} ({n})" for what, n in top)]) if top else "The audit log shows no change in the project that day."


def settle(k, sheet, c, accepted):
    """Follows up the owner's answer for the most expensive case."""
    if accepted:
        k.sheet_append("Accept for two weeks", sheet, "Accepted", ["project", "service", "until", "reason"], [{
            "project": c["project"], "service": c["service"], "until": shift(c["day"], k.setting("ACCEPT_DAYS", 14)), "reason": f"Accepted in Slack for the cost of {c['day']}"}])
        return
    ticket = k.send("Open cost ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": f"Unexpected cost: {c['service']} in {c['project']}", "description": c["text"]}})
    to = ", ".join(dict.fromkeys([c["email"], k.setting("FINANCE_EMAIL", "finops@example.com")]))
    k.gmail("Email owner and finance", to, f"Unexpected cloud cost: {c['service']} in {c['project']}", f"{c['text']}\n\nThis was not confirmed as expected, so a ticket was opened: {ticket['key']}")


def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    alerts = [{**a, "text": f"{a['text']}\n{activity(k, i, a)}"} for i, a in enumerate(out["alerts"])]
    case = next((a for a in alerts if a["ask"]), None)
    # The live program stops while it waits for an answer and is run again, so it asks before it writes anything.
    accepted = case and k.approval("Ask the owner", case["channel"], f"{case['text']}\n\n{case['team']}: is this expected? Approve to accept it for {k.setting('ACCEPT_DAYS', 14)} days. Decline to open a ticket.")
    if out["status"] == "stale": k.slack("Warn about missing data", k.setting("PLATFORM_CHANNEL", "#platform"), f":warning: {out['message']}")
    for a in alerts:
        if not a["ask"]: k.slack("Post to team", a["channel"], a["text"])
    for c in out["closings"]: k.slack("Post all clear", c["channel"], c["text"])
    if case: settle(k, sheet, case, accepted)
    k.sheet_append("Save high days", sheet, "Alerts", ["day", "project", "service", "kind", "cost", "expected", "excess", "alertedOn"], out["rows"])
    k.sheet_append("Log run", sheet, "Runs", ["ranAt", "status", "summary"], [{"ranAt": data["now"], "status": out["status"], "summary": out["message"]}])


if __name__ == "__main__":
    main(build_input, run, act)
