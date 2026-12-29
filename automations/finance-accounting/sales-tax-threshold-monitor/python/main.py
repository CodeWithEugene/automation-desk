"""Watch sales by state against each state's economic nexus threshold. See ../README.md."""
import json
import math
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

STATUS_COLUMNS = ["runAt", "state", "status", "window", "sales", "orders", "percent"]
RUN_COLUMNS = ["runAt", "result"]
QUERY = "query($q: String!) { shopifyqlQuery(query: $q) { tableData { columns { name } rows } parseErrors } }"
RANK = {"ok": 0, "projected": 1, "near": 2, "crossed": 3}


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def channel(k): return k.setting("SLACK_CHANNEL", "#finance")


def number(v):
    try: n = float(v)
    except (TypeError, ValueError): return 0
    return 0 if math.isnan(n) else int(n) if n == int(n) else n


def yes(v): return v is True or str(v).lower() == "true"


# Collect

def build_input(k):
    now, book = k.now(), sheet(k)
    since = f"{int(now[:4]) - 1}-01-01"
    until = (date(int(now[:4]), int(now[5:7]), 1) - timedelta(days=1)).isoformat()
    rows = lambda step, tab: [r for r in k.sheet_rows(step, book, tab) if r.get("state")]
    rule_rows, registrations = rows("Read state rules", "Rules"), rows("Read registrations", "Registrations")
    other, latest_rows = rows("Read other channels", "Other sales"), rows("Read last status", "Status")
    ql = ("FROM sales SHOW gross_sales, net_sales, taxes, orders WHERE shipping_country = 'United States' "
          f"GROUP BY month, shipping_region SINCE {since} UNTIL {until} ORDER BY month LIMIT 5000")
    url = f"https://{k.setting('SHOPIFY_SHOP', 'example-shop')}.myshopify.com/admin/api/2026-10/graphql.json"
    answer = k.fetch("Query Shopify sales", "POST", url, body={"query": QUERY, "variables": {"q": ql}}, auth="header:X-Shopify-Access-Token:SHOPIFY_TOKEN")
    report = (answer.get("data") or {}).get("shopifyqlQuery") or {}
    errors = report.get("parseErrors")
    if errors is None or errors:
        said = json.dumps(errors if errors is not None else answer.get("errors", "nothing"), separators=(",", ":"), ensure_ascii=False)
        k.slack("Report broken query", channel(k), f":warning: The sales tax check did not run. Shopify answered: {said}")
        k.sheet_append("Log failed run", book, "Runs", RUN_COLUMNS, [{"runAt": now, "result": "query failed"}])
        k.stop("query failed")

    rules = [{"state": r["state"], "salesThreshold": number(r.get("salesThreshold")), "salesOp": r.get("salesOp"), "txnThreshold": number(r.get("txnThreshold")),
              "join": r.get("join"), "window": r.get("window"), "basis": r.get("basis"), "marketplaceCounts": yes(r.get("marketplaceCounts")), "checkedOn": r.get("checkedOn") or None} for r in rule_rows]
    sales = [{"state": r["shipping_region"], "month": r["month"][:7], "gross": number(r.get("gross_sales")), "net": number(r.get("net_sales")),
              "taxes": number(r.get("taxes")), "orders": number(r.get("orders")), "channel": "shopify"} for r in report["tableData"]["rows"] if r.get("shipping_region")]
    sales += [{"state": r["state"], "month": str(r["month"])[:7], "gross": number(r.get("sales")), "net": number(r.get("sales")), "taxes": 0, "orders": number(r.get("orders")),
               "channel": "marketplace" if yes(r.get("marketplace")) else "other"} for r in other]
    latest = {r["state"]: r["status"] for r in latest_rows}
    return {"now": now, "rules": rules, "registrations": [r["state"] for r in registrations], "sales": sales,
            "memory": [{"state": s, "status": v} for s, v in latest.items()],
            "settings": {"nearRatio": k.setting("NEAR_RATIO", 0.8), "minMonthsToProject": k.setting("MIN_MONTHS_TO_PROJECT", 3), "staleRuleDays": k.setting("STALE_RULE_DAYS", 180)}}


# Decide

def month_no(m): return int(m[:4]) * 12 + int(m[5:7]) - 1


def windows(kind, now_month):
    """(label, first month, last month, is this year) for each period a rule looks at, ending with the last complete month."""
    done, year = now_month - 1, now_month // 12
    last_year = (str(year - 1), (year - 1) * 12, (year - 1) * 12 + 11, False)
    if kind == "previous_year": return [last_year]
    if kind == "current_or_previous_year": return [(str(year), year * 12, done, True), last_year] if done >= year * 12 else [last_year]
    if kind == "rolling_12": return [("last 12 months", done - 11, done, False)]
    if kind == "ny_quarters":
        end = done
        while end % 12 not in (1, 4, 7, 10): end -= 1  # New York sales tax quarters end in February, May, August and November
        return [("last four sales tax quarters", end - 11, end, False)]
    return None


