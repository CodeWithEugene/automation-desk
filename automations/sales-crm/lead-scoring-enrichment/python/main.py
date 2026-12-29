"""Score leads on fit and interest, and hand the ready ones to sales. See ../README.md."""
import math
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

DAY = 86400000
HUBSPOT, AUTH = "https://api.hubapi.com/crm/v3/objects", "bearer:HUBSPOT_TOKEN"
COMPANY_COLUMNS = ["domain", "checkedAt", "status", "employees", "industry", "country"]
HISTORY_COLUMNS = ["loggedAt", "contactId", "email", "outcome"]
PROPERTIES = ["email", "firstname", "lastname", "company", "jobtitle", "country", "hubspot_owner_id", "hs_email_optout", "hs_email_hard_bounce_reason_enum", "lead_tier", "engagements_last_meeting_booked",
              "hs_sales_email_last_replied", "recent_conversion_date", "recent_conversion_event_name", "hs_analytics_last_visit_timestamp", "hs_email_last_click_date"]
FREE = ["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "icloud.com", "proton.me"]
ALIASES = {"ke": "kenya", "ug": "uganda", "tz": "tanzania", "uk": "united kingdom", "gb": "united kingdom", "us": "united states", "usa": "united states"}
SCORING = {"portalId": "123456", "minEmployees": 50, "maxEmployees": 1000, "targetIndustries": ["computer software", "financial services", "logistics and supply chain"],
           "targetCountries": ["kenya", "uganda", "tanzania"], "excludedDomains": ["competitor.example", "ourcompany.example"], "hotForms": ["demo", "pricing", "contact sales"],
           "minCoverage": 50, "halfLifeDays": 30, "fitLine": 70, "interestLine": 50, "hysteresis": 10, "repeatDays": 30, "maxHandoffs": 5}
JUNIOR = {"assistant", "intern", "student", "trainee"}
DECIDER = {"ceo", "cto", "cfo", "coo", "cio", "chief", "founder", "cofounder", "owner", "president", "director", "head", "vp"}
INFLUENCER = {"manager", "lead", "principal"}

ms = lambda iso: round(datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp() * 1000)
slack_safe = lambda s: s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
text = lambda v: str(v if v is not None else "").strip()


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def read_lead(contact, free, aliases):
    p = contact["properties"]
    email = text(p.get("email")).lower()
    domain, country = email.split("@")[-1], text(p.get("country")).lower()
    return {
        "id": contact["id"], "email": email, "domain": domain, "freeMail": domain in free, "name": " ".join(filter(None, (text(p.get("firstname")), text(p.get("lastname"))))) or email,
        "company": text(p.get("company")), "jobTitle": text(p.get("jobtitle")) or None, "country": aliases.get(country, country) or None, "ownerId": p.get("hubspot_owner_id") or None,
        "optedOut": p.get("hs_email_optout") == "true", "bounced": bool(p.get("hs_email_hard_bounce_reason_enum")), "previousTier": p.get("lead_tier") or None,
        "meetingAt": p.get("engagements_last_meeting_booked") or None, "repliedAt": p.get("hs_sales_email_last_replied") or None, "formAt": p.get("recent_conversion_date") or None,
        "formName": p.get("recent_conversion_event_name") or None, "visitedAt": p.get("hs_analytics_last_visit_timestamp") or None, "clickedAt": p.get("hs_email_last_click_date") or None}


def enrich(k, i, domain):
    try:
        return k.fetch("Enrich company", "GET", "https://api.peopledatalabs.com/v5/company/enrich", query={"website": domain, "min_likelihood": k.setting("MIN_LIKELIHOOD", 6)}, auth="header:X-Api-Key:PDL_API_KEY", item=i)
    except RuntimeError as e:  # 404 means no match; other codes are reported to operations
        code = re.search(r"returned (\d+)", str(e))
        return {"status": int(code[1]) if code else 0}


def look_up(k, now, domains, budget):
    """A free DNS check first, then the paid lookup for companies that can receive mail."""
    blank = {"employees": None, "industry": None, "country": None}
    dead, alive, facts, failures = [], [], [], []
    for i, domain in enumerate(domains):
        r = k.fetch("Check mail server", "GET", "https://dns.google/resolve", query={"name": domain, "type": "MX"}, item=i)
        answers = r.get("Answer") or []
        # Status 3 means the domain does not exist. A single "0 ." answer means it refuses email (RFC 7505).
        (dead if r.get("Status") == 3 or (len(answers) == 1 and answers[0]["data"] == "0 .") else alive).append(domain)
    facts += [{"domain": d, "checkedAt": now, "status": "no mail", **blank} for d in dead]
    for i, domain in enumerate(alive[:budget]):
        a = enrich(k, i, domain)
        if a.get("status") == 200:
            facts.append({"domain": domain, "checkedAt": now, "status": "found", "employees": a.get("employee_count"), "industry": a.get("industry"), "country": (a.get("location") or {}).get("country")})
        elif a.get("status") == 404: facts.append({"domain": domain, "checkedAt": now, "status": "not found", **blank})
        else: failures.append({"domain": domain, "status": a.get("status") or 0})
    k.sheet_append("Save company facts", sheet(k), "Companies", COMPANY_COLUMNS, facts)
    return facts, failures


def build_input(k):
    now, scoring = k.now(), k.setting("SCORING", SCORING)
    known = [r for r in k.sheet_rows("Read company facts", sheet(k), "Companies") if r.get("domain")]
    history = [{"contactId": str(r["contactId"]), "outcome": r["outcome"], "loggedAt": r["loggedAt"]} for r in k.sheet_rows("Read history", sheet(k), "History") if r.get("contactId")]
    before = str(ms(now) - k.setting("RESCORE_HOURS", 24) * 3600000)
    found = []
    for step, rule, sort in (("Find new leads", {"propertyName": "lead_scored_at", "operator": "NOT_HAS_PROPERTY"}, {"propertyName": "createdate", "direction": "DESCENDING"}),
                             ("Find leads to rescore", {"propertyName": "lead_scored_at", "operator": "LT", "value": before}, {"propertyName": "lead_scored_at", "direction": "ASCENDING"})):
        stage = {"propertyName": "lifecyclestage", "operator": "IN", "values": ["lead", "marketingqualifiedlead"]}
        found += k.fetch(step, "POST", f"{HUBSPOT}/contacts/search", auth=AUTH, body={"filterGroups": [{"filters": [stage, rule]}], "sorts": [sort], "properties": PROPERTIES, "limit": k.setting("BATCH_SIZE", 50)})["results"]
    unique = {c["id"]: c for c in reversed(found) if "@" in text(c["properties"].get("email"))}
    leads = [read_lead(c, k.setting("FREE_DOMAINS", FREE), k.setting("COUNTRY_ALIASES", ALIASES)) for c in found if unique.get(c["id"]) is c]
    if not leads: k.stop("No lead needs a score")

    fresh = [r for r in known if ms(now) - ms(r["checkedAt"]) < k.setting("CACHE_DAYS", 90) * DAY]
    cached = {r["domain"] for r in fresh}
    domains = [d for d in dict.fromkeys(l["domain"] for l in leads if not l["freeMail"] and not l["bounced"] and l["domain"] not in scoring["excludedDomains"]) if d not in cached]
    used = sum(r["status"] == "found" and r["checkedAt"][:7] == now[:7] for r in known)
    added, failures = look_up(k, now, domains, max(0, k.setting("MONTHLY_LOOKUPS", 300) - used)) if domains else ([], [])
    value = lambda v: None if v == "" else v
    companies = [{"domain": r["domain"], "status": r["status"], "employees": None if value(r["employees"]) is None else int(r["employees"]), "industry": value(r["industry"]), "country": value(r["country"])} for r in [*fresh, *added]]
    return {"now": now, "leads": leads, "companies": companies, "history": history, "failures": failures, "settings": scoring}


# Decide

def fit_of(lead, company, s):
    """Only what is known counts. A missing value lowers the coverage, not the score."""
    parts = []
    if company and company["employees"] is not None:
        n = company["employees"]
        parts.append((35 if s["minEmployees"] <= n <= s["maxEmployees"] else 17 if s["minEmployees"] / 2 <= n <= s["maxEmployees"] * 2 else 0, 35, f"{n} employees"))
    if company and company["industry"]: parts.append((25 if company["industry"] in s["targetIndustries"] else 0, 25, company["industry"]))
    stated = company["country"] if company else None
    country = lead["country"] if lead["country"] is not None else stated
    if country: parts.append((20 if country in s["targetCountries"] else 0, 20, f"{country} (company data says {stated})" if stated and stated != country else country))
    if lead["jobTitle"]:
        w = set(re.split(r"[^a-z]+", lead["jobTitle"].lower()))
        parts.append((0 if w & JUNIOR else 20 if w & DECIDER else 12 if w & INFLUENCER else 6, 20, lead["jobTitle"]))
    coverage = sum(p[1] for p in parts)
    return rnd(sum(p[0] for p in parts) * 100 / coverage) if coverage >= s["minCoverage"] else None, coverage, [f"{note} {points}/{most}" for points, most, note in parts]


def interest_of(lead, now, s):
    """Every signal loses half its value in each half-life."""
    hot = lead["formName"] is not None and any(f in lead["formName"].lower() for f in s["hotForms"])
    form = lead["formName"] if lead["formName"] is not None else "unknown"
    total, notes = 0, []
    for at, points, what in ((lead["meetingAt"], 40, "booked a meeting"), (lead["repliedAt"], 35, "replied to a sales email"), (lead["formAt"], 40 if hot else 20, f'sent the form "{form}"'),
                             (lead["visitedAt"], 15, "visited the website"), (lead["clickedAt"], 10, "clicked an email")):
        if at is None: continue
        age = (ms(now) - ms(at)) / DAY
        if age < 0: continue
        worth = points * 0.5 ** (age / s["halfLifeDays"])
        total += worth
        if rnd(worth) > 0: notes.append(f"{what} {math.floor(age)} days ago +{rnd(worth)}")
    return min(100, rnd(total)), notes


def run(data):
    now, s, history = data["now"], data["settings"], data["history"]
    recent = lambda i, outcomes: any(h["contactId"] == i and h["outcome"] in outcomes and (ms(now) - ms(h["loggedAt"])) / DAY < s["repeatDays"] for h in history)
    scored = []
    for lead in data["leads"]:
        facts = None if lead["freeMail"] else next((c for c in data["companies"] if c["domain"] == lead["domain"]), None)
        excluded = ("the email address bounced" if lead["bounced"] else f"{lead['domain']} cannot receive email" if facts and facts["status"] == "no mail"
                    else f"{lead['domain']} is on the exclusion list" if lead["domain"] in s["excludedDomains"] else None)
        fit, coverage, notes = fit_of(lead, facts if facts and facts["status"] == "found" else None, s)
        interest, signals = interest_of(lead, now, s)
        # A ready lead has to fall clearly below the line before it stops being ready.
        slack = s["hysteresis"] if lead["previousTier"] == "ready" else 0
        warm = interest >= s["interestLine"] - slack
        if excluded: tier = "excluded"
        elif fit is None: tier = "unknown"
        elif fit >= s["fitLine"] - slack: tier = "ready" if warm else "nurture"
        else: tier = "check" if warm else "low"
        scored.append({"lead": lead, "fit": fit, "coverage": coverage, "interest": interest, "tier": tier, "warm": warm, "reasons": [excluded] if excluded else notes + signals})

    title = lambda l: slack_safe(l["name"]) + (f" at {slack_safe(l['company'])}" if l["company"] else "")
    link = lambda l: f"https://app.hubspot.com/contacts/{s['portalId']}/record/0-1/{l['id']}"
    handoffs = []
    for r in sorted((r for r in scored if r["tier"] == "ready" and not recent(r["lead"]["id"], ("handed over", "refused"))), key=lambda r: (-r["interest"], r["lead"]["id"])):
        l = r["lead"]
        lines = "\n".join(f"- {slack_safe(x)}" for x in r["reasons"])
        handoffs.append({"contactId": l["id"], "email": l["email"], "ownerId": l["ownerId"], "body": "\n".join(r["reasons"]),
            "subject": f"Call {l['name']}" + (f" ({l['company']})" if l["company"] else "") + f": fit {r['fit']}, interest {r['interest']}",
            "message": f":dart: {title(l)} is ready for sales. Fit {r['fit']}, interest {r['interest']}.\n{lines}\n" + ("Opted out of marketing email.\n" if l["optedOut"] else "")
                       + ("" if l["ownerId"] else "No owner yet. Please claim it.\n") + link(l)})
    research = [{"contactId": r["lead"]["id"], "email": r["lead"]["email"], "line": f"- {title(r['lead'])}: interest {r['interest']}, but only {r['coverage']} of 100 fit points are known. {link(r['lead'])}"}
                for r in scored if r["tier"] == "unknown" and r["warm"] and not recent(r["lead"]["id"], ("research",))]
    hold, failures = len(handoffs) > s["maxHandoffs"], data["failures"]
    listed = "\n".join(f"- {slack_safe(h['subject'])}" for h in handoffs[:10])
    return {
        "counts": {t: sum(r["tier"] == t for r in scored) for t in ("ready", "nurture", "check", "low", "unknown", "excluded")},
        "updates": [{"id": r["lead"]["id"], "properties": {"lead_fit_score": "" if r["fit"] is None else str(r["fit"]), "lead_interest_score": str(r["interest"]), "lead_tier": r["tier"],
                                                              "lead_score_reasons": "; ".join(r["reasons"]), "lead_scored_at": now}} for r in scored],
        "hold": hold, "handoffs": handoffs, "research": research,
        "holdMessage": f"{len(handoffs)} leads became ready in one run (limit {s['maxHandoffs']}). A form flood or a wrong threshold can cause this.\n{listed}\n\nHand them all to sales?" if hold else None,
        "researchMessage": ":mag: Interested leads we know too little about:\n" + "\n".join(r["line"] for r in research) if research else None,
        "problemMessage": ":warning: Company lookups failed, so these leads were scored without company data:\n" + "\n".join(f"- {f['domain']}: status {f['status']}" for f in failures) if failures else None,
    }


# Act

def log(k, step, now, rows, outcome):
    k.sheet_append(step, sheet(k), "History", HISTORY_COLUMNS, [{"loggedAt": now, "contactId": r["contactId"], "email": r["email"], "outcome": outcome} for r in rows])


def act(k, data, out):
    now, ops = data["now"], k.setting("OPS_CHANNEL", "#revops")
    # Asked before anything is written: a run that stops here finds the same leads again when it is repeated.
    release = not out["hold"] or k.approval("Ask revenue operations", ops, out["holdMessage"])
    k.send("Write scores", "POST", f"{HUBSPOT}/contacts/batch/update", {"inputs": out["updates"]}, auth=AUTH)
    if out["researchMessage"]:
        k.slack("Ask for research", ops, out["researchMessage"])
        log(k, "Log research", now, out["research"], "research")
    if out["problemMessage"]: k.slack("Report failed lookups", ops, out["problemMessage"])
    if not release: return log(k, "Log refusal", now, out["handoffs"], "refused")
    for h in out["handoffs"]:
        owner = {"hubspot_owner_id": h["ownerId"]} if h["ownerId"] else {}
        k.send("Create call task", "POST", f"{HUBSPOT}/tasks", {
            "properties": {"hs_timestamp": now, "hs_task_subject": h["subject"], "hs_task_body": h["body"], "hs_task_priority": "HIGH", "hs_task_status": "NOT_STARTED", **owner},
            "associations": [{"to": {"id": h["contactId"]}, "types": [{"associationCategory": "HUBSPOT_DEFINED", "associationTypeId": 204}]}]}, auth=AUTH)
        k.slack("Tell sales", k.setting("SALES_CHANNEL", "#sales-ready"), h["message"])
        log(k, "Log handover", now, [h], "handed over")


if __name__ == "__main__":
    main(build_input, run, act)
