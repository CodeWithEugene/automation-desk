"""Daily quality checks for a KoboToolbox field survey. See ../README.md."""
import math
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

LOG = ["submissionId", "uuid", "enumerator", "household", "status", "reasons", "loggedAt"]
BACKCHECKS = ["submissionId", "uuid", "enumerator", "household", "cluster", "drawnAt", "result"]
RUNS = ["runAt", "submissions", "checked", "onHold", "queries", "backchecks", "readyToApprove"]
FIELDS = {"enumerator": "enumerator", "household": "household_id", "cluster": "cluster", "gps": "location",
          "answers": ["members", "water_source", "water_minutes", "litres_day", "treats_water", "toilet", "shared_toilet", "handwashing", "floor", "income"]}
RULES = {"maxAccuracyM": 25, "sameSpotM": 15, "sameSpotOthers": 2, "maxSameAnswers": 0.9, "minMinutes": 10, "shortShare": 0.5, "dayStart": 6, "dayEnd": 20, "maxZ": 3.5, "minValues": 20,
         "backcheckShare": 0.1, "answerDays": 3, "patternMin": 5, "patternShare": 0.4,
         "numbers": [{"field": "members", "min": 1, "max": 30}, {"field": "water_minutes", "min": 0, "max": 480}, {"field": "litres_day", "min": 1, "max": 2000}]}


# Collect

def text(v): return "" if v is None else (num(v) if isinstance(v, (int, float)) else str(v)).strip()


def number(v):
    try: n = float(text(v))
    except ValueError: return None
    return n if math.isfinite(n) else None


def point(v):
    """KoboToolbox stores a point as "latitude longitude altitude accuracy"."""
    p = [number(x) for x in text(v).split(" ")]
    return {"lat": p[0], "lon": p[1], "accuracy": p[3]} if len(p) == 4 and None not in p else None


def data_url(k): return f"{k.setting('KOBO_URL', 'https://kf.kobotoolbox.org')}/api/v2/assets/{k.setting('KOBO_ASSET_UID', 'YOUR_ASSET_UID')}/data/"


def build_input(k):
    sheet, fields, rules = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("FIELDS", FIELDS), k.setting("RULES", RULES)
    # KOBO_AUTH holds "Token " followed by the API token.
    page = k.fetch("Fetch submissions", "GET", data_url(k), query={"format": "json", "limit": "1000", "sort": '{"_id":-1}'}, auth="header:authorization:KOBO_AUTH")
    rows = lambda step, tab, key: [r for r in k.sheet_rows(step, sheet, tab) if r.get(key) not in (None, "")]
    submissions = [{
        "id": s["_id"], "uuid": s["_uuid"], "enumerator": text(s.get(fields["enumerator"])), "household": text(s.get(fields["household"])).upper(), "cluster": text(s.get(fields["cluster"])),
        "start": s.get("start"), "end": s.get("end"), "gps": point(s.get(fields["gps"])), "numbers": {n["field"]: number(s.get(n["field"])) for n in rules["numbers"]},
        "answers": [text(s.get(f)) for f in fields["answers"]], "status": (s.get("_validation_status") or {}).get("uid", "").replace("validation_status_", "")} for s in page["results"]]
    return {
        "now": k.now(), "submissions": sorted(submissions, key=lambda s: s["id"]),
        "clusters": [{"id": text(c["id"]), "lat": c["latitude"], "lon": c["longitude"], "radiusM": c["radiusM"], "target": c["target"]} for c in rows("Read clusters", "Clusters", "id")],
        "enumerators": [{"code": text(e["code"]), "name": e["name"], "email": e["email"]} for e in rows("Read enumerators", "Enumerators", "code")],
        "log": [{"submissionId": int(r["submissionId"]), "uuid": r["uuid"], "enumerator": text(r["enumerator"]), "status": r["status"], "loggedAt": r["loggedAt"]} for r in rows("Read check log", "Checks", "submissionId")],
        "backchecks": [{"submissionId": int(b["submissionId"]), "uuid": b["uuid"], "result": text(b["result"]).lower()} for b in rows("Read back-check results", "Backchecks", "submissionId")],
        "more": bool(page.get("next")), "settings": rules}


