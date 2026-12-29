"""Product qualified lead alerts from PostHog usage and HubSpot context. See ../README.md."""
import math
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

HUB, AUTH = "https://api.hubapi.com/crm", "bearer:HUBSPOT_ACCESS_TOKEN"
COLUMNS = ["domain", "action", "score", "ownerId", "taskId", "at"]
FIELDS = ["domain", "active7", "prev7", "invites", "integrations", "limits", "pricing", "lastUser", "lastSeen"]
QUERY = ("SELECT splitByChar('@', lower(person.properties.email))[2] AS domain, uniqIf(person_id, timestamp >= now() - INTERVAL 7 DAY) AS active7, "
         "uniqIf(person_id, timestamp < now() - INTERVAL 7 DAY) AS prev7, countIf(event = 'user invited' AND timestamp >= now() - INTERVAL 7 DAY) AS invites, "
         "countIf(event = 'integration connected') AS integrations, countIf(event = 'usage limit reached' AND timestamp >= now() - INTERVAL 7 DAY) AS limits, "
         "countIf(event = '$pageview' AND properties.$pathname LIKE '/pricing%' AND timestamp >= now() - INTERVAL 7 DAY) AS pricing, "
         "argMax(person.properties.email, timestamp) AS last_user, max(timestamp) AS last_seen FROM events "
         "WHERE timestamp >= now() - INTERVAL 14 DAY AND person.properties.email LIKE '%@%' GROUP BY domain ORDER BY active7 DESC, domain LIMIT 100")
DEFAULTS = {"minScore": ("MIN_SCORE", 50), "hotScore": ("HOT_SCORE", 70), "minActive": ("MIN_ACTIVE", 2), "cooldownDays": ("COOLDOWN_DAYS", 14),
            "rescoreJump": ("RESCORE_JUMP", 20), "escalateDays": ("ESCALATE_DAYS", 3), "staleHours": ("STALE_HOURS", 24), "maxPerRep": ("MAX_PER_REP", 5),
            "reps": ("REPS", ["101", "102"]), "successOwner": ("SUCCESS_OWNER", "201"),
            "excluded": ("EXCLUDED_DOMAINS", ["gmail.com", "outlook.com", "yahoo.com", "hotmail.com", "icloud.com", "proton.me", "ourcompany.example.com"])}


