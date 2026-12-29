"""Warn account owners before each renewal decision date and flag the accounts at risk. See ../README.md."""
import json
import sys
from datetime import date, datetime, timezone
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

HUBSPOT, AUTH = "https://api.hubapi.com/crm", "bearer:HUBSPOT_ACCESS_TOKEN"
EPOCH = date(1970, 1, 1).toordinal()
RULES = {"milestones": [90, 60, 30, 14, 7], "earlyMilestones": [180, 120], "defaultNoticeDays": 60, "highRisk": 5, "mediumRisk": 2, "usageDropPct": 30, "lowSeatPct": 50, "overdueDays": 30,
         "renewedWithinDays": 180, "repeatDays": 7, "sponsorDays": 60, "summaryWeekday": 1, "currency": "USD"}
USAGE_SQL = """SELECT company_id AS "companyId",
  count(DISTINCT user_id) FILTER (WHERE occurred_at >= $2::timestamptz - interval '28 days')::int AS "now",
  count(DISTINCT user_id) FILTER (WHERE occurred_at < $2::timestamptz - interval '28 days' AND occurred_at >= $2::timestamptz - interval '56 days')::int AS "before"
FROM product_events
WHERE company_id IN (SELECT jsonb_array_elements_text($1::jsonb)) AND occurred_at >= $2::timestamptz - interval '400 days' AND occurred_at < $2::timestamptz
GROUP BY company_id"""
HISTORY_SQL = """SELECT company_id AS "companyId", to_char(end_date, 'YYYY-MM-DD') AS "endDate", milestone, level, to_char(alerted_on, 'YYYY-MM-DD') AS "alertedOn", sponsor
FROM renewal_alerts WHERE company_id IN (SELECT jsonb_array_elements_text($1::jsonb))"""
SAVE_SQL = """INSERT INTO renewal_alerts (company_id, end_date, milestone, level, alerted_on)
SELECT "companyId", "endDate", milestone, level, "alertedOn" FROM jsonb_to_recordset($1::jsonb) AS r("companyId" text, "endDate" date, milestone int, level text, "alertedOn" date)
ON CONFLICT (company_id, end_date) DO UPDATE SET milestone = EXCLUDED.milestone, level = EXCLUDED.level, alerted_on = EXCLUDED.alerted_on
RETURNING company_id"""
SPONSOR_SQL = """UPDATE renewal_alerts AS a SET sponsor = $2
FROM jsonb_to_recordset($1::jsonb) AS r("companyId" text, "endDate" date)
WHERE a.company_id = r."companyId" AND a.end_date = r."endDate" RETURNING a.company_id"""


