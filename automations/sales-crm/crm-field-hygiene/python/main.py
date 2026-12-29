"""Clean contact and company fields every night, and stop when something looks wrong. See ../README.md."""
import json
import re
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

HUBSPOT, AUTH = "https://api.hubapi.com/crm", "bearer:HUBSPOT_ACCESS_TOKEN"
FIELDS = {"contacts": ["firstname", "lastname", "email", "phone", "country"], "companies": ["name", "domain", "phone", "country"]}
CHANGED = {"contacts": "lastmodifieddate", "companies": "hs_lastmodifieddate"}
RULES = {
    "portalId": "1234567", "freeDomains": ["gmail.com", "outlook.com", "hotmail.com", "yahoo.com", "icloud.com", "proton.me"],
    "domainTypos": {"gmial.com": "gmail.com", "gmai.com": "gmail.com", "gmail.co": "gmail.com", "hotmial.com": "hotmail.com", "outlok.com": "outlook.com", "yaho.com": "yahoo.com"},
    "required": {"opportunity": {"contacts": ["email"], "companies": ["domain", "country"]}, "customer": {"contacts": ["email", "phone"], "companies": ["domain", "country"]}},
    "maxFixes": 100, "maxSharePct": 50, "minForShare": 20, "conflictDays": 30, "maxPerOwner": 10}
LAST_SQL = """SELECT to_char(until AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "until" FROM hygiene_runs ORDER BY until DESC LIMIT 1"""
EARLIER_SQL = """SELECT DISTINCT ON (kind, record_id, field) kind, record_id AS "id", field, old_value AS "from", new_value AS "to", to_char(changed_at, 'YYYY-MM-DD') AS "on"
FROM hygiene_fixes WHERE record_id IN (SELECT jsonb_array_elements_text($1::jsonb)) ORDER BY kind, record_id, field, changed_at DESC"""
KNOWN_SQL = 'SELECT kind, record_id AS "id", field, issue FROM hygiene_issues WHERE record_id IN (SELECT jsonb_array_elements_text($1::jsonb))'
FIXES_SQL = """INSERT INTO hygiene_fixes (kind, record_id, field, old_value, new_value, rule, changed_at)
SELECT kind, id, field, "from", "to", rule, $2::timestamptz FROM jsonb_to_recordset($1::jsonb) AS r(kind text, id text, field text, "from" text, "to" text, rule text) RETURNING record_id"""
ISSUES_SQL = """INSERT INTO hygiene_issues (kind, record_id, field, issue)
SELECT kind, id, field, issue FROM jsonb_to_recordset($1::jsonb) AS r(kind text, id text, field text, issue text) ON CONFLICT DO NOTHING RETURNING record_id"""
SOLVED_SQL = """DELETE FROM hygiene_issues AS h USING jsonb_to_recordset($1::jsonb) AS r(kind text, id text, field text, issue text)
WHERE h.kind = r.kind AND h.record_id = r.id AND h.field = r.field AND h.issue = r.issue RETURNING h.record_id"""
RUN_SQL = "INSERT INTO hygiene_runs (until, records, fixes, held, conflicts) VALUES ($1::timestamptz, $2::int, $3::int, $4::boolean, $5::int) RETURNING until"


