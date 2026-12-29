"""Pulse survey digest with small-group anonymity. See ../README.md."""
import json
import math
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

HISTORY_COLUMNS = ["wave", "unit", "favourablePct", "enps"]
ACTION_COLUMNS = ["wave", "team", "owner", "favourablePct", "change", "status"]
RUN_COLUMNS = ["wave", "status", "loggedAt"]
SYSTEM = ("You group anonymous staff survey comments into themes. Use only the comments given. For each theme, give a short label and copy exact "
          "substrings from the comments that support it, one per comment. Never guess who wrote a comment or name a person or team.")
SCHEMA = {"type": "object", "additionalProperties": False, "required": ["themes"], "properties": {"themes": {"type": "array", "items": {
    "type": "object", "additionalProperties": False, "required": ["theme", "quotes"], "properties": {"theme": {"type": "string"}, "quotes": {"type": "array", "items": {"type": "string"}}}}}}}


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def whole(v): return v if isinstance(v, int) and not isinstance(v, bool) else None


# Collect

def scrub(text, names):
    """Remove contact details, long numbers and known names before a comment leaves the sheet."""
    out = []
    for word in text.split():
        core = re.split("['’]", re.sub(r"^[\W_]+|[\W_]+$", "", word).lower())[0]
        if "@" in word: out.append("[contact]")
        elif sum(c in "0123456789" for c in word) >= 3: out.append("[number]")
        elif core in names: out.append("[name]")
        else: out.append(word)
    return " ".join(out)


def build_input(k):
    now = k.now()
    settings = {"minGroup": k.setting("MIN_GROUP", 5), "commentMin": k.setting("COMMENT_MIN", 8), "themeMin": k.setting("THEME_MIN", 3),
                "targetRatePct": k.setting("TARGET_RATE_PCT", 60), "dropPoints": k.setting("DROP_POINTS", 10)}
    runs = k.sheet_rows("Read past runs", sheet(k), "Runs")
    plan = max((r for r in runs if r.get("status") == "planned"), key=lambda r: r["wave"], default=None)
    if not plan: raise SystemExit("Add a row with status planned, a wave and closesOn to the Runs tab")
    wave, closes = plan["wave"], plan["closesOn"]
    if any(r.get("wave") == wave and r.get("status") == "published" for r in runs): k.stop(f"{wave} is already published")
    rows = k.sheet_rows("Read responses", sheet(k), "Responses")
    teams = k.sheet_rows("Read teams", sheet(k), "Teams")
    people = k.sheet_rows("Read staff names", sheet(k), "People")
    history = k.sheet_rows("Read history", sheet(k), "History")
    latest = {}
    for i, r in enumerate(x for x in rows if x.get("wave") == wave):
        key = str(r.get("token") or f"row{i}")
        if key not in latest or str(r.get("submittedAt")) >= str(latest[key].get("submittedAt")): latest[key] = r
    names = {part.lower() for p in people for part in str(p.get("name") or "").split() if len(part) > 1}
    comments = sorted(filter(None, (scrub(str(r.get("comment") or ""), names) for r in latest.values())))
    themes, error = [], None
    if now[:10] > closes and len(comments) >= settings["commentMin"]:
        answer = k.claude("Find themes", SYSTEM, "Comments:\n" + json.dumps(comments, ensure_ascii=False, separators=(",", ":")), SCHEMA)
        themes, error = answer.get("themes"), answer.get("error")
    return {
        "now": now, "wave": wave, "closesOn": closes,
        "teams": [{"team": t["team"], "department": t["department"], "managerEmail": t["managerEmail"], "invited": t["invited"]} for t in teams if t.get("team")],
        "responses": [{"team": r.get("team"), "scores": [whole(r.get(q)) for q in ("q1", "q2", "q3")], "enps": whole(r.get("enps"))} for r in latest.values()],
        "comments": comments, "themes": themes, "themesError": error,
        "history": [{c: h.get(c) for c in HISTORY_COLUMNS[:3]} for h in history if h.get("wave")],
        "settings": settings}


