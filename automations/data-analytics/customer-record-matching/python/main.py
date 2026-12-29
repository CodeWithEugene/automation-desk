"""Customer record matching across systems. See ../README.md."""
import json
import math
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

NEW_SQL = ('SELECT s.record_id AS id, s.source, unaccent(s.given_name) AS given, unaccent(s.family_name) AS family, s.email, s.phone, s.birth_date::text AS "birthDate", s.postcode '
           "FROM source_customers s WHERE NOT EXISTS (SELECT 1 FROM customer_links l WHERE l.record_id = s.record_id) "
           "AND NOT EXISTS (SELECT 1 FROM match_reviews r WHERE r.record_id = s.record_id AND r.closed_at IS NULL) ORDER BY s.record_id LIMIT $1::int")
CANDIDATE_SQL = ("WITH n AS (SELECT lower(x->>'email') AS email, right(regexp_replace(coalesce(x->>'phone',''), '[^0-9]', '', 'g'), 9) AS phone, lower(x->>'postcode') AS postcode, "
                 "lower(left(x->>'family', 1)) AS initial, x->>'birthDate' AS born FROM json_array_elements($1::json) x) "
                 'SELECT c.customer_id AS id, unaccent(c.given_name) AS given, unaccent(c.family_name) AS family, c.email, c.phone, c.birth_date::text AS "birthDate", c.postcode '
                 "FROM customers c WHERE EXISTS (SELECT 1 FROM n WHERE lower(c.email) = n.email OR (length(n.phone) = 9 AND right(regexp_replace(coalesce(c.phone,''), '[^0-9]', '', 'g'), 9) = n.phone) "
                 "OR (lower(c.postcode) = n.postcode AND lower(left(unaccent(c.family_name), 1)) = n.initial) OR c.birth_date::text = n.born) ORDER BY c.customer_id")
SETTINGS = {"autoScore": 18, "reviewScore": 9, "margin": 4, "sharedAt": 3, "remindDays": 3}


# Collect

def build_input(k):
    size = k.setting("BATCH_SIZE", 200)
    records = k.sql_rows("Read new records", NEW_SQL, [size])
    candidates = k.sql_rows("Find candidates", CANDIDATE_SQL, [json.dumps(records)])
    rejected = k.sql_rows("Read rejected pairs", "SELECT record_id AS \"recordId\", customer_id AS \"masterId\" FROM match_reviews WHERE decision = 'rejected'")
    decisions = k.sql_rows("Read steward decisions", "SELECT review_id AS \"reviewId\", record_id AS \"recordId\", customer_id AS \"masterId\", score, decision = 'approved' AS approved "
                           "FROM match_reviews WHERE closed_at IS NULL AND decision IS NOT NULL ORDER BY review_id")
    waiting = k.sql_rows("Read open reviews", 'SELECT review_id AS "reviewId", record_id AS "recordId", to_char(created_at AT TIME ZONE \'UTC\', \'YYYY-MM-DD"T"HH24:MI:SS"Z"\') AS "createdAt" FROM match_reviews WHERE closed_at IS NULL AND decision IS NULL ORDER BY review_id')
    env = {"autoScore": "AUTO_SCORE", "reviewScore": "REVIEW_SCORE", "margin": "MARGIN", "sharedAt": "SHARED_AT", "remindDays": "REMIND_DAYS"}
    return {"now": k.now(), "records": records, "candidates": candidates, "rejected": rejected, "decisions": decisions, "waiting": waiting,
            "settings": {key: k.setting(env[key], value) for key, value in SETTINGS.items()}}


# Decide

def clean(s): return "".join(c for c in str(s or "").lower() if c.isalnum())


def person(p):
    digits = re.sub(r"[^0-9]", "", str(p.get("phone") or ""))
    return {"id": p["id"], "given": clean(p.get("given")), "family": clean(p.get("family")), "email": str(p.get("email") or "").strip().lower(),
            "phone": digits[-9:] if len(digits) >= 9 else "", "birthDate": str(p.get("birthDate") or ""), "postcode": clean(p.get("postcode"))}


def one_typo(a, b):
    """A single letter added, dropped, changed or swapped with its neighbour."""
    if min(len(a), len(b)) < 4 or abs(len(a) - len(b)) > 1: return False
    i = 0
    while i < min(len(a), len(b)) and a[i] == b[i]: i += 1
    swapped = i + 1 < min(len(a), len(b)) and a[i] == b[i + 1] and a[i + 1] == b[i] and a[i + 2:] == b[i + 2:]
    return a[i + 1:] == b[i + 1:] or a[i + 1:] == b[i:] or a[i:] == b[i + 1:] or swapped