# Decide

def when(t): return datetime.fromisoformat(t)


def minutes(s): return (when(s["end"]) - when(s["start"])).total_seconds() / 60 if s["start"] and s["end"] else None


def median(values):
    s, m = sorted(values), len(values) // 2
    return s[m] if len(s) % 2 else (s[m - 1] + s[m]) / 2


def metres(a, b):
    rad = math.pi / 180
    h = math.sin((b["lat"] - a["lat"]) * rad / 2) ** 2 + math.cos(a["lat"] * rad) * math.cos(b["lat"] * rad) * math.sin((b["lon"] - a["lon"]) * rad / 2) ** 2
    return 12742000 * math.asin(math.sqrt(h))


def lot(s):
    """FNV-1a. Gives every submission a fixed lot number, so the back-check sample cannot be influenced and a rerun draws the same one."""
    h = 2166136261
    for byte in s.encode(): h = (h ^ byte) * 16777619 & 0xFFFFFFFF
    return h


def spread(values, cfg):
    """(median, median distance from it), or None when there are too few values to say what is normal."""
    if len(values) < cfg["minValues"]: return None
    mid = median(values)
    return mid, median([abs(v - mid) for v in values])


def check_place(s, mine, clusters, cfg):
    found, gps, cluster = [], s["gps"], next((c for c in clusters if c["id"] == s["cluster"]), None)
    if not cluster: found.append((True, f"cluster {s['cluster'] or '(empty)'} is not in the plan"))
    if not gps: return found + [(False, "there is no GPS point")]
    if gps["lat"] == 0 and gps["lon"] == 0: return found + [(True, "the GPS point is 0, 0")]
    if gps["accuracy"] > cfg["maxAccuracyM"]: found.append((False, f"GPS accuracy is {rnd(gps['accuracy'])} m (limit {num(cfg['maxAccuracyM'])} m)"))
    # The point may be off by its own accuracy, so only a clear miss counts.
    away = metres(cluster, gps) - gps["accuracy"] if cluster else 0
    if cluster and away > cluster["radiusM"]:
        found.append((True, f"the GPS point is {num(rnd(away / 1000, 1))} km or more from the centre of cluster {cluster['id']} (radius {num(rnd(cluster['radiusM'] / 1000, 1))} km)"))
    here = sum(1 for o in mine if o["gps"] and o["household"] != s["household"] and metres(o["gps"], gps) <= cfg["sameSpotM"])
    if here >= cfg["sameSpotOthers"]: found.append((False, f"{here} other households were interviewed within {num(cfg['sameSpotM'])} m of this point"))
    return found


def check_time(s, mine, usual, cfg):
    took = minutes(s)
    if took is None or took <= 0: return [(False, "start and end time do not make sense")]
    found, shortest, hour = [], max(cfg["minMinutes"], usual[0] * cfg["shortShare"]) if usual else cfg["minMinutes"], int(s["start"][11:13])
    if took < shortest: found.append((False, f"it took {rnd(took)} minutes (expected at least {rnd(shortest)})"))
    if hour < cfg["dayStart"] or hour >= cfg["dayEnd"]: found.append((False, f"it started at {s['start'][11:16]}"))
    clash = next((o for o in mine if minutes(o) is not None and when(o["start"]) < when(s["end"]) and when(s["start"]) < when(o["end"])), None)
    return found + ([(False, f"it overlaps in time with {clash['id']}")] if clash else [])