def sheet_id(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def stamp(at): return datetime.fromisoformat(at.replace("Z", "+00:00")).timestamp()


# Collect

def hub(k, step, path, body):
    return k.fetch(step, "POST", HUB + path, auth=AUTH, body=body, soft=True).get("results", [])


def build_input(k):
    host = k.setting("POSTHOG_HOST", "https://us.posthog.com")
    reply = k.fetch("Query product usage", "POST", f"{host}/api/projects/{k.setting('POSTHOG_PROJECT', '12345')}/query/", auth="bearer:POSTHOG_API_KEY",
                    body={"name": "pql accounts", "query": {"kind": "HogQLQuery", "query": QUERY}})
    usage = [dict(zip(FIELDS, row)) for row in reply.get("results", [])]

    found = hub(k, "Search companies", "/objects/2026-09/companies/search", {"filterGroups": [{"filters": [{"propertyName": "domain", "operator": "IN", "values": [u["domain"] for u in usage]}]}],
                "properties": ["name", "domain", "lifecyclestage", "hubspot_owner_id", "numberofemployees"], "limit": 200})
    links = hub(k, "Link deals", "/associations/2026-09/companies/deals/batch/read", {"inputs": [{"id": c["id"]} for c in found]})
    deal_ids = [str(t["toObjectId"]) for r in links for t in r["to"]][:100]
    deals = hub(k, "Read deals", "/objects/2026-09/deals/batch/read", {"properties": ["dealname", "hs_is_closed", "hubspot_owner_id"], "inputs": [{"id": i} for i in deal_ids]})
    owners = k.fetch("List owners", "GET", f"{HUB}/owners/2026-09?limit=500", auth=AUTH).get("results", [])
    rows = [r for r in k.sheet_rows("Read alert log", sheet_id(k), "Alerts") if r.get("domain")]
    task_ids = [str(r["taskId"]) for r in rows if r["action"] == "task" and r.get("taskId")][-100:]
    tasks = hub(k, "Check earlier tasks", "/objects/2026-09/tasks/batch/read", {"properties": ["hs_task_status"], "inputs": [{"id": i} for i in task_ids]})

    company_of = {str(t["toObjectId"]): str(r["from"]["id"]) for r in links for t in r["to"]}
    companies = []
    for c in found:
        p = c["properties"]
        companies.append({"id": c["id"], "name": p.get("name") or p.get("domain"), "domain": str(p.get("domain") or "").lower(), "stage": p.get("lifecyclestage") or "",
                          "ownerId": p.get("hubspot_owner_id") or None, "employees": int(p.get("numberofemployees") or 0)})
    return {"now": k.now(), "truncated": len(usage) >= 100, "usage": usage, "companies": companies,
            "deals": [{"id": d["id"], "companyId": company_of.get(d["id"]), "open": d["properties"].get("hs_is_closed") != "true",
                       "ownerId": d["properties"].get("hubspot_owner_id") or None, "name": d["properties"].get("dealname") or d["id"]} for d in deals],
            "owners": [{"id": str(o["id"]), "name": f"{o.get('firstName') or ''} {o.get('lastName') or ''}".strip() or o.get("email"), "active": o.get("archived") is not True} for o in owners],
            "ledger": [{"domain": r["domain"], "action": r["action"], "score": int(r.get("score") or 0), "ownerId": str(r["ownerId"]) if r.get("ownerId") else None,
                        "taskId": str(r["taskId"]) if r.get("taskId") else None, "at": r["at"]} for r in rows],
            "tasks": [{"id": t["id"], "status": t["properties"].get("hs_task_status")} for t in tasks],
            "settings": {key: k.setting(env, value) for key, (env, value) in DEFAULTS.items()}}


# Decide

def growing(u): return u["active7"] >= u["prev7"] * 1.5 and u["active7"] - u["prev7"] >= 2


def score(u, company):
    """Every point is named, so a rep can see why an account was raised."""
    n = u["active7"]
    size = company["employees"] if company else 0
    parts = [(35 if n >= 8 else 25 if n >= 3 else 0, f"{n} people active this week"), (15 if growing(u) else 0, f"up from {u['prev7']} people the week before"),
             (15 if u["invites"] >= 2 else 0, f"{u['invites']} invitations sent"), (15 if u["integrations"] >= 1 else 0, "connected an integration"),
             (20 if u["limits"] >= 1 else 0, "hit a plan limit"), (10 if u["pricing"] >= 2 else 0, f"{u['pricing']} visits to pricing"),
             (10 if 20 <= size <= 2000 else 0, f"{size} employees")]
    return sum(p for p, _ in parts), [why for p, why in parts if p]


class Desk:
    def __init__(self, data):
        self.data, self.cfg, self.now = data, data["settings"], data["now"]
        self.people = {o["id"]: o for o in data["owners"] if o["active"]}
        self.load = {r: sum(1 for x in data["ledger"] if x["action"] == "task" and x["ownerId"] == r and self.age(x["at"]) < 30) for r in self.cfg["reps"]}
        self.given = {}
        self.out = {"tasks": [], "dealNotes": [], "unknown": [], "escalations": [], "deferred": [], "rows": []}

    def age(self, at): return math.floor((stamp(self.now) - stamp(at)) / 86400)

    def company(self, domain):
        same = [c for c in self.data["companies"] if c["domain"] == domain]
        return min(same, key=lambda c: (c["stage"] != "customer", c["ownerId"] not in self.people, int(c["id"])), default=None)

    def quiet(self, domain, points):
        earlier = [r for r in self.data["ledger"] if r["domain"] == domain and r["action"] in ("task", "deal", "unknown")]
        if not earlier: return False
        last = max(earlier, key=lambda r: stamp(r["at"]))
        return self.age(last["at"]) < self.cfg["cooldownDays"] and points - last["score"] < self.cfg["rescoreJump"]

    def pick(self, preferred):
        if preferred in self.people: return preferred
        pool = [r for r in self.cfg["reps"] if r in self.people and self.given.get(r, 0) < self.cfg["maxPerRep"]]
        return min(pool, key=lambda r: self.load[r] + self.given.get(r, 0), default=None)

    def account(self, u, company, points, reasons):
        domain = u["domain"]
        customer = bool(company) and company["stage"] == "customer"
        if self.quiet(domain, points) or (customer and not (u["limits"] >= 1 or growing(u))): return
        why = f"{', '.join(reasons)}. Last active user: {u['lastUser']}."
        row = lambda action, owner: {"domain": domain, "action": action, "score": points, "ownerId": owner, "taskId": None, "at": self.now}
        if not company:
            self.out["unknown"].append({"domain": domain, "score": points, "text": f"Not in the CRM: {domain}, score {points}. {why} Create the company if it fits."})
            self.out["rows"].append(row("unknown", None))
            return
        deal = next((d for d in self.data["deals"] if d["companyId"] == company["id"] and d["open"]), None)
        if deal and not customer:
            owner = self.people.get(deal["ownerId"])
            self.out["dealNotes"].append({"domain": domain, "score": points,
                                          "text": f"{owner['name'] if owner else 'No active owner'}: usage is up on your open deal {deal['name']}. {company['name']}, score {points}. {why}"})
            self.out["rows"].append(row("deal", owner["id"] if owner else None))
            return
        owner = self.pick(self.cfg["successOwner"] if customer else company["ownerId"])
        if not owner or self.given.get(owner, 0) >= self.cfg["maxPerRep"]:
            self.out["deferred"].append(domain)
            return
        self.given[owner] = self.given.get(owner, 0) + 1
        hot = points >= self.cfg["hotScore"]
        due = datetime.fromtimestamp(stamp(self.now), timezone.utc) + timedelta(days=0 if hot else 1)
        self.out["tasks"].append({"domain": domain, "companyId": company["id"], "kind": "expansion" if customer else "new", "ownerId": owner, "ownerName": self.people[owner]["name"],
                                  "score": points, "priority": "HIGH" if hot else "MEDIUM", "dueAt": due.strftime("%Y-%m-%dT%H:%M:%S.") + f"{due.microsecond // 1000:03d}Z",
                                  "subject": f"{'Expansion' if customer else 'Product qualified'}: {company['name']} (score {points})", "body": why})

    def escalate(self):
        ledger = self.data["ledger"]
        status = {t["id"]: t["status"] for t in self.data["tasks"]}
        told = {r["taskId"] for r in ledger if r["action"] == "escalated"}
        for r in ledger:
            task = r["taskId"]
            if r["action"] != "task" or task not in status or status[task] == "COMPLETED" or self.age(r["at"]) < self.cfg["escalateDays"] or task in told: continue
            name = self.people[r["ownerId"]]["name"] if r["ownerId"] in self.people else "no longer active"
            self.out["escalations"].append({"domain": r["domain"], "taskId": task, "ownerId": r["ownerId"], "score": r["score"],
                                            "text": f"Still open after {self.age(r['at'])} days: the follow-up for {r['domain']} (score {r['score']}), owner {name}."})


def run(data):
    cfg = data["settings"]
    d = Desk(data)
    newest = max((stamp(u["lastSeen"]) for u in data["usage"]), default=0)
    if not data["usage"] or (stamp(data["now"]) - newest) / 3600 > cfg["staleHours"]:
        return {"status": "stale", **d.out, "message": f"No product usage newer than {cfg['staleHours']} hours. Check event tracking before trusting a quiet day."}
    scored = []
    for u in data["usage"]:
        if u["domain"] in cfg["excluded"] or u["active7"] < cfg["minActive"]: continue
        company = d.company(u["domain"])
        points, reasons = score(u, company)
        if points >= cfg["minScore"]: scored.append((u, company, points, reasons))
    for account in sorted(scored, key=lambda a: (-a[2], a[0]["domain"])): d.account(*account)
    d.escalate()
    out = d.out
    message = [f"Product qualified accounts: {len(out['tasks'])} task(s), {len(out['dealNotes'])} on open deals, {len(out['unknown'])} not in the CRM, {len(out['escalations'])} overdue."]
    if data["truncated"]: message.append("The usage query hit its row limit, so quieter accounts were not scored.")
    if out["deferred"]: message.append(f"Waiting for a free rep: {', '.join(out['deferred'])}.")
    return {"status": "ok", **out, "message": "\n".join(message)}


# Act

def act(k, data, out):
    sales, lead, sheet = k.setting("SALES_CHANNEL", "#pql"), k.setting("LEAD_CHANNEL", "#sales-leads"), sheet_id(k)
    if out["status"] != "ok": return k.slack("Report broken tracking", lead, f":warning: {out['message']}")
    k.slack("Post summary", sales, out["message"])
    made = []
    for i, t in enumerate(out["tasks"]):
        reply = k.send("Create follow-up task", "POST", f"{HUB}/objects/2026-09/tasks", auth=AUTH, body={
            "properties": {"hs_timestamp": t["dueAt"], "hs_task_subject": t["subject"], "hs_task_body": t["body"], "hubspot_owner_id": t["ownerId"],
                           "hs_task_status": "NOT_STARTED", "hs_task_priority": t["priority"]},
            "associations": [{"to": {"id": t["companyId"]}, "types": [{"associationCategory": "HUBSPOT_DEFINED", "associationTypeId": 192}]}]})
        task_id = str((reply[i] if isinstance(reply, list) else reply)["id"])
        made.append({"domain": t["domain"], "action": "task", "score": t["score"], "ownerId": t["ownerId"], "taskId": task_id, "at": data["now"]})
        k.sheet_append("Log tasks", sheet, "Alerts", COLUMNS, made[-1:])
    for note in out["dealNotes"]: k.slack("Tell the deal owner", sales, note["text"])
    for note in out["unknown"]: k.slack("Flag missing company", sales, note["text"])
    k.sheet_append("Log notes", sheet, "Alerts", COLUMNS, out["rows"])
    for e in out["escalations"]: k.slack("Tell the sales lead", lead, e["text"])
    return k.sheet_append("Log escalations", sheet, "Alerts", COLUMNS, [
        {"domain": e["domain"], "action": "escalated", "score": e["score"], "ownerId": e["ownerId"], "taskId": e["taskId"], "at": data["now"]} for e in out["escalations"]])


if __name__ == "__main__":
    main(build_input, run, act)