# Decide

def pct(part, total): return math.floor(100 * part / total + sys.float_info.epsilon + 0.5) if total else None


def figures(rows, invited, minimum):
    answers = [v for r in rows for v in r["scores"] if v is not None and 1 <= v <= 5]
    enps = [r["enps"] for r in rows if r["enps"] is not None and 0 <= r["enps"] <= 10]
    net = sum(v >= 9 for v in enps) - sum(v <= 6 for v in enps)
    return {"favourablePct": pct(sum(v >= 4 for v in answers), len(answers)), "enps": pct(net, len(enps)) if len(enps) >= minimum else None,
            "participationPct": pct(len(rows), invited)}


def protect(units, minimum):
    """Hide one more group when the hidden ones add up to fewer than the minimum, so that total minus shown reveals nobody."""
    hidden = sum(u["n"] for u in units if not u["shown"])
    for u in sorted((u for u in units if u["shown"]), key=lambda u: (u["n"], u["name"])):
        if hidden == 0 or hidden >= minimum: break
        u["shown"] = False
        hidden += u["n"]


def signed(v): return f"+{v}" if v > 0 else str(v)


def line(r):
    if not r["shown"]: return f"{r['name']}: not shown, too few responses"
    change = "" if r["change"] is None else f" ({signed(r['change'])})"
    return f"{r['name']}: {r['favourablePct']}% favourable{change}, eNPS {'n/a' if r['enps'] is None else r['enps']}, {r['participationPct']}% answered"


