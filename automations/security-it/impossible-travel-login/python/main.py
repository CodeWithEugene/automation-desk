"""Watch Okta session starts for impossible travel, ask the owner, and end sessions when warranted. See ../README.md."""
import json
import math
import sys
from datetime import datetime, timedelta
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

AUTH = "header:Authorization:OKTA_AUTH_HEADER"
SLACK = "bearer:SLACK_BOT_TOKEN"
READ_LOCATIONS = ('SELECT user_id AS "userId", lat, lon, country, city, at, devices, countries FROM signin_state '
                  "WHERE at < $1 ORDER BY user_id")
READ_CASES = ('SELECT case_id AS "caseId", user_id AS "userId", login, status, opened_at AS "openedAt", detail FROM travel_cases '
              "WHERE status = 'asked' OR opened_at > $1::timestamptz - interval '7 days' ORDER BY case_id")
SAVE_CASE = ("INSERT INTO travel_cases (case_id, user_id, login, status, opened_at, detail) VALUES ($1, $2, $3, $4, $5, $6) "
             "ON CONFLICT (case_id) DO UPDATE SET status = $4 RETURNING case_id")
SAVE_LOCATION = ("INSERT INTO signin_state (user_id, lat, lon, country, city, at, devices, countries) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) "
                 "ON CONFLICT (user_id) DO UPDATE SET lat = $2, lon = $3, country = $4, city = $5, at = $6, devices = $7, countries = $8 RETURNING user_id")
STATUS = {"contain": "contained", "ask": "asked", "held": "held", "clear": "cleared", "note": "noted"}
STEP = {"contain": "Record containment", "ask": "Record question", "held": "Record held", "clear": "Record quietly", "note": "Record quietly"}


def parse(t): return datetime.fromisoformat(str(t).replace("Z", "+00:00"))


def iso(t): return parse(t).strftime("%Y-%m-%dT%H:%M:%S.") + f"{parse(t).microsecond // 1000:03d}Z"


def compact(value): return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def settings(k):
    names = {"minKm": ("MIN_KM", 500), "maxKmh": ("MAX_KMH", 900), "containPoints": ("CONTAIN_POINTS", 3), "askMinutes": ("ASK_MINUTES", 30),
             "quietHours": ("QUIET_HOURS", 24), "maxContain": ("MAX_CONTAIN", 5), "corporateAsns": ("CORPORATE_ASNS", [64500]),
             "privileged": ("PRIVILEGED_LOGINS", ["root.admin@example.com"]), "formUrl": ("FORM_URL", "https://forms.example.com/signin-check")}
    return {name: k.setting(env, default) for name, (env, default) in names.items()}


# Collect

def event(e):
    geo = (e.get("client") or {}).get("geographicalContext") or {}
    point = geo.get("geolocation") or {}
    security = e.get("securityContext") or {}
    return {"id": e["uuid"], "userId": e["actor"]["id"], "login": e["actor"].get("alternateId"), "at": iso(e["published"]),
            "result": (e.get("outcome") or {}).get("result") or "", "country": geo.get("country") or "", "city": geo.get("city") or "",
            "lat": point.get("lat"), "lon": point.get("lon"), "asn": security.get("asNumber"), "proxy": security.get("isProxy") is True,
            "device": ((e.get("debugContext") or {}).get("debugData") or {}).get("dtHash") or ""}


def build_input(k):
    now, cfg = k.now(), settings(k)
    since = (parse(now) - timedelta(minutes=k.setting("LOOKBACK_MINUTES", 20))).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    state = [r for r in k.sql_rows("Read last locations", READ_LOCATIONS, [now]) if r.get("userId")]
    cases = [c for c in k.sql_rows("Read open cases", READ_CASES, [now]) if c.get("caseId")]
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    answers = [a for a in k.sheet_rows("Read answers", sheet, "Answers") if a.get("caseId")]
    travel = [t for t in k.sheet_rows("Read travel notices", sheet, "Travel") if t.get("email")]
    logs = k.fetch("Fetch sign-ins", "GET", k.setting("OKTA_URL", "https://example.okta.com") + "/api/v1/logs", auth=AUTH,
                   query={"filter": 'eventType eq "user.session.start"', "since": since, "sortOrder": "ASCENDING", "limit": "1000"})
    logs = logs["body"] if isinstance(logs, dict) else logs
    if not isinstance(logs, list): raise SystemExit("The sign-in log could not be read")
    return {"now": now, "events": [event(e) for e in logs],
            "state": [{**{n: r.get(n) for n in ("userId", "lat", "lon", "country", "city", "devices", "countries")}, "at": iso(r["at"])} for r in state],
            "cases": [{**{n: c.get(n) for n in ("caseId", "userId", "login", "status", "detail")}, "openedAt": iso(c["openedAt"])} for c in cases],
            "answers": [{n: a.get(n) for n in ("caseId", "email", "answer")} for a in answers],
            "travel": [{n: t.get(n) for n in ("email", "country", "from", "to")} for t in travel],
            "truncated": len(logs) >= 1000, "settings": cfg}