def day_of(d): return date.fromisoformat(d[:10]).toordinal() - EPOCH
def date_of(n): return date.fromordinal(n + EPOCH).isoformat()
def safe(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def count(n, word): return f"{n} {word}{'' if n == 1 else 's'}"


# Collect

def number(v):
    try: return float(v)
    except (TypeError, ValueError): return None


def build_input(k):
    now, pipeline = k.now(), k.setting("RENEWAL_PIPELINE", "renewals")
    today = day_of(now)
    search = lambda step, kind, body, item=None: k.fetch(step, "POST", f"{HUBSPOT}/objects/2026-09/{kind}/search", body=body, auth=AUTH, item=item)
    page = search("Find contracts", "companies", {
        "filterGroups": [{"filters": [{"propertyName": "contract_end_date", "operator": "BETWEEN", "value": str((today - 60) * 86_400_000), "highValue": str((today + k.setting("HORIZON_DAYS", 270)) * 86_400_000)}]}],
        "sorts": [{"propertyName": "contract_end_date", "direction": "ASCENDING"}],
        "properties": ["name", "hubspot_owner_id", "contract_end_date", "notice_days", "auto_renews", "contract_value", "contract_seats", "stripe_customer_id"], "limit": 200})
    if (page.get("paging") or {}).get("next"): raise SystemExit("More than 200 contracts in the window: shorten HORIZON_DAYS or add paging")
    found = page["results"]
    ids = json.dumps([c["id"] for c in found])
    usage = {u["companyId"]: u for u in k.sql_rows("Read product usage", USAGE_SQL, [ids, now])}
    history = {(h["companyId"], h["endDate"]): h for h in k.sql_rows("Read alert history", HISTORY_SQL, [ids])}
    owners = k.fetch("List owners", "GET", f"{HUBSPOT}/owners/2026-09?limit=500", auth=AUTH)["results"]

    accounts, billed = [], 0
    for i, c in enumerate(found):
        p, company = c["properties"], {"propertyName": "associations.company", "operator": "EQ", "value": c["id"]}
        tickets = search("Find open tickets", "tickets", {"filterGroups": [{"filters": [company, {"propertyName": "closed_date", "operator": "NOT_HAS_PROPERTY"}]}], "properties": ["hs_ticket_priority", "createdate"], "limit": 100}, i)["results"]
        deals = search("Find renewal deals", "deals", {"filterGroups": [{"filters": [company, {"propertyName": "pipeline", "operator": "EQ", "value": pipeline}]}], "properties": ["closedate", "hs_is_closed_won", "hs_is_closed_lost"], "limit": 100}, i)["results"]
        bills = []
        if p.get("stripe_customer_id"):  # without a customer ID Stripe would list everybody
            bills = k.fetch("Fetch open invoices", "GET", f"https://api.stripe.com/v1/invoices?customer={quote(p['stripe_customer_id'], safe='')}&status=open&limit=100", auth="bearer:STRIPE_API_KEY", item=billed)["data"]
            billed += 1
        end = p["contract_end_date"][:10]
        seen, last, deals = usage.get(c["id"]), history.get((c["id"], end)), [d["properties"] for d in deals]
        # Stripe leaves due_date empty when it charges a card automatically.
        since = lambda v: datetime.fromtimestamp(v["due_date"] if v.get("due_date") is not None else v["created"], timezone.utc).date().isoformat()
        accounts.append({
            "id": c["id"], "name": p.get("name") or f"Company {c['id']}", "ownerId": p.get("hubspot_owner_id") or None, "endDate": end, "noticeDays": number(p.get("notice_days")), "autoRenews": p.get("auto_renews") == "true",
            "value": number(p.get("contract_value")), "seats": number(p.get("contract_seats")), "usage": seen and {"now": seen["now"], "before": seen["before"]},
            "tickets": [{"priority": t["properties"].get("hs_ticket_priority") or "NONE", "createdOn": t["properties"]["createdate"][:10]} for t in tickets],
            "unpaidSince": sorted(map(since, bills)),
            "renewal": {"open": any(d.get("hs_is_closed_won") != "true" and d.get("hs_is_closed_lost") != "true" for d in deals), "wonOn": max((d["closedate"][:10] for d in deals if d.get("hs_is_closed_won") == "true"), default=None)},
            "last": last and {key: last.get(key) for key in ("milestone", "level", "alertedOn", "sponsor")}})
    named = lambda o: " ".join(filter(None, (o.get("firstName"), o.get("lastName")))) or o["email"]
    return {"now": now, "owners": [{"id": o["id"], "name": named(o)} for o in owners], "accounts": accounts, "rules": k.setting("RULES", RULES)}


# Decide

def judge(a, today, rules):
    """Evidence that the customer may leave. Every point carries its reason."""
    found, usage = [], a["usage"]
    if not usage: found.append((1, "no usage data"))
    elif usage["now"] == 0: found.append((4, "nobody used the product in 28 days"))
    else:
        change = rnd((usage["now"] / usage["before"] - 1) * 100) if usage["before"] > 0 else 0
        if change <= -rules["usageDropPct"]: found.append((3, f"active users down {-change}% ({usage['before']} to {usage['now']})"))
        elif change <= -rules["usageDropPct"] / 2: found.append((1, f"active users down {-change}%"))
        if a["seats"] and a["seats"] > 0 and usage["now"] / a["seats"] * 100 < rules["lowSeatPct"]: found.append((2, f"{usage['now']} of {num(a['seats'])} seats used"))
    urgent = sum(t["priority"] in ("HIGH", "URGENT") for t in a["tickets"])
    old = sum(today - day_of(t["createdOn"]) > 14 for t in a["tickets"])
    if urgent: found.append((2, f"{count(urgent, 'urgent ticket')} open"))
    if old: found.append((1, f"{count(old, 'ticket')} open for over 14 days"))
    late = today - day_of(a["unpaidSince"][0]) if a["unpaidSince"] else 0
    if late > 0: found.append((2 if late > rules["overdueDays"] else 1, f"invoice {count(late, 'day')} overdue"))
    points = sum(p for p, _ in found)
    return {"points": points, "level": "high" if points >= rules["highRisk"] else "medium" if points >= rules["mediumRisk"] else "low", "reasons": [r for _, r in found]}


def place(a, today, level, rules):
    """The date that matters is the last day on which the customer can still leave or must sign."""
    end = day_of(a["endDate"])
    notice = rules["defaultNoticeDays"] if a["noticeDays"] is None else int(a["noticeDays"])
    decision = end - notice if a["autoRenews"] else end
    left, won = decision - today, a["renewal"]["wonOn"]
    if won and day_of(won) >= end - rules["renewedWithinDays"]: stage, milestone = "renewed", -1
    elif left < 0: stage, milestone = "rolled" if a["autoRenews"] else "lapsed", 0
    else: stage, milestone = "open", min((m for m in rules["milestones"] + (rules["earlyMilestones"] if level == "high" else []) if left <= m), default=None)
    return {"decisionDate": date_of(decision), "daysLeft": left, "stage": stage, "milestone": milestone}


def action(r, today, rules):
    last, stage = r["last"], r["stage"]
    if r["milestone"] is None: return "none"
    if not last or r["milestone"] < last["milestone"]: return "milestone" if stage == "open" else stage
    if stage == "open" and r["level"] == "high" and last["level"] != "high": return "risk rose"
    if stage == "lapsed" and today - day_of(last["alertedOn"]) >= rules["repeatDays"]: return "lapsed"
    return "none"


def describe(r, rules):
    guess = f" Notice period is missing, so {rules['defaultNoticeDays']} days is assumed." if r["autoRenews"] and r["noticeDays"] is None else ""
    why = f"Risk {r['level']}: {'; '.join(r['reasons'])}." if r["reasons"] else "No risk signs."
    if r["stage"] == "renewed": return f"renewal was won on {r['renewal']['wonOn']}, but the contract still ends {r['endDate']}. Please enter the new end date."
    if r["stage"] == "rolled": return f"notice deadline {r['decisionDate']} has passed, so the contract rolls over after {r['endDate']}. Please confirm and enter the new end date.{guess}"
    if r["stage"] == "lapsed": return f"contract ended {count(-r['daysLeft'], 'day')} ago ({r['endDate']}) with no renewal won. {why}"
    left = count(r["daysLeft"], "day")
    when = f"{left} until the notice deadline {r['decisionDate']} (contract ends {r['endDate']})" if r["autoRenews"] else f"{left} until the contract ends on {r['endDate']}"
    return f"{when}. {why}{' The risk is new since the last alert.' if r['action'] == 'risk rose' else ''}{guess}"


SUBJECTS = {"milestone": "Prepare renewal", "risk rose": "Renewal at risk", "lapsed": "Contract has lapsed", "rolled": "Confirm rollover", "renewed": "Update contract end date"}


def run(data):
    rules, today = data["rules"], day_of(data["now"])
    names = {o["id"]: o["name"] for o in data["owners"]}
    workday = lambda n: n + {6: 2, 0: 1}.get((n + 4) % 7, 0)  # 1970-01-01 was a Thursday, and 0 is Sunday
    due_at = lambda n: f"{date_of(workday(n))}T09:00:00.000Z"
    money = lambda v: "value unknown" if v is None else f"{rules['currency']} {rnd(v)}"
    total = lambda rows: money(sum(r["value"] or 0 for r in rows))

    rows = []
    for a in data["accounts"]:
        r = {**a, **judge(a, today, rules)}
        r |= place(a, today, r["level"], rules)
        r["ownerId"] = a["ownerId"] if a["ownerId"] in names else None
        r["action"] = action(r, today, rules)
        rows.append(r)
    rows.sort(key=lambda r: (r["daysLeft"], r["id"]))
    line = lambda r: describe(r, rules)
    bullet = lambda r: f"• *{safe(r['name'])}* ({money(r['value'])}): {line(r)}"

    due = [r for r in rows if r["action"] != "none"]
    messages = []
    for owner in sorted({r["ownerId"] for r in due}, key=lambda i: (i is None, i or "")):
        mine = [r for r in due if r["ownerId"] == owner]
        head = f"*No active owner*: {count(len(mine), 'contract')} to assign" if owner is None else f"*{safe(names[owner])}*: {count(len(mine), 'contract')} to act on"
        messages.append({"ownerId": owner, "orphan": owner is None, "text": "\n".join([head, *map(bullet, mine)])})

    asked = [r for r in rows if r["stage"] == "open" and r["level"] == "high" and r["daysLeft"] <= rules["sponsorDays"] and (r["last"] or {}).get("sponsor") not in ("approved", "declined")]
    near = [r for r in rows if r["stage"] == "open" and r["daysLeft"] <= 90]
    lapsed = [r for r in rows if r["stage"] == "lapsed"]
    at = lambda level: [r for r in near if r["level"] == level]
    summary = None
    if (today + 4) % 7 == rules["summaryWeekday"]:
        summary = "\n".join(f"{head}: {len(group)} worth {total(group)}" for head, group in (
            ("*Renewals decided in the next 90 days*", near), ("High risk", at("high")), ("Medium risk", at("medium")), ("Lapsed without a renewal", lapsed)))
    soon = lambda r, days: r["stage"] == "open" and r["daysLeft"] <= days
    return {
        "accounts": [{key: r[key] for key in ("id", "name", "stage", "level", "points", "reasons", "decisionDate", "daysLeft", "milestone", "action")} for r in rows],
        "newDeals": [{"companyId": r["id"], "name": f"{r['name']} renewal {r['endDate']}", "amount": r["value"], "closeDate": date_of(today) if r["stage"] == "lapsed" else r["decisionDate"], "ownerId": r["ownerId"]}
                     for r in due if r["stage"] in ("open", "lapsed") and not r["renewal"]["open"]],
        "tasks": [{"companyId": r["id"], "ownerId": r["ownerId"], "subject": f"{SUBJECTS[r['action']]}: {r['name']}", "body": line(r),
                   "priority": "HIGH" if r["level"] == "high" or r["stage"] == "lapsed" or soon(r, 14) else "MEDIUM", "dueAt": due_at(today if soon(r, 7) else today + 2)} for r in due],
        "messages": messages,
        "saves": [{"companyId": r["id"], "endDate": r["endDate"], "milestone": r["milestone"], "level": r["level"], "alertedOn": date_of(today)} for r in due],
        "sponsor": {
            "text": "\n".join([f"{count(len(asked), 'high-risk renewal')} worth {total(asked)} must be decided within {rules['sponsorDays']} days. Assign the executive sponsor?", *map(bullet, asked)]) if asked else "",
            "accounts": [{"companyId": r["id"], "endDate": r["endDate"], "subject": f"Sponsor call: {r['name']}", "body": line(r), "priority": "HIGH", "dueAt": due_at(today + 2)} for r in asked]},
        "summary": summary}


# Act

def act(k, _data, out):
    channel, managers = k.setting("CHANNEL", "#renewals"), k.setting("MANAGER_CHANNEL", "#cs-leadership")

    def create(step, kind, props, company, owner, link):
        if owner: props["hubspot_owner_id"] = owner
        k.send(step, "POST", f"{HUBSPOT}/objects/2026-09/{kind}", {"properties": props, "associations": [{"to": {"id": company}, "types": [{"associationCategory": "HUBSPOT_DEFINED", "associationTypeId": link}]}]}, auth=AUTH)

    def task(step, t, owner):
        create(step, "tasks", {"hs_timestamp": t["dueAt"], "hs_task_subject": t["subject"], "hs_task_body": t["body"], "hs_task_priority": t["priority"], "hs_task_status": "NOT_STARTED"}, t["companyId"], owner, 192)

    for d in out["newDeals"]:
        props = {"dealname": d["name"], "pipeline": k.setting("RENEWAL_PIPELINE", "renewals"), "dealstage": k.setting("RENEWAL_STAGE", "renewal_open"), "closedate": d["closeDate"]}
        if d["amount"] is not None: props["amount"] = d["amount"]
        create("Create renewal deal", "deals", props, d["companyId"], d["ownerId"], 341)
    for t in out["tasks"]: task("Create owner task", t, t["ownerId"])
    for m in out["messages"]: k.slack("Tell account owners", managers if m["orphan"] else channel, m["text"])
    k.sql_write("Save alert history", SAVE_SQL, [json.dumps(out["saves"], separators=(",", ":"))])  # after the messages, so a crash repeats rather than loses
    if out["summary"]: k.slack("Post weekly summary", managers, out["summary"])

    asked = out["sponsor"]["accounts"]
    if not asked: return
    agreed = k.approval("Ask for a sponsor", managers, out["sponsor"]["text"])
    if agreed:
        for t in asked: task("Create sponsor task", t, k.setting("SPONSOR_OWNER_ID", "900"))
    k.sql_write("Record sponsor decision", SPONSOR_SQL, [json.dumps([{"companyId": t["companyId"], "endDate": t["endDate"]} for t in asked], separators=(",", ":")), "approved" if agreed else "declined"])


if __name__ == "__main__":
    main(build_input, run, act)