def initial(a, b): return len(a) == 1 and b.startswith(a)


def near_date(a, b):
    """Day and month swapped, or one digit wrong."""
    if len(a) != 10 or len(b) != 10: return False
    if a[:4] == b[:4] and a[5:7] == b[8:] and a[8:] == b[5:7]: return True
    return sum(x != y for x, y in zip(a, b)) == 1


def score(a, b, shared):
    """Points are log2 likelihood ratios, rounded to whole numbers. Missing values count neither way."""
    points, agree, differ = 0, [], []
    rules = [("email", False, 10, 0, -2), ("phone", False, 7, 0, -1),
             ("family", one_typo(a["family"], b["family"]), 5, 3, -4),
             ("given", one_typo(a["given"], b["given"]) or initial(a["given"], b["given"]) or initial(b["given"], a["given"]), 3, 2, -5),
             ("birthDate", near_date(a["birthDate"], b["birthDate"]), 8, 3, -8), ("postcode", False, 3, 0, -1)]
    for field, close, yes, near, no in rules:
        x, y = a[field], b[field]
        if not x or not y or (field, x) in shared or (field, y) in shared: continue
        if x == y: points, agree = points + yes, agree + [field]
        elif close: points += near
        else: points, differ = points + no, differ + [field]
    return points, agree, differ


def blockers(agree, differ):
    """Things that stop an automatic link whatever the score."""
    out = []
    if "birthDate" in differ: out.append("birth dates differ")
    if "given" in differ: out.append("first names differ")
    if not {"email", "phone", "birthDate"} & set(agree): out.append("no email, phone or birth date in common")
    return out


def match_one(raw, masters, shared, no, cfg, fresh, out):
    r = person(raw)
    if not r["family"] or not (r["email"] or r["phone"] or r["birthDate"]):
        out["held"].append({"recordId": r["id"], "why": "too little to match: needs a family name and an email, phone or birth date"})
        return
    ranked = sorted(((m["id"], *score(r, m, shared)) for m in masters if (r["id"], m["id"]) not in no), key=lambda x: (-x[1], x[0]))
    if ranked and ranked[0][1] >= cfg["reviewScore"]:
        master, points, agree, differ = ranked[0]
        why = blockers(agree, differ)
        if len(ranked) > 1:
            other, second = ranked[1][0], ranked[1][1]
            if second >= cfg["reviewScore"] and points - second < cfg["margin"]: why.append(f"{other} scores almost as high ({second})")
            if second >= cfg["autoScore"] and points >= cfg["autoScore"]: out["duplicates"].append({"first": master, "second": other, "recordId": r["id"]})
        if points < cfg["autoScore"]: why.insert(0, f"score {points} is below {cfg['autoScore']}")
        if why: out["reviews"].append({"recordId": r["id"], "masterId": master, "score": points, "why": "; ".join(why)})
        else: out["links"].append({"recordId": r["id"], "masterId": master, "score": points, "method": "auto"})
        return
    twin = next((o for o in fresh if score(r, o, shared)[0] >= cfg["reviewScore"]), None)
    if twin:
        out["held"].append({"recordId": r["id"], "why": f"looks like {twin['id']}, which is being created in this run"})
        return
    fresh.append(r)
    out["created"].append({"recordId": r["id"], "given": raw.get("given") or "", "family": raw.get("family") or "", "email": r["email"],
                           "phone": raw.get("phone") or "", "birthDate": raw.get("birthDate") or "", "postcode": raw.get("postcode") or ""})


def days_since(now, then):
    parse = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00"))
    return math.floor((parse(now) - parse(then)).total_seconds() / 86400)