# Decide

def minutes(start, end): return (parse(end) - parse(start)).total_seconds() / 60


def place(e): return f"{e.get('city') or 'unknown city'}, {e.get('country') or 'unknown country'}"


def distance(a, b):
    """Great-circle distance in kilometres."""
    rad = math.radians
    h = math.sin(rad(b["lat"] - a["lat"]) / 2) ** 2 + math.cos(rad(a["lat"])) * math.cos(rad(b["lat"])) * math.sin(rad(b["lon"] - a["lon"]) / 2) ** 2
    return 2 * 6371 * math.asin(min(1.0, math.sqrt(h)))


def add(values, value): return [*values, value][-20:] if value and value not in values else values


def learn(row, e, moved):
    where = {n: e[n] for n in ("lat", "lon", "country", "city", "at")} if moved else {}
    return {**row, **where, "devices": add(row["devices"], e["device"]), "countries": add(row["countries"], e["country"])}


def whole(x): return math.floor(x + 0.5)


def assess(data, rows, changed):
    """Compare each new sign-in with the last trusted place and keep the worst finding per account."""
    cfg, found = data["settings"], {}
    privileged_logins = [p.lower() for p in cfg["privileged"]]
    for e in sorted(data["events"], key=lambda x: (x["userId"], x["at"], x["id"])):
        if e["result"] != "SUCCESS" or e["lat"] is None or e["lon"] is None: continue
        user, prev = e["userId"], rows.get(e["userId"])
        if not prev:
            rows[user] = learn({"userId": user, "devices": [], "countries": []}, e, True)
            changed.add(user)
            continue
        if e["at"] <= prev["at"]: continue
        # Office and company VPN exits say nothing about where the person is.
        if e["asn"] in cfg["corporateAsns"]:
            rows[user] = learn(prev, e, False)
            changed.add(user)
            continue
        km, gap = distance(prev, e), minutes(prev["at"], e["at"])
        if km < cfg["minKm"] or km <= cfg["maxKmh"] * gap / 60:
            rows[user] = learn(prev, e, True)
            changed.add(user)
            continue
        # A flagged sign-in is not learned, so the next one is still compared with the last trusted place.
        new_device = not e["device"] or e["device"] not in prev["devices"]
        new_country = e["country"] not in prev["countries"]
        privileged = str(e["login"] or "").lower() in privileged_logins
        points = 2 * new_device + new_country + e["proxy"] + privileged
        flags = [(new_device, "new device"), (new_country, "new country"), (e["proxy"], "proxy or anonymiser"), (privileged, "privileged account")]
        why = ", ".join(text for on, text in flags if on)
        day = e["at"][:10]
        notice = any(str(t["email"]).lower() == str(e["login"] or "").lower() and t["country"] == e["country"] and t["from"] <= day <= t["to"] for t in data["travel"])
        level = 0 if notice or points == 0 else 2 if points >= cfg["containPoints"] else 1
        hit = {"level": level, "points": points, "e": e, "km": whole(km), "gap": whole(gap), "from": place(prev),
               "why": "travel notice on file" if notice else why or "known device in a known country"}
        best = found.get(user)
        if not best or (level, points) > (best["level"], best["points"]): found[user] = hit
    return found