def run(data):
    cfg, wave = data["settings"], data["wave"]
    minimum = cfg["minGroup"]
    out = {"status": "open", "wave": wave, "reminders": [], "company": None, "departments": [], "teams": [], "themes": [], "themesNote": None,
           "digest": None, "managerNotes": [], "actions": [], "history": []}
    units = []
    for t in data["teams"]:
        rows = [r for r in data["responses"] if r["team"] == t["team"]]
        units.append({"name": t["team"], "department": t["department"], "managerEmail": t["managerEmail"], "invited": t["invited"],
                      "rows": rows, "n": len(rows), "shown": len(rows) >= minimum})

    if data["now"][:10] <= data["closesOn"]:
        # Only participation is mentioned, and never for a team small enough for a manager to count who is left.
        out["reminders"] = [{"team": u["name"], "to": u["managerEmail"], "subject": f"Pulse survey {wave}: please remind your team",
                             "text": f"The survey closes on {data['closesOn']}. Participation in {u['name']} is below {cfg['targetRatePct']}%. Please remind everyone, and do not ask who has answered."}
                            for u in units if u["invited"] >= minimum and u["n"] * 100 < cfg["targetRatePct"] * u["invited"]]
        return out

    known = [r for u in units for r in u["rows"]]
    if len(known) < minimum: return {**out, "status": "hold"}
    out["status"] = "review"

    departments = []
    for name in sorted({u["department"] for u in units}):
        members = [u for u in units if u["department"] == name]
        protect(members, minimum)
        n = sum(u["n"] for u in members)
        departments.append({"name": name, "members": members, "n": n, "shown": n >= minimum, "invited": sum(u["invited"] for u in members),
                            "rows": [r for u in members for r in u["rows"]]})
    protect(departments, minimum)
    for d in departments:
        if not d["shown"]:
            for u in d["members"]: u["shown"] = False

    earlier = [h for h in data["history"] if h["wave"] < wave]
    last = max((h["wave"] for h in earlier), default=None)

    def report(unit, name, rows, invited, shown):
        if not shown: return {"name": name, "shown": False, "favourablePct": None, "enps": None, "participationPct": None, "change": None}
        f = figures(rows, invited, minimum)
        out["history"].append({"wave": wave, "unit": unit, "favourablePct": f["favourablePct"], "enps": f["enps"]})
        before = next((h for h in earlier if h["wave"] == last and h["unit"] == unit), None)
        change = f["favourablePct"] - before["favourablePct"] if before and f["favourablePct"] is not None else None
        return {"name": name, "shown": True, **f, "change": change}

    out["company"] = report("company", "Company", known, sum(u["invited"] for u in units), True)
    out["departments"] = [report(f"department:{d['name']}", d["name"], d["rows"], d["invited"], d["shown"]) for d in departments]
    ordered = sorted(units, key=lambda u: u["name"])
    out["teams"] = [report(f"team:{u['name']}", u["name"], u["rows"], u["invited"], u["shown"]) for u in ordered]

    # A theme is kept only when its quotes really occur in enough different comments. Quotes are never published.
    comments = data["comments"]
    if len(comments) < cfg["commentMin"]: out["themesNote"] = f"Fewer than {cfg['commentMin']} comments, so no themes were drawn."
    elif data["themesError"] or not isinstance(data["themes"], list): out["themesNote"] = "Comment themes could not be produced. Read the comments yourself before approving."
    else:
        kept = []
        for t in data["themes"]:
            found = [c for c in comments if any(len(q) >= 12 and q in c for q in t.get("quotes") or [])]
            if len(found) >= cfg["themeMin"] and len(t["theme"]) <= 60 and "[name]" not in t["theme"]: kept.append({"theme": t["theme"], "comments": len(found)})
        out["themes"] = sorted(kept, key=lambda t: (-t["comments"], t["theme"]))[:5]

    themed = [f"{t['theme']} ({t['comments']} comments)" for t in out["themes"]] or [out["themesNote"] or "No theme reached the minimum."]
    out["digest"] = "\n".join([f"Pulse survey {wave}", line(out["company"]), "", "By department", *map(line, out["departments"]), "", "Comment themes", *themed])

    for u, r in zip(ordered, out["teams"], strict=True):
        text = (f"{line(r)}\n\nTalk the result through with your team and pick one thing to change." if r["shown"]
                else f"There are not enough responses to show {u['name']} without pointing at individuals. Department and company results will be shared instead.")
        out["managerNotes"].append({"team": u["name"], "to": u["managerEmail"], "subject": f"Pulse survey {wave}: {u['name']}", "text": text})
        if r["shown"] and r["change"] is not None and r["change"] <= -cfg["dropPoints"]:
            out["actions"].append({"wave": wave, "team": u["name"], "owner": u["managerEmail"], "favourablePct": r["favourablePct"], "change": r["change"], "status": "open"})
    return out


# Act

def act(k, data, out):
    channel = k.setting("HR_CHANNEL", "#people-ops")

    def log(step, status): k.sheet_append(step, sheet(k), "Runs", RUN_COLUMNS, [{"wave": out["wave"], "status": status, "loggedAt": data["now"]}])

    if out["status"] == "open":
        for m in out["reminders"]: k.gmail("Remind managers", m["to"], m["subject"], m["text"])
    elif out["status"] == "hold":
        k.slack("Tell HR too few", channel, f"Pulse survey {out['wave']} closed with too few responses to publish anything without identifying people.")
        log("Log held wave", "held")
    elif not k.approval("Ask HR to release", channel, f"{out['digest']}\n\nRelease this to leadership and managers?"):
        log("Log not released", "rejected")
    else:
        for m in out["managerNotes"]: k.gmail("Email manager results", m["to"], m["subject"], m["text"])
        k.slack("Post leadership digest", k.setting("LEADERSHIP_CHANNEL", "#leadership"), out["digest"])
        k.sheet_append("Add team actions", sheet(k), "Actions", ACTION_COLUMNS, out["actions"])
        k.sheet_append("Store wave figures", sheet(k), "History", HISTORY_COLUMNS, out["history"])
        log("Log published wave", "published")  # last, so a failed run is repeated


if __name__ == "__main__":
    main(build_input, run, act)
