"""Find duplicate HubSpot contacts, let a person decide, and merge what was approved. See ../README.md."""
import re
import sys
import urllib.parse
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

DAY = 86400000
CONTACTS, AUTH = "https://api.hubapi.com/crm/v3/objects/contacts", "bearer:HUBSPOT_TOKEN"
PROPERTIES = ["email", "firstname", "lastname", "phone", "company", "jobtitle", "hubspot_owner_id", "lifecyclestage", "createdate", "num_associated_deals", "hs_email_optout", "hs_merged_object_ids", "customer_number"]
REVIEW_COLUMNS = ["addedAt", "pairKey", "confidence", "score", "keepId", "mergeId", "keep", "merge", "evidence", "warnings", "lost", "keepLink", "mergeLink", "fingerprint", "decision", "decidedBy"]
RESULT_COLUMNS = ["loggedAt", "pairKey", "outcome", "keepId", "mergeId", "decidedBy", "detail"]
RULES = {"portalId": "123456", "likelyScore": 65, "possibleScore": 45, "maxMerges": 20, "maxProposals": 25, "mergeLimit": 250, "remindDays": 7, "gmailDomains": ["gmail.com", "googlemail.com"],
         "freeDomains": ["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "icloud.com", "proton.me"],
         "nicknames": {"bob": "robert", "rob": "robert", "bill": "william", "will": "william", "liz": "elizabeth", "beth": "elizabeth", "mike": "michael", "jim": "james", "kate": "katherine",
                       "tom": "thomas", "dan": "daniel", "sam": "samuel", "alex": "alexander"}}
STAGES = ["subscriber", "lead", "marketingqualifiedlead", "salesqualifiedlead", "opportunity", "customer", "evangelist"]

ms = lambda iso: round(datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp() * 1000)
text = lambda v: str(v if v is not None else "").strip()
digits = lambda s: re.sub(r"[^0-9]", "", s)[-9:]
domain_of = lambda email: (email.split("@") + [""])[1]
slack_safe = lambda s: s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def read_contact(c):
    p = c["properties"]
    return {"id": str(c["id"]), "email": text(p.get("email")).lower(), "firstName": text(p.get("firstname")), "lastName": text(p.get("lastname")), "phone": text(p.get("phone")), "company": text(p.get("company")),
            "jobTitle": text(p.get("jobtitle")), "ownerId": text(p.get("hubspot_owner_id")), "stage": text(p.get("lifecyclestage")), "createdAt": p.get("createdate"), "deals": int(p.get("num_associated_deals") or 0),
            "optedOut": p.get("hs_email_optout") == "true", "mergeCount": len([x for x in text(p.get("hs_merged_object_ids")).split(";") if x]), "customerId": text(p.get("customer_number"))}


def search_groups(p, free):
    """Up to three ways to find the same person. HubSpot joins the groups with OR."""
    first, last, domain, phone = text(p.get("firstname")), text(p.get("lastname")), domain_of(text(p.get("email")).lower()), digits(text(p.get("phone")))
    equal = lambda name, value: {"propertyName": name, "operator": "EQ", "value": value}
    token = lambda name, value: {"propertyName": name, "operator": "CONTAINS_TOKEN", "value": value}
    groups = []
    if first and last: groups.append({"filters": [equal("firstname", first), equal("lastname", last)]})
    if last and domain and domain not in free: groups.append({"filters": [equal("lastname", last), token("email", f"*@{domain}")]})
    if len(phone) == 9: groups.append({"filters": [token("hs_searchable_calculated_phone_number", f"*{phone}")]})
    return groups


def read_again(k, i, contact_id):
    """Only "not found" means that a record is gone. Any other failure must stop the run."""
    url = f"{CONTACTS}/{urllib.parse.quote(contact_id, safe='')}"
    r = k.fetch("Read record again", "GET", url, query={"properties": ",".join(PROPERTIES)}, auth=AUTH, item=i, soft=True)
    if r.get("properties"): return read_contact(r)
    if r.get("category") == "OBJECT_NOT_FOUND" or "returned 404" in r.get("error", ""): return None
    raise RuntimeError(f"HubSpot: {r}")


def build_input(k):
    now, rules = k.now(), k.setting("RULES", RULES)
    rows = [r for r in k.sheet_rows("Read review list", sheet(k), "Review") if r.get("pairKey")]
    results = [{"loggedAt": r["loggedAt"], "pairKey": text(r["pairKey"]), "outcome": text(r["outcome"])} for r in k.sheet_rows("Read results", sheet(k), "Results") if r.get("pairKey")]
    # A row is open until a result is logged at or after the time it was listed.
    queue = [{"addedAt": r["addedAt"], **{f: text(r.get(f)) for f in ("pairKey", "keepId", "mergeId", "fingerprint", "decidedBy")}, "decision": text(r.get("decision")).lower()} for r in rows
             if not any(x["pairKey"] == text(r["pairKey"]) and ms(x["loggedAt"]) >= ms(r["addedAt"]) for x in results)]
    ids = dict.fromkeys(i for q in queue if q["decision"] in ("merge", "swap") and q["decidedBy"] for i in (q["keepId"], q["mergeId"]))
    records = [{"askedId": i, "contact": read_again(k, n, i)} for n, i in enumerate(ids)]

    since = str(ms(now) - k.setting("LOOK_BACK_DAYS", 7) * DAY)
    people = k.fetch("Find new contacts", "POST", f"{CONTACTS}/search", auth=AUTH, body={"filterGroups": [{"filters": [{"propertyName": "createdate", "operator": "GTE", "value": since}]}],
        "sorts": [{"propertyName": "createdate", "direction": "DESCENDING"}], "properties": PROPERTIES, "limit": 100})["results"]
    candidates = []
    for c in people:
        groups = search_groups(c["properties"], rules["freeDomains"])
        if not groups: continue
        found = k.fetch("Search for lookalikes", "POST", f"{CONTACTS}/search", auth=AUTH, item=len(candidates), body={"filterGroups": groups, "properties": PROPERTIES, "limit": 10})["results"]
        candidates.append({"contact": read_contact(c), "lookalikes": [read_contact(x) for x in found if x["id"] != c["id"]]})
    return {"now": now, "queue": queue, "results": results, "records": records, "candidates": candidates, "settings": rules}


# Decide

pair_key = lambda a, b: "|".join(sorted((a, b)))
full_name = lambda c: " ".join(filter(None, (c["firstName"], c["lastName"])))
label = lambda c: f"{full_name(c) or 'no name'} <{c['email'] or 'no email'}>"
fields = lambda c: {"email": c["email"], "name": full_name(c), "phone": c["phone"], "job title": c["jobTitle"], "company": c["company"], "owner": c["ownerId"], "customer number": c["customerId"]}
fingerprint = lambda a, b: " || ".join(f"{c['id']}: {' / '.join(fields(c).values())}" for c in sorted((a, b), key=lambda c: c["id"])).strip()  # a sheet drops trailing spaces


def mailbox(email, gmail):
    """The same mailbox written differently: a "+tag" everywhere, and dots at Gmail."""
    domain = domain_of(email)
    if not domain: return ""
    base = email.split("@")[0].split("+")[0]
    return base.replace(".", "") + "@gmail.com" if domain in gmail else f"{base}@{domain}"


def compare(a, b, s):
    found = []
    if a["email"] and b["email"] and mailbox(a["email"], s["gmailDomains"]) == mailbox(b["email"], s["gmailDomains"]): found.append((60, "same mailbox"))
    if len(digits(a["phone"])) == 9 and digits(a["phone"]) == digits(b["phone"]): found.append((35, "same phone number"))
    f1, l1, f2, l2 = (x.lower() for x in (a["firstName"], a["lastName"], b["firstName"], b["lastName"]))
    initial = lambda p, q: len(p.replace(".", "", 1)) == 1 and q.startswith(p[0])
    if l1 and l2 and l1 != l2: found.append((-40, "different last names"))
    elif l1 and l2 and f1 and f2:
        if f1 == f2: found.append((30, "same name"))
        elif s["nicknames"].get(f1, f1) == s["nicknames"].get(f2, f2) or initial(f1, f2) or initial(f2, f1): found.append((20, "same last name and a matching short first name"))
        else: found.append((-30, "different first names"))
    d1, d2 = ("" if d in s["freeDomains"] else d for d in (domain_of(a["email"]), domain_of(b["email"])))
    if d1 and d1 == d2: found.append((20, "same company domain"))
    elif d1 and d2: found.append((-10, "different company domains"))
    return sum(p for p, _ in found), ", ".join(f"{note} ({points:+d})" for points, note in found)


def blocked_because(a, b, s):
    if a["customerId"] and b["customerId"] and a["customerId"] != b["customerId"]: return f"they are two billing customers, {' and '.join(sorted((a['customerId'], b['customerId'])))}"
    return f"HubSpot allows {s['mergeLimit']} merges for one record" if a["mergeCount"] + b["mergeCount"] + 1 > s["mergeLimit"] else None


def order(a, b):
    """Keep the record with the most to lose. The oldest wins a tie."""
    value = lambda c: (1 if c["customerId"] else 0, STAGES.index(c["stage"]) if c["stage"] in STAGES else -1, c["deals"], -ms(c["createdAt"]))
    first = a["id"] < b["id"] if value(a) == value(b) else value(a) > value(b)
    return (a, b) if first else (b, a)


def propose(a, b, now, s):
    score, evidence = compare(a, b, s)
    keep, gone = order(a, b)
    k, g = fields(keep), fields(gone)
    lost = [f"{f}: {g[f]}" for f in k if f != "email" and g[f] and k[f] and k[f].lower() != g[f].lower()]
    warnings = []
    if keep["ownerId"] and gone["ownerId"] and keep["ownerId"] != gone["ownerId"]: warnings.append("they have different owners")
    if keep["optedOut"] != gone["optedOut"]: warnings.append(f"{label(keep if keep['optedOut'] else gone)} opted out of email, so check consent after the merge")
    if keep["deals"] and gone["deals"]: warnings.append(f"both have deals ({keep['deals']} and {gone['deals']})")
    link = lambda c: f"https://app.hubspot.com/contacts/{s['portalId']}/record/0-1/{c['id']}"
    return dict(zip(REVIEW_COLUMNS, (now, pair_key(a["id"], b["id"]), "likely" if score >= s["likelyScore"] else "possible", score, keep["id"], gone["id"], label(keep), label(gone), evidence,
                                     "; ".join(warnings), "; ".join(lost), link(keep), link(gone), fingerprint(a, b), "", "")))


def decide(data, now, s):
    """Turns what people typed into merges, closed pairs and pairs that need a new look."""
    merges, outcomes, problems, again, used, waiting = [], [], [], [], set(), 0
    live = {r["askedId"]: r["contact"] for r in reversed(data["records"])}
    for q in (q for q in data["queue"] if q["decision"]):
        closed = None
        keep, gone = live.get(q["keepId"]), live.get(q["mergeId"])
        if q["decision"] == "swap": keep, gone = gone, keep
        if q["decision"] not in ("merge", "swap", "keep both"): problems.append(f'{q["pairKey"]}: "{q["decision"]}" is not merge, swap or keep both')
        elif not q["decidedBy"]: problems.append(f"{q['pairKey']}: decidedBy is empty")
        elif q["decision"] == "keep both": closed = "kept separate", ""
        elif not keep or not gone: closed = "changed", "one of the records no longer exists"
        elif keep["id"] == gone["id"]: closed = "changed", f"both are already record {keep['id']}"
        elif pair_key(keep["id"], gone["id"]) != q["pairKey"] or fingerprint(keep, gone) != q["fingerprint"]:
            closed = "changed", "a record changed after the pair was listed, so it needs a new look"
            again.append((keep, gone))
        elif block := blocked_because(keep, gone, s): closed = "blocked", block
        # A merge can give the surviving record a new ID, so each record takes part in one merge per run.
        elif len(merges) >= s["maxMerges"] or used & {keep["id"], gone["id"]}: waiting += 1
        else:
            used |= {keep["id"], gone["id"]}
            saved = {**fields(gone), "stage": gone["stage"], "opted out": "true" if gone["optedOut"] else "false", "created": gone["createdAt"]}
            merges.append({"pairKey": q["pairKey"], "keepId": keep["id"], "mergeId": gone["id"], "decidedBy": q["decidedBy"], "backup": "\n".join(f"{f}: {v}" for f, v in saved.items())})
        if closed: outcomes.append({"loggedAt": now, "pairKey": q["pairKey"], "outcome": closed[0], "keepId": q["keepId"], "mergeId": q["mergeId"], "decidedBy": q["decidedBy"], "detail": closed[1]})
    return merges, outcomes, problems, again, used, waiting


def run(data):
    now, s, queue, proposals = data["now"], data["settings"], data["queue"], []
    merges, outcomes, problems, pairs, used, waiting = decide(data, now, s)
    # A pair is listed again only if its last result was "changed" or "failed".
    reopened = {o["pairKey"] for o in outcomes if o["outcome"] == "changed"}
    seen = {r["pairKey"] for r in data["results"] if r["outcome"] not in ("changed", "failed")} | {q["pairKey"] for q in queue if q["pairKey"] not in reopened}
    pairs += [(c["contact"], other) for c in data["candidates"] for other in c["lookalikes"]]
    for a, b in pairs:
        key = pair_key(a["id"], b["id"])
        if a["id"] == b["id"] or key in seen or used & {a["id"], b["id"]}: continue
        seen.add(key)
        p = propose(a, b, now, s)
        if p["score"] < s["possibleScore"]: continue
        block = blocked_because(a, b, s)
        if block: outcomes.append({"loggedAt": now, "pairKey": key, "outcome": "blocked", "keepId": p["keepId"], "mergeId": p["mergeId"], "decidedBy": "", "detail": block})
        else: proposals.append(p)
    proposals.sort(key=lambda p: (-p["score"], p["pairKey"]))
    added = proposals[:s["maxProposals"]]

    old = sum(not q["decision"] and (ms(now) - ms(q["addedAt"])) / DAY > s["remindDays"] for q in queue)
    count = lambda n, one, many: f"{n} {one if n == 1 else many}"
    lines = []
    if added:
        lines.append(f"- {count(len(added), 'new pair', 'new pairs')} to review, {sum(p['confidence'] == 'likely' for p in added)} likely")
        lines += [f"    {slack_safe(p['merge'])} into {slack_safe(p['keep'])}: {p['evidence']}" for p in added[:5]]
    if merges: lines.append(f"- {count(len(merges), 'approved merge', 'approved merges')} running now")
    if waiting: lines.append(f"- {count(waiting, 'approved merge waits', 'approved merges wait')} for the next run")
    lines += [f"- {o['pairKey']} {o['outcome']}: {slack_safe(o['detail'])}" for o in outcomes if o["outcome"] != "kept separate"]
    if old: lines.append(f"- {count(old, 'pair has', 'pairs have')} waited more than {s['remindDays']} days for a decision")
    lines += [f"- Cannot read the decision for {slack_safe(p)}" for p in problems]
    return {"merges": merges, "outcomes": outcomes, "proposals": added, "notListed": len(proposals) - len(added), "waiting": waiting, "problems": problems, "digest": "\n".join(["Duplicate contacts", *lines]) if lines else None}


# Act

def merge(k, m):
    try: return k.send("Merge contacts", "POST", f"{CONTACTS}/merge", {"primaryObjectId": m["keepId"], "objectIdToMerge": m["mergeId"]}, auth=AUTH)
    except RuntimeError as e: return {"message": str(e)}


def act(k, data, out):
    now, channel = data["now"], k.setting("SLACK_CHANNEL", "#crm-cleanup")
    for m in out["merges"]:
        k.sheet_append("Save a copy first", sheet(k), "Backup", ["loggedAt", "pairKey", "mergeId", "values"], [{"loggedAt": now, "pairKey": m["pairKey"], "mergeId": m["mergeId"], "values": m["backup"]}])
        r = merge(k, m)
        done = r.get("id")
        k.sheet_append("Log merge", sheet(k), "Results", RESULT_COLUMNS, [{"loggedAt": now, **{f: m[f] for f in ("pairKey", "keepId", "mergeId", "decidedBy")}, "outcome": "merged" if done else "failed",
                                                                          "detail": f"now record {done}" if done else r.get("message")}])
        if not done: k.slack("Report failed merge", channel, f":warning: HubSpot refused to merge {m['pairKey']}: {r.get('message')}")
    k.sheet_append("Add to review list", sheet(k), "Review", REVIEW_COLUMNS, out["proposals"])
    k.sheet_append("Log outcomes", sheet(k), "Results", RESULT_COLUMNS, out["outcomes"])
    if out["digest"]: k.slack("Post digest", channel, f"{out['digest']}\n<https://docs.google.com/spreadsheets/d/{sheet(k)}|Open the review list>")


if __name__ == "__main__":
    main(build_input, run, act)
