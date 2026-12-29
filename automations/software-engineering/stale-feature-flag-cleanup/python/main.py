"""Weekly stale feature flag review for LaunchDarkly: issues for code removal, approved archiving. See ../README.md."""
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LD = "header:Authorization:LAUNCHDARKLY_TOKEN"
GH = "bearer:GITHUB_TOKEN"
API = "https://app.launchdarkly.com/api/v2"
PREFIX = "Remove feature flag: "
DECISIONS = ["at", "key", "decision"]
DAY = 86400000


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def project(k): return k.setting("LD_PROJECT", "default")
def environment(k): return k.setting("LD_ENVIRONMENT", "production")
def channel(k): return k.setting("SLACK_CHANNEL", "#engineering")
def issues_url(k): return f"https://api.github.com/repos/{k.setting('GITHUB_REPO', 'acme/shop')}/issues"


# Collect

def build_input(k):
    env = environment(k)
    listed = k.fetch("List flags", "GET", f"{API}/flags/{project(k)}", query={"env": env, "summary": "1", "sort": "creationDate", "limit": "100"}, auth=LD)
    flags = []
    for f in listed.get("items") or []:
        live = (f.get("environments") or {}).get(env) or {}
        flags.append({"key": f["key"], "temporary": f.get("temporary") is True, "tags": f.get("tags") or [], "created": f["creationDate"],
                      "email": (f.get("_maintainer") or {}).get("email"), "on": live.get("on") is True, "changed": live.get("lastModified", f["creationDate"])})
    answer = k.fetch("Read flag statuses", "GET", f"{API}/flag-statuses/{project(k)}/{env}", auth=LD)
    statuses = [{"key": x["_links"]["parent"]["href"].split("/")[-1], "status": x["name"], "lastRequested": x.get("lastRequested")} for x in answer.get("items") or []]
    stats = k.fetch("Read code references", "GET", f"{API}/code-refs/statistics/{project(k)}", auth=LD).get("flags") or {}
    refs = [{"key": key, "files": sum(r.get("fileCount", 0) for r in stats[key]), "repos": [r["name"] for r in stats[key] if r.get("fileCount", 0) > 0]} for key in sorted(stats)]
    found = k.fetch("Find cleanup issues", "GET", issues_url(k), query={"labels": "flag-cleanup", "state": "all", "per_page": "100"}, auth=GH)
    tracked = [x["title"][len(PREFIX):] for x in found if str(x.get("title", "")).startswith(PREFIX)]
    exceptions = [{"key": e["key"], "until": str(e.get("until") or "")} for e in k.sheet_rows("Read exceptions", sheet(k), "Exceptions") if e.get("key")]
    people = [{"email": p["email"], "github": p["github"]} for p in k.sheet_rows("Read people", sheet(k), "People") if p.get("email") and p.get("github")]
    declined = [{"key": d["key"], "at": d["at"]} for d in k.sheet_rows("Read earlier decisions", sheet(k), "Decisions") if d.get("decision") == "declined"]
    settings = {"minAgeDays": k.setting("MIN_AGE_DAYS", 30), "quietDays": k.setting("QUIET_DAYS", 30), "longLivedDays": k.setting("LONG_LIVED_DAYS", 180),
                "askAgainDays": k.setting("ASK_AGAIN_DAYS", 90), "maxIssues": k.setting("MAX_ISSUES", 5), "maxArchive": k.setting("MAX_ARCHIVE", 5),
                "keepTags": k.setting("KEEP_TAGS", ["permanent", "kill-switch"])}
    return {"now": k.now(), "settings": settings, "flags": flags, "statuses": statuses, "scanned": bool(refs), "refs": refs, "tracked": tracked,
            "exceptions": exceptions, "people": people, "declined": declined, "total": listed.get("totalCount", len(flags))}


# Decide

def millis(text): return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp() * 1000)


def judge(flag, data, state, code, excused, refused):
    """Where one flag goes: (bucket, detail)."""
    settings = data["settings"]
    days = lambda then: (millis(data["now"]) - (then if isinstance(then, int) else millis(then))) // DAY
    age = days(flag["created"])
    seen = days(state["lastRequested"]) if state and state["lastRequested"] else None
    status = state["status"] if state else None
    if flag["key"] in excused: return "excepted", None
    if not flag["temporary"] or any(t in settings["keepTags"] for t in flag["tags"]): return "permanent", None
    if age < settings["minAgeDays"]: return "young", None
    if status not in ("inactive", "launched"):
        if status == "active" and age >= settings["longLivedDays"]: return "investigate", f"temporary flag still in active use after {age} days"
        return "inUse", None
    if code and code["files"] > 0:
        if flag["key"] in data["tracked"]: return "tracked", None
        return "remove", {"key": flag["key"], "age": age, "status": status, "on": flag["on"], "files": code["files"], "repos": code["repos"], "email": flag["email"]}
    if not data["scanned"]: return "investigate", "no code reference data, so nothing proves the flag is unused"
    if status == "launched": return "investigate", "still requested, but no scanned repository mentions it"
    if seen is not None and seen < settings["quietDays"]: return "investigate", f"no references, yet requested {seen} day(s) ago"
    if days(flag["changed"]) < settings["quietDays"]: return "waiting", None
    if flag["key"] in refused: return "declined", None
    return "archive", {"key": flag["key"], "age": age, "seen": seen}