def run(data):
    cfg = data["settings"]
    masters = [person(c) for c in data["candidates"]]
    seen = {}
    for m in masters:
        for f in ("email", "phone"):
            if m[f]: seen[(f, m[f])] = seen.get((f, m[f]), 0) + 1
    shared = {key for key, n in seen.items() if n >= cfg["sharedAt"]}
    no = {(r["recordId"], r["masterId"]) for r in data["rejected"]}
    out = {"links": [], "created": [], "reviews": [], "held": [], "duplicates": [], "closed": []}
    settled = {w["recordId"] for w in data["waiting"]}
    for d in data["decisions"]:
        out["closed"].append({"reviewId": d["reviewId"], "outcome": "linked" if d["approved"] else "rejected"})
        if d["approved"]:
            out["links"].append({"recordId": d["recordId"], "masterId": d["masterId"], "score": d["score"], "method": "steward"})
            settled.add(d["recordId"])
    fresh = []
    for raw in data["records"]:
        if raw["id"] in settled: continue
        settled.add(raw["id"])
        match_one(raw, masters, shared, no, cfg, fresh, out)
    overdue = [{"reviewId": w["reviewId"], "recordId": w["recordId"], "days": days_since(data["now"], w["createdAt"])} for w in data["waiting"]]
    counts = {"linked": len(out["links"]), "created": len(out["created"]), "review": len(out["reviews"]), "held": len(out["held"])}
    lines = ([f"- review {x['recordId']} against {x['masterId']} (score {x['score']}): {x['why']}" for x in out["reviews"]]
             + [f"- held {x['recordId']}: {x['why']}" for x in out["held"]]
             + [f"- {x['first']} and {x['second']} may be the same customer" for x in out["duplicates"]])
    message = f"Customer matching: {counts['linked']} linked, {counts['created']} new, {counts['review']} for review, {counts['held']} held."
    return {**out, "overdue": [o for o in overdue if o["days"] >= cfg["remindDays"]], "counts": counts, "needsStewards": bool(lines),
            "stewardText": "\n".join([message, *lines]), "message": message}


# Act

LINK_SQL = "INSERT INTO customer_links (record_id, customer_id, score, method) VALUES ($1, $2, $3::int, $4) ON CONFLICT (record_id) DO NOTHING RETURNING record_id"
CUSTOMER_SQL = ("INSERT INTO customers (customer_id, given_name, family_name, email, phone, birth_date, postcode) "
                "VALUES ('C-' || $1, $2, $3, nullif($4, ''), nullif($5, ''), nullif($6, '')::date, nullif($7, '')) ON CONFLICT (customer_id) DO UPDATE SET customer_id = excluded.customer_id RETURNING customer_id")
NEW_LINK_SQL = "INSERT INTO customer_links (record_id, customer_id, score, method) VALUES ($1, 'C-' || $1, 0, 'new') ON CONFLICT (record_id) DO NOTHING RETURNING record_id"


def act(k, data, out):
    for x in out["links"]: k.sql_write("Write link", LINK_SQL, [x["recordId"], x["masterId"], x["score"], x["method"]])
    for x in out["created"]:
        k.sql_write("Create customer and link", CUSTOMER_SQL, [x[f] for f in ("recordId", "given", "family", "email", "phone", "birthDate", "postcode")])
        k.sql_write("Link new customer", NEW_LINK_SQL, [x["recordId"]])
    for x in out["closed"]: k.sql_write("Close applied review", "UPDATE match_reviews SET closed_at = now(), outcome = $2 WHERE review_id = $1 RETURNING review_id", [x["reviewId"], x["outcome"]])
    for x in out["reviews"]:
        k.sql_write("Queue for review", "INSERT INTO match_reviews (record_id, customer_id, score, why) VALUES ($1, $2, $3::int, $4) RETURNING review_id", [x["recordId"], x["masterId"], x["score"], x["why"]])
    if out["needsStewards"]: k.slack("Tell stewards", k.setting("STEWARD_CHANNEL", "#data-stewards"), out["stewardText"])
    for x in out["duplicates"]:
        k.send("Open duplicate task", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
            "summary": f"Possible duplicate customers {x['first']} and {x['second']}",
            "description": f"Source record {x['recordId']} matches both above the automatic threshold. Merge them by hand if they are one person."}})
    if out["overdue"]:
        text = "\n".join(f"{o['recordId']} has waited {o['days']} days (review {o['reviewId']})" for o in out["overdue"])
        k.gmail("Email data lead", k.setting("LEAD_EMAIL", "data-lead@example.com"), f"{len(out['overdue'])} customer match review(s) are overdue", text)
    c = out["counts"]
    k.sql_write("Log run", "INSERT INTO match_runs (ran_at, linked, created, review, held) VALUES ($1::timestamptz, $2::int, $3::int, $4::int, $5::int) RETURNING ran_at",
                [data["now"], c["linked"], c["created"], c["review"], c["held"]])


if __name__ == "__main__":
    main(build_input, run, act)