def inspect(s, everything, clusters, usual, cfg):
    """Findings as (serious, text)."""
    found = []
    others = [o for o in everything if o["id"] != s["id"] and o["status"] != "not_approved"]
    mine = [o for o in others if o["enumerator"] == s["enumerator"]]
    twins = [str(o["id"]) for o in others if o["household"] == s["household"]]
    if not s["household"]: found.append((True, "the household ID is empty"))
    elif twins: found.append((True, f"household {s['household']} was also submitted as {', '.join(twins)}"))
    same, total = lambda o: sum(a == b for a, b in zip(s["answers"], o["answers"])), len(s["answers"])
    copy = next((o for o in mine if o["household"] != s["household"] and total and same(o) / total >= cfg["maxSameAnswers"]), None)
    if copy: found.append((True, f"{same(copy)} of {total} answers are the same as in {copy['id']}"))

    found += check_place(s, mine, clusters, cfg) + check_time(s, mine, usual["duration"], cfg)
    for n in cfg["numbers"]:
        v, normal = s["numbers"][n["field"]], usual[n["field"]]
        if v is None: found.append((False, f"{n['field']} is empty"))
        elif not n["min"] <= v <= n["max"]: found.append((False, f"{n['field']} is {num(v)} (possible: {num(n['min'])} to {num(n['max'])})"))
        elif normal and normal[1] > 0 and abs(0.6745 * (v - normal[0]) / normal[1]) > cfg["maxZ"]: found.append((False, f"{n['field']} is {num(v)}, while {num(normal[0])} is usual"))
    return found


def run(data):
    now, cfg, submissions, clusters, log = data["now"], data["settings"], data["submissions"], data["clusters"], data["log"]
    rows, approve, hold, waiting, fresh, clean, asked, sample = [], [], [], [], [], [], [], []
    note = lambda s, status, reasons: rows.append(dict(zip(LOG, (s["id"], s["uuid"], s["enumerator"], s["household"], status, reasons, now))))
    for s in submissions:
        if s["status"] in ("approved", "not_approved"): continue
        # An edit in KoboToolbox gives a submission a new uuid, so it is checked again.
        last_of = lambda entries, ident=(s["id"], s["uuid"]): next((e for e in reversed(entries) if (e["submissionId"], e["uuid"]) == ident), None)
        last, result = last_of(log), (last_of(data["backchecks"]) or {"result": ""})["result"]
        if not last: fresh.append(s)
        elif last["status"] == "clean" or (last["status"] == "backcheck" and result == "ok"): approve.append(s)
        elif last["status"] == "backcheck" and result == "mismatch": hold.append(s); note(s, "hold", "the back-check did not match")
        else: waiting.append((s, last))

    usual = {"duration": spread([m for m in map(minutes, submissions) if m is not None and m > 0], cfg),
             **{n["field"]: spread([v for s in submissions if (v := s["numbers"][n["field"]]) is not None], cfg) for n in cfg["numbers"]}}
    for s in fresh:
        found = inspect(s, submissions, clusters, usual, cfg)
        if not found: clean.append(s); continue
        # Serious findings put a submission on hold. Two minor ones do the same, and one asks the enumerator.
        status, reasons = "hold" if len(found) > 1 or found[0][0] else "query", "; ".join(t for _, t in found)
        if status == "hold": hold.append(s)
        asked.append((s, status, reasons))
        note(s, status, reasons)

    # A tenth of each enumerator's clean interviews, and at least one, are repeated by a supervisor.
    people = sorted({s["enumerator"] for s in fresh})
    for code in people:
        mine = sorted((s for s in clean if s["enumerator"] == code), key=lambda s: lot(s["uuid"]))
        before = [r["status"] for r in log if r["enumerator"] == code and r["status"] in ("clean", "backcheck")]
        need = max(0, math.ceil((len(before) + len(mine)) * cfg["backcheckShare"]) - before.count("backcheck"))
        for s in mine[:need]: sample.append(s); note(s, "backcheck", "drawn for a back-check")
        for s in mine[need:]: approve.append(s); note(s, "clean", "")

    person = {e["code"]: e for e in data["enumerators"]}
    name = lambda code: person[code]["name"] if code in person else code
    messages, patterns = [], []
    for code in people:
        mine = [(s, reasons) for s, _, reasons in asked if s["enumerator"] == code]
        total = sum(s["enumerator"] == code for s in fresh)
        if mine and code in person:
            messages.append({"to": person[code]["email"], "subject": f"{len(mine)} interview(s) need your attention", "text": "\n".join([f"Hello {name(code)},", "",
                "Please look at these interviews. Correct the form in KoboToolbox if something is wrong, or reply with an explanation if it is right.", "",
                *(f"- {s['id']}, household {s['household'] or '(empty)'}: {reasons}" for s, reasons in mine)])})
        if total >= cfg["patternMin"] and len(mine) / total >= cfg["patternShare"]: patterns.append(f"- {name(code)}: {len(mine)} of {total} interviews flagged today")
    late = [(s, last, days) for s, last in waiting if (days := (when(now) - when(last["loggedAt"])).days) >= cfg["answerDays"]]
    strangers, queries = [code for code in people if code not in person], sum(status == "query" for _, status, _ in asked)
    approved = lambda c: sum(s["cluster"] == c["id"] and s["status"] == "approved" for s in submissions)

    summary = [f"Survey check: {len(fresh)} new, {len(hold)} on hold, {queries} with a question, {len(sample)} for back-check, {len(approve)} ready to approve.",
               *(f"- Cluster {c['id']}: {approved(c)} of {num(c['target'])} approved" for c in clusters)]
    if strangers: summary.append(f"Unknown enumerator code: {', '.join(c or '(empty)' for c in strangers)}. Add it to the Enumerators tab.")
    if data["more"]: summary.append(f"Only the latest {len(submissions)} submissions were compared. Older ones were not checked for duplicates.")
    manager = ["Many flags for one person. Talk to them before you draw a conclusion, because terrain, phones and training also cause flags.", *patterns] if patterns else []
    if late:
        manager += [f"Without an answer for {num(cfg['answerDays'])} days or more:",
                    *(f"- {s['id']}, {name(s['enumerator'])}, {'back-check' if last['status'] == 'backcheck' else last['status']}: {days} days" for s, last, days in late)]
    return {
        "rows": rows, "holdIds": [s["id"] for s in hold], "approveIds": [s["id"] for s in approve], "messages": messages,
        "backchecks": [dict(zip(BACKCHECKS, (s["id"], s["uuid"], s["enumerator"], s["household"], s["cluster"], now, ""))) for s in sample],
        "summary": "\n".join(summary), "managerText": "\n".join(manager),
        "question": f"{len(approve)} interview(s) passed every check. Approve them in KoboToolbox?\n{', '.join(str(s['id']) for s in approve)}" if approve else "",
        "run": dict(zip(RUNS, (now, len(submissions), len(fresh), len(hold), queries, len(sample), len(approve)))),
    }