def ms(iso): return (datetime.fromisoformat(iso.replace("Z", "+00:00")) - datetime(1970, 1, 1, tzinfo=timezone.utc)) // timedelta(milliseconds=1)
def iso_of(t): return (datetime(1970, 1, 1) + timedelta(milliseconds=t)).isoformat(timespec="milliseconds") + "Z"
def tidy(s): return " ".join(s.replace("\u200b", "").replace("\ufeff", "").split())
def safe(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def count(n, word): return f"{n} {word}{'' if n == 1 else 's'}"
def compact(rows): return json.dumps(rows, separators=(",", ":"), ensure_ascii=False)


# Collect

def build_input(k):
    now, last = k.now(), k.sql_rows("Read last run", LAST_SQL)
    since = ms(last[0]["until"]) if last and last[0].get("until") else ms(now) - 86_400_000
    until = end = ms(now) - 300_000  # a changed record takes a moment to reach HubSpot's search
    records = []
    for kind, fields in FIELDS.items():
        changed = CHANGED[kind]
        page = k.fetch(f"Find changed {kind}", "POST", f"{HUBSPOT}/objects/2026-09/{kind}/search", auth=AUTH, body={
            "filterGroups": [{"filters": [{"propertyName": changed, "operator": "BETWEEN", "value": str(since), "highValue": str(until)}]}],
            "sorts": [{"propertyName": changed, "direction": "ASCENDING"}], "properties": [*fields, "lifecyclestage", "hubspot_owner_id", changed], "limit": 200})
        # When there is more than one page, stop at the last record read. The next run starts there.
        if (page.get("paging") or {}).get("next"): end = min(end, max(ms(page["results"][-1]["properties"][changed]), since + 1))
        for r in page["results"]:
            p = r["properties"]
            records.append({"kind": kind, "id": str(r["id"]), "ownerId": p.get("hubspot_owner_id") or None, "stage": p.get("lifecyclestage") or "", "values": {f: p.get(f) or "" for f in fields}})
    ids = compact([r["id"] for r in records])
    split = lambda v: [w.strip().lower() for w in str(v or "").split(",") if w.strip()]
    countries = [{"name": c["name"], "names": [c["name"].lower(), c["code"].lower(), *split(c.get("variants"))], "dial": str(c["dial"]), "trunk": str(c.get("trunk", "")), "min": int(c["min"]), "max": int(c["max"])}
                 for c in k.sheet_rows("Read country table", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Countries") if c.get("name")]
    owners = k.fetch("List owners", "GET", f"{HUBSPOT}/owners/2026-09?limit=500", auth=AUTH)["results"]
    pick = lambda rows, keys: [{key: r[key] for key in keys} for r in rows]
    return {
        "now": now, "until": iso_of(end), "records": records, "countries": countries,
        "owners": [{"id": o["id"], "name": " ".join(filter(None, (o.get("firstName"), o.get("lastName")))) or o["email"]} for o in owners],
        "earlier": pick(k.sql_rows("Read earlier fixes", EARLIER_SQL, [ids]), ("kind", "id", "field", "from", "to", "on")),
        "known": pick(k.sql_rows("Read known issues", KNOWN_SQL, [ids]), ("kind", "id", "field", "issue")), "rules": k.setting("RULES", RULES)}


# Decide. Each check gives (new value, rule) or (None, issue).

def find_country(value, countries): return next((c for c in countries if tidy(value).lower() in c["names"]), None)


def phone(value, home, countries):
    """Writes a number as + and digits when the country is certain. Anything else goes to a person."""
    text = tidy(value)
    if re.search(r"(ext\.?|x|#) ?[0-9]+$", text, re.I): return None, "has an extension"
    if re.search(r"[a-z]", text, re.I | re.A): return None, "contains letters"
    fits = lambda c, rest: c["min"] <= len(rest) <= c["max"]
    only = lambda s: re.sub(r"[^0-9]", "", s)
    digits = only(text)
    if text.startswith("+") or digits.startswith("00"):
        digits = only(text.replace("(0)", "", 1)) if text.startswith("+") else digits[2:]
        matches = [c for c in countries if digits.startswith(c["dial"])]
        if not matches: return None, "has an unknown country code"
        return (f"+{digits}", "international format") if any(fits(c, digits[len(c["dial"]):]) for c in matches) else (None, "has the wrong number of digits")
    if not home: return None, "has no country code, and the country is not known"
    local = digits.removeprefix(home["trunk"])
    if fits(home, local): return f"+{home['dial']}{local}", f"country code of {home['name']}"
    if digits.startswith(home["dial"]) and fits(home, digits[len(home["dial"]):]): return f"+{digits}", "international format"
    return None, f"has the wrong number of digits for {home['name']}"


def domain(value, rules):
    host = re.split(r"[/?#]", re.sub(r"^https?://", "", tidy(value).lower()))[0].removeprefix("www.").removesuffix(".")
    if not re.fullmatch(r"[a-z0-9-]+(\.[a-z0-9-]+)+", host): return None, "is not a web domain"
    return (None, "is a free mail domain") if host in rules["freeDomains"] else (host, "domain only")


def email(value, rules):
    text = tidy(value)
    if not re.fullmatch(r"[^\s@]+@[^\s@.]+(\.[^\s@.]+)+", text): return None, "is not a valid address"
    typo = rules["domainTypos"].get(text.split("@")[1].lower())
    return (None, f"looks like a typing mistake for {typo}") if typo else (text, "extra spaces")


def check(field, value, record, data):
    countries, rules = data["countries"], data["rules"]
    if field == "phone": return phone(value, find_country(record["values"]["country"], countries), countries)
    if field == "domain": return domain(value, rules)
    if field == "email": return email(value, rules)
    if field == "country":
        c = find_country(value, countries)
        return (c["name"], "one spelling for each country") if c else (None, "is not in the country table")
    text = tidy(value)
    capitals = field != "name" and len(text) > 3 and text == text.upper() and text != text.lower()
    return (None, "is written in capitals") if capitals and text == value else (text, "extra spaces")


def link(r, rules):
    v, company = r["values"], r["kind"] == "companies"
    label = tidy(v["name"] if company else f"{v['firstname']} {v['lastname']}") or tidy(v["domain"] if company else v["email"]) or "no name"
    return f"<https://app.hubspot.com/contacts/{rules['portalId']}/record/{'0-2' if company else '0-1'}/{r['id']}|{safe(label)}>"


def key(x): return x["kind"], x["id"], x["field"]


def run(data):
    rules, known, records = data["rules"], data["known"], data["records"]
    day = lambda d: date.fromisoformat(d[:10]).toordinal()
    names = {o["id"]: o["name"] for o in data["owners"]}
    owner = lambda r: r["ownerId"] if r["ownerId"] in names else None
    earlier = {key(e): e for e in reversed(data["earlier"])}
    known_keys = {(*key(i), i["issue"]) for i in known}
    fixes, issues, conflicts, filled = [], [], [], {}

    for r in records:
        for field, value in r["values"].items():
            base = {"kind": r["kind"], "id": r["id"], "field": field}
            text = tidy(value)
            report = lambda issue, r=r, base=base, text=text: issues.append({**base, "issue": issue, "ownerId": owner(r), "line": f"• {link(r, rules)}: {base['field']}" + (f' "{safe(text)}"' if text else "") + f" {issue}."})
            if not text:
                if field in rules["required"].get(r["stage"], {}).get(r["kind"], []): report(f"is missing for this {r['stage']}")
                continue
            place = f"{r['kind']} {field}"
            filled[place] = filled.get(place, 0) + 1
            new, why = check(field, value, r, data)
            if new is None: report(why)
            elif new != value:
                before = earlier.get(key(base))
                if before and before["from"] == value and before["to"] == new and day(data["now"]) - day(before["on"]) <= rules["conflictDays"]:
                    issue = "was changed back"
                    if (*key(base), issue) not in known_keys: conflicts.append({**base, "issue": issue, "line": f'• {link(r, rules)}: {field} went from "{safe(new)}" back to "{safe(value)}".'})
                    issues.append({**base, "issue": issue, "conflict": True})
                else: fixes.append({**base, "from": value, "to": new, "rule": why})

    # Two companies in this batch that end up with one domain are probably duplicates.
    domains = {}
    for r in records:
        host = domain(r["values"]["domain"], rules)[0] if r["kind"] == "companies" else None
        if host in domains:
            issue = f"is the same as in company {domains[host]}"
            issues.append({"kind": r["kind"], "id": r["id"], "field": "domain", "issue": issue, "ownerId": owner(r), "line": f'• {link(r, rules)}: domain "{host}" {issue}.'})
        elif host: domains[host] = r["id"]

    fresh = [i for i in issues if (*key(i), i["issue"]) not in known_keys]
    people = [i for i in fresh if not i.get("conflict")]
    messages = []
    for who in sorted({i["ownerId"] for i in people}, key=lambda i: (i is None, i or "")):
        lines = [i["line"] for i in people if i["ownerId"] == who]
        more = len(lines) - rules["maxPerOwner"]
        messages.append({"ownerId": who, "text": "\n".join([f"*{'No active owner' if who is None else safe(names[who])}*: {count(len(lines), 'field')} to check in HubSpot", *lines[:rules["maxPerOwner"]], *([f"and {more} more"] if more > 0 else [])])})

    # A sudden wave of changes points to a bad import or a bad rule, so a person looks first.
    per_field = {}
    for f in fixes: per_field.setdefault(f"{f['kind']} {f['field']}", []).append(f)
    waves = [p for p, rows in per_field.items() if filled[p] >= rules["minForShare"] and len(rows) / filled[p] * 100 > rules["maxSharePct"]]
    hold = None
    if len(fixes) > rules["maxFixes"] or waves:
        why = f"Unusually many records would change in: {', '.join(waves)}." if waves else f"The limit is {rules['maxFixes']} a night."
        sample = lambda rows: "; ".join(f'"{safe(f["from"])}" to "{safe(f["to"])}"' for f in rows[:3])
        hold = "\n".join([f"*{count(len(fixes), 'automatic change')} on hold.* {why}", *(f"• {p}: {len(rows)} of {filled[p]}, for example {sample(rows)}" for p, rows in per_field.items()), "", "Write them?"])
    seen, current = {(r["kind"], r["id"]) for r in records}, {(*key(i), i["issue"]) for i in issues}
    return {"fixes": fixes, "conflicts": conflicts, "newIssues": [{f: i[f] for f in ("kind", "id", "field", "issue")} for i in fresh], "messages": messages, "hold": hold,
            "solved": [i for i in known if (i["kind"], i["id"]) in seen and (*key(i), i["issue"]) not in current]}


# Act

def write_fixes(k, now, fixes):
    """Writes only the fields that still hold the value that was checked. Returns how many."""
    batches, current = [], {}
    for kind in FIELDS:
        mine = [f for f in fixes if f["kind"] == kind]
        ids, props = list(dict.fromkeys(f["id"] for f in mine)), list(dict.fromkeys(f["field"] for f in mine))
        for start in range(0, len(ids), 100):
            batch = [{"id": i} for i in ids[start:start + 100]]
            found = k.fetch("Read current values", "POST", f"{HUBSPOT}/objects/2026-09/{kind}/batch/read", body={"properties": props, "inputs": batch}, auth=AUTH, item=len(batches))["results"]
            current |= {(kind, str(r["id"])): r["properties"] for r in found}
            batches.append((kind, batch))
    keep = [f for f in fixes if current.get((f["kind"], f["id"]), {}).get(f["field"]) == f["from"]]
    k.sql_write("Record the fixes", FIXES_SQL, [compact(keep), now])  # old values are saved before anything is written
    for kind, batch in batches:
        inputs = [{"id": i["id"], "properties": {f["field"]: f["to"] for f in keep if f["kind"] == kind and f["id"] == i["id"]}} for i in batch]
        inputs = [i for i in inputs if i["properties"]]
        if inputs: k.send("Write the fixes", "POST", f"{HUBSPOT}/objects/2026-09/{kind}/batch/update", {"inputs": inputs}, auth=AUTH)
    return len(keep)


def act(k, data, out):
    channel, admins, written = k.setting("CHANNEL", "#crm-quality"), k.setting("ADMIN_CHANNEL", "#revops"), 0
    if out["fixes"] and (not out["hold"] or k.approval("Ask the CRM admin", admins, out["hold"])): written = write_fixes(k, data["now"], out["fixes"])
    for m in out["messages"]: k.slack("Tell record owners", admins if m["ownerId"] is None else channel, m["text"])
    lines = []
    for c in out["conflicts"]:
        history = k.fetch("Read who changed it back", "GET", f"{HUBSPOT}/objects/2026-09/{c['kind']}/{c['id']}?propertiesWithHistory={c['field']}", auth=AUTH, item=len(lines))
        change = next(iter((history.get("propertiesWithHistory") or {}).get(c["field"]) or []), {})
        lines.append(f"{c['line']} Changed by {change.get('sourceType') or 'an unknown source'}" + (f" ({change['sourceId']})" if change.get("sourceId") else "") + (f" on {change['timestamp'][:10]}" if change.get("timestamp") else "") + ".")
    if lines: k.slack("Report conflicts", admins, "\n".join(["*Another tool or person undoes these fixes.* They are left alone until the source is corrected.", *lines]))
    k.sql_write("Save new issues", ISSUES_SQL, [compact(out["newIssues"])])
    k.sql_write("Clear solved issues", SOLVED_SQL, [compact(out["solved"])])
    k.sql_write("Save run", RUN_SQL, [data["until"], len(data["records"]), written, out["hold"] is not None, len(out["conflicts"])])  # last, so a failed run is repeated


if __name__ == "__main__":
    main(build_input, run, act)