def run(data):
    now, cfg = data["now"], data["settings"]
    rows = {r["userId"]: r for r in data["state"]}
    changed, actions = set(), []

    def act_on(kind, c, reason, text):
        actions.append({"kind": kind, **{n: c[n] for n in ("caseId", "userId", "login", "openedAt", "detail")}, "reason": reason, "text": text})

    # Questions already out: an answer from the account's owner, or silence.
    for c in sorted(data["cases"], key=lambda x: x["caseId"]):
        if c["status"] != "asked": continue
        said = [str(a["answer"] or "").lower().strip() for a in data["answers"] if a["caseId"] == c["caseId"] and str(a["email"] or "").lower() == c["login"].lower()]
        if "no" in said: act_on("contain", c, "the owner says it was not them", "")
        elif "yes" in said:
            act_on("clear", c, "the owner confirmed it", "")
            row = rows.get(c["userId"])
            if row and c["detail"]["at"] > row["at"]:
                rows[c["userId"]] = learn(row, c["detail"], True)
                changed.add(c["userId"])
        elif minutes(c["openedAt"], now) >= cfg["askMinutes"]: act_on("contain", c, f"no answer in {cfg['askMinutes']} minutes", "")

    busy = {c["userId"] for c in data["cases"] if c["status"] in ("asked", "contained", "held") and minutes(c["openedAt"], now) < cfg["quietHours"] * 60}
    for user, h in assess(data, rows, changed).items():
        e = h["e"]
        if h["level"] > 0 and user in busy: continue
        c = {"caseId": f"{user}:{e['id']}", "userId": user, "login": e["login"], "openedAt": now,
             "detail": {n: e[n] for n in ("at", "lat", "lon", "country", "city", "device")}}
        reason = f"{place(e)} is {h['km']} km from {h['from']} after {h['gap']} minute(s): {h['why']}"
        if h["level"] == 2: act_on("contain", c, reason, "")
        elif h["level"] == 1:
            act_on("ask", c, reason, f"Was this you? A sign-in to your account from {place(e)} at {e['at']} came {h['gap']} minute(s) after one from {h['from']}. "
                   f"Answer within {cfg['askMinutes']} minutes: {cfg['formUrl']}?caseId={quote(c['caseId'], safe=chr(39) + '!()*')}")
        else: act_on("note", c, reason, "")

    # Many containments at once usually means a location database or VPN change, not many takeovers.
    contain = [a for a in actions if a["kind"] == "contain"]
    held = len(contain) > cfg["maxContain"]
    for a in contain:
        a["kind"] = "held" if held else "contain"
        a["text"] = (f":warning: Sessions NOT ended for {a['login']}: {len(contain)} accounts in one run is over the limit of {cfg['maxContain']}. {a['reason']}"
                     if held else f":rotating_light: Sessions ended for {a['login']}: {a['reason']}")

    def count(kind): return sum(a["kind"] == kind for a in actions)

    return {"actions": actions, "state": [rows[u] for u in sorted(changed)],
            "alert": "The sign-in query returned 1000 events, so some were not checked. Shorten the schedule." if data["truncated"] else "",
            "summary": f"{len(data['events'])} sign-in(s): {count('contain')} contained, {count('held')} held, {count('ask')} asked, {count('clear')} cleared, {count('note')} noted."}


# Act

def act(k, _data, out):
    okta = k.setting("OKTA_URL", "https://example.okta.com")
    channel = k.setting("SECURITY_CHANNEL", "#security")
    asked = 0
    for a in out["actions"]:
        if a["kind"] == "contain":
            k.send("End their sessions", "DELETE", f"{okta}/api/v1/users/{quote(a['userId'], safe='')}/sessions?oauthTokens=true", auth=AUTH)
            k.send("Open incident", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
                "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                "summary": f"Possible account takeover: {a['login']}", "description": a["reason"]}})
            k.slack("Tell security", channel, a["text"])
        elif a["kind"] == "ask":
            found = k.fetch("Find them on Slack", "GET", "https://slack.com/api/users.lookupByEmail", query={"email": a["login"]}, auth=SLACK, item=asked)
            asked += 1
            if found.get("ok") is True: k.send("Ask them", "POST", "https://slack.com/api/chat.postMessage", {"channel": found["user"]["id"], "text": a["text"]}, auth=SLACK)
            else: k.slack("Cannot ask them", channel, f"Could not reach {a['login']} on Slack to confirm a sign-in: {a['reason']}")
        elif a["kind"] == "held": k.slack("Page security", channel, a["text"])
        k.sql_write(STEP[a["kind"]], SAVE_CASE, [a["caseId"], a["userId"], a["login"], STATUS[a["kind"]], a["openedAt"], compact(a["detail"])])
    if out["actions"] or out["alert"]: k.slack("Post the run summary", channel, out["summary"] + ("\n" + out["alert"] if out["alert"] else ""))
    for r in out["state"]:
        k.sql_write("Save location", SAVE_LOCATION, [r["userId"], r["lat"], r["lon"], r["country"], r["city"], r["at"], compact(r["devices"]), compact(r["countries"])])


if __name__ == "__main__":
    main(build_input, run, act)