# Act

def set_status(k, step, ids, status):
    """Never call this with an empty list: the KoboToolbox back end treats a missing selection as every submission."""
    k.send(step, "PATCH", data_url(k) + "validation_statuses/", {"payload": {"submission_ids": ids, "validation_status.uid": f"validation_status_{status}"}}, auth="header:authorization:KOBO_AUTH")


def act(k, _data, out):
    sheet, channel = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("TEAM_CHANNEL", "#field-team")
    if out["holdIds"]: set_status(k, "Set on hold", out["holdIds"], "on_hold")
    k.sheet_append("Append to check log", sheet, "Checks", LOG, out["rows"])  # after the hold, so a failed call is repeated tomorrow
    for m in out["messages"]: k.gmail("Email the enumerator", m["to"], m["subject"], m["text"])
    k.sheet_append("Queue the back-check", sheet, "Backchecks", BACKCHECKS, out["backchecks"])
    k.slack("Post the summary", channel, out["summary"])
    if out["managerText"]: k.gmail("Email the survey manager", k.setting("SURVEY_MANAGER", "survey-manager@example.com"), "Survey quality needs your attention", out["managerText"])
    k.sheet_append("Log the run", sheet, "Runs", RUNS, [out["run"]])
    if not out["approveIds"]: return
    count = len(out["approveIds"])
    if k.approval("Ask the supervisor", channel, out["question"]):
        set_status(k, "Approve in KoboToolbox", out["approveIds"], "approved")
        k.slack("Say it is approved", channel, f"{count} interview(s) are approved in KoboToolbox.")
    else:
        k.slack("Say nothing was approved", channel, f"{count} interview(s) stay unapproved. They are proposed again tomorrow unless you set a status in KoboToolbox.")


if __name__ == "__main__":
    main(build_input, run, act)