def run(data):
    settings, today = data["settings"], data["now"][:10]
    status = {s["key"]: s for s in data["statuses"]}
    used = {r["key"]: r for r in data["refs"]}
    logins = {p["email"]: p["github"] for p in data["people"]}
    excused = {e["key"] for e in data["exceptions"] if e["until"] >= today}
    refused = {d["key"] for d in data["declined"] if (millis(data["now"]) - millis(d["at"])) // DAY < settings["askAgainDays"]}
    kept = {"excepted": 0, "permanent": 0, "young": 0, "inUse": 0, "waiting": 0, "declined": 0, "tracked": 0}
    remove, archive, investigate = [], [], []
    # Oldest first, so the caps take the longest-standing debt.
    for flag in sorted(data["flags"], key=lambda f: (f["created"], f["key"])):
        bucket, detail = judge(flag, data, status.get(flag["key"]), used.get(flag["key"]), excused, refused)
        if bucket == "remove": remove.append(detail)
        elif bucket == "archive": archive.append(detail)
        elif bucket == "investigate": investigate.append({"key": flag["key"], "why": detail})
        else: kept[bucket] += 1
    issues = [{"key": f["key"], "title": PREFIX + f["key"],
               "body": (f"The flag `{f['key']}` is {f['status']} in production (targeting {'on' if f['on'] else 'off'}), {f['age']} days after it was created. "
                        f"It is referenced in {f['files']} file(s) in {', '.join(f['repos'])}.\n\nKeep the branch production serves, delete the other one and the flag check. "
                        "Archive the flag once the change is deployed."),
               "assignees": [logins[f["email"]]] if f["email"] in logins else []} for f in remove[:settings["maxIssues"]]]
    truncated = data["total"] > len(data["flags"])
    lines = [f"Feature flag review: {len(remove)} to remove from code, {len(archive)} ready to archive, {len(investigate)} to look into."]
    if remove: lines += ["", "Remove from code:", *[f"- {f['key']}: {f['status']}, {f['files']} file(s), {f['age']} days old" for f in remove]]
    if archive: lines += ["", "Ready to archive:", *[f"- {f['key']}: " + ("never requested" if f["seen"] is None else f"last requested {f['seen']} days ago") for f in archive]]
    if investigate: lines += ["", "Look into:", *[f"- {f['key']}: {f['why']}" for f in investigate]]
    if truncated: lines += ["", f"Only the oldest {len(data['flags'])} of {data['total']} flags were read."]
    return {"status": "action" if remove or archive or investigate or truncated else "clean", "remove": [f["key"] for f in remove], "issues": issues,
            "archive": archive[:settings["maxArchive"]], "investigate": investigate, "kept": kept, "truncated": truncated, "report": "\n".join(lines)}


# Act

def decisions(k, data, step, keys, decision):
    if keys: k.sheet_append(step, sheet(k), "Decisions", DECISIONS, [{"at": data["now"], "key": key, "decision": decision} for key in keys])


def act(k, data, out):
    k.sheet_append("Log run", sheet(k), "Runs", ["at", "remove", "archive", "investigate"],
                   [{"at": data["now"], "remove": len(out["remove"]), "archive": len(out["archive"]), "investigate": len(out["investigate"])}])
    if out["status"] == "action": k.slack("Post report", channel(k), out["report"])
    for issue in out["issues"]:
        k.send("Open cleanup issue", "POST", issues_url(k), {"title": issue["title"], "body": issue["body"], "labels": ["flag-cleanup"], "assignees": issue["assignees"]}, auth=GH)
    decisions(k, data, "Log opened issues", [i["key"] for i in out["issues"]], "issue")
    keys = [f["key"] for f in out["archive"]]
    if not keys: return
    question = "Archive these flags? No scanned code mentions them and nothing has requested them recently: " + ", ".join(keys)
    if not k.approval("Approve archiving", channel(k), question):
        decisions(k, data, "Log declined", keys, "declined")
        return
    archived, left = [], []
    for i, key in enumerate(keys):
        answer = k.fetch("Recheck status", "GET", f"{API}/flag-statuses/{project(k)}/{environment(k)}/{key}", auth=LD, item=i, soft=True)
        (archived if answer.get("name") == "inactive" else left).append(key)
    for key in archived:
        k.send("Archive flag", "PATCH", f"{API}/flags/{project(k)}/{key}", {"instructions": [{"kind": "archiveFlag"}]},
               headers={"content-type": "application/json; domain-model=launchdarkly.semanticpatch"}, auth=LD)
    decisions(k, data, "Log archived", archived, "archived")
    if left: k.slack("Report flags left alone", channel(k), "Not archived, because the status is no longer inactive or could not be read: " + ", ".join(left))


if __name__ == "__main__":
    main(build_input, run, act)