def judge(rule, rows, spans, settings):
    best, projected = None, False
    for label, first, last, current in spans:
        inside = [s for s in rows if first <= month_no(s["month"]) <= last]
        amount = rnd(sum(s["net" if rule["basis"] == "net" else "gross"] for s in inside), 2)
        orders = sum(s["orders"] for s in inside)
        limit, txns = rule["salesThreshold"], rule["txnThreshold"]
        sales_met = amount > limit if rule["salesOp"] == "over" else amount >= limit
        txn_met = txns > 0 and orders >= txns
        both = rule["join"] == "and" and txns > 0
        crossed = sales_met and txn_met if both else sales_met or txn_met
        ratios = [amount / limit] + ([orders / txns] if txns > 0 else [])
        found = {"window": label, "sales": amount, "orders": orders, "crossed": crossed, "ratio": min(ratios) if both else max(ratios)}
        if not best or (found["crossed"] and not best["crossed"]) or (found["crossed"] == best["crossed"] and found["ratio"] > best["ratio"]): best = found
        months = last - first + 1
        if current and not both and months >= settings["minMonthsToProject"] and amount * 12 / months > limit: projected = True
    return best, projected


def run(data):
    now, rules, sales, cfg = data["now"], data["rules"], data["sales"], data["settings"]
    now_month = month_no(now)
    registered, before = set(data["registrations"]), {m["state"]: m["status"] for m in data["memory"]}
    today = date.fromisoformat(now[:10])
    states, alerts, stale, invalid = [], [], [], []
    for rule in rules:
        state = rule["state"]
        if not rule["checkedOn"] or (today - date.fromisoformat(rule["checkedOn"])).days > cfg["staleRuleDays"]: stale.append(state)
        spans = windows(rule["window"], now_month)
        if not spans or not rule["salesThreshold"] > 0:
            invalid.append(state)
            continue
        rows = [s for s in sales if s["state"] == state and (s["channel"] != "marketplace" or rule["marketplaceCounts"])]
        best, projected = judge(rule, rows, spans, cfg)
        status = "registered" if state in registered else "crossed" if best["crossed"] else "near" if best["ratio"] >= cfg["nearRatio"] else "projected" if projected else "ok"
        percent = math.floor(best["ratio"] * 100)
        states.append({"state": state, "status": status, "window": best["window"], "sales": best["sales"], "orders": best["orders"], "percent": percent})

        collected = rnd(sum(s["taxes"] for s in sales if s["state"] == state and s["channel"] == "shopify" and month_no(s["month"]) == now_month - 1), 2)
        if status != "registered" and collected > 0:
            alerts.append({"kind": "collecting", "route": 0, "state": state, "text": f"{state}: {num(collected)} tax was charged last month, but no registration is recorded"})
        if status != "registered" and RANK[status] > RANK.get(before.get(state), 0):
            figures = f"{num(best['sales'])} sales and {num(best['orders'])} orders in {best['window']}"
            if status == "crossed": alerts.append({"kind": "crossed", "route": 1, "state": state, "text": f"{state}: threshold crossed with {figures}. Ask your accountant about registering"})
            else: alerts.append({"kind": status, "route": 2, "state": state, "text": f"{state}: {percent}% of the threshold with {figures}" if status == "near" else f"{state}: on course to cross the threshold this year ({figures})"})
    alerts.sort(key=lambda a: a["route"])
    known = {r["state"] for r in rules}
    unmapped = sorted({s["state"] for s in sales if s["state"] not in known})

    owing = [s["state"] for s in states if s["status"] == "crossed"]
    lines = [f"Sales tax thresholds as of {now[:10]} (complete months only)", "",
             *[f"{s['state']}: {s['status']}, {s['percent']}% ({num(s['sales'])} sales, {num(s['orders'])} orders, {s['window']})" for s in states]]
    if owing: lines += ["", f"Crossed and not registered: {', '.join(owing)}"]
    if unmapped: lines += ["", f"Sales with no rule row: {', '.join(unmapped)}"]
    if invalid: lines += ["", f"Rule rows that could not be read: {', '.join(invalid)}"]
    if not rules: lines += ["", "The rules table is empty, so nothing was checked."]
    return {"states": states, "alerts": alerts, "stale": stale, "invalid": invalid, "unmapped": unmapped, "digest": "\n".join(lines)}


# Act

def ticket(k, step, summary, text):
    k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": text}})


def act(k, data, out):
    now = data["now"]
    for a in out["alerts"]:
        if a["route"] == 0:
            k.slack("Warn about tax collected", channel(k), f":rotating_light: {a['text']}")
            ticket(k, "Ticket the collected tax", f"Sales tax charged without registration: {a['state']}", a["text"])
        elif a["route"] == 1:
            ticket(k, "Ticket the registration", f"Review sales tax registration: {a['state']}", a["text"])
            k.gmail("Ask the accountant", k.setting("ACCOUNTANT_EMAIL", "accountant@example.com"), f"Sales tax threshold crossed: {a['state']}",
                    f"{a['text']}.\n\nPlease confirm whether and from what date we must register and collect.")
        else: k.slack("Heads-up in Slack", channel(k), a["text"])
    k.sheet_append("Save status", sheet(k), "Status", STATUS_COLUMNS, [{"runAt": now, **s} for s in out["states"]])
    k.gmail("Email the monthly table", k.setting("FINANCE_EMAIL", "finance@example.com"), f"Sales tax thresholds, {now[:10]}", out["digest"])
    if out["stale"]:
        k.slack("Ask to recheck rules", channel(k), f"Please recheck the sales tax rules for {', '.join(out['stale'])}: they were last verified more than {data['settings']['staleRuleDays']} days ago, or never.")
    k.sheet_append("Log run", sheet(k), "Runs", RUN_COLUMNS, [{"runAt": now, "result": f"{len(out['alerts'])} alert(s), {len(out['states'])} state(s)"}])


if __name__ == "__main__":
    main(build_input, run, act)
