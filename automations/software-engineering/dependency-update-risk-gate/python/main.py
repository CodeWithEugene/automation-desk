"""Gate dependency update pull requests by risk. See ../README.md."""
import json
import re
import sys
from datetime import datetime
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LOG_COLUMNS = ["loggedAt", "repo", "prNumber", "sha", "outcome", "detail"]
SECTIONS = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]
LINE = re.compile(r'^([+-])\s*"([^"]+)":\s*"([^"]*)",?\s*$')
AUTH = "bearer:GITHUB_TOKEN"


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def log_row(k, step, now, pr, outcome, detail):
    k.sheet_append(step, sheet(k), "Decisions", LOG_COLUMNS, [
        {"loggedAt": now, "repo": pr["repo"], "prNumber": pr["number"], "sha": pr["sha"],
         "outcome": outcome, "detail": detail}])


# Collect

def changed_packages(files, manifest):
    """Names whose version line changed in package.json, with the old and new spec."""
    old, new = {}, {}
    for f in files:
        if f["filename"] != "package.json": continue
        for line in (f.get("patch") or "").split("\n"):
            m = LINE.match(line)
            if m: (old if m[1] == "-" else new)[m[2]] = m[3]
    changes = []
    for name in sorted(new):
        section = next((s for s in SECTIONS if name in manifest.get(s, {})), None)
        if section and old.get(name) != new[name]:
            changes.append({"name": name, "dev": section == "devDependencies",
                            "fromSpec": old.get(name), "toSpec": new[name]})
    return changes


def plain(spec): return re.sub(r"^[\^~>=v ]*", "", spec or "")


def facts(doc, spec, published):
    v = doc.get("versions", {}).get(plain(spec))
    if not v: return None
    scripts = v.get("scripts") or {}
    out = {"installScript": any(s in scripts for s in ("preinstall", "install", "postinstall")),
           "publisher": (v.get("_npmUser") or {}).get("name", ""),
           "provenance": bool((v.get("dist") or {}).get("attestations"))}
    if published:
        out["publishedAt"] = doc["time"][plain(spec)]
        out["deprecated"] = bool(v.get("deprecated"))
    return out


def build_input(k):
    event, now = k.event("Dependency PR event"), k.now()
    p, name = event["pull_request"], event["repository"]["full_name"]
    pr = {"repo": name, "number": p["number"], "sha": p["head"]["sha"], "url": p["html_url"]}
    bots = k.setting("BOTS", ["renovate[bot]", "dependabot[bot]"])
    if p["user"]["login"] not in bots:
        log_row(k, "Log other author", now, pr, "ignored", "not a dependency bot")
        k.stop("Not a dependency bot")
    seen = k.sheet_rows("Read past decisions", sheet(k), "Decisions")
    if any(r["sha"] == pr["sha"] and r["outcome"] != "wait" for r in seen):
        k.stop("This commit was already judged")
    base = f"https://api.github.com/repos/{name}"
    files = k.fetch("Fetch changed files", "GET", f"{base}/pulls/{pr['number']}/files?per_page=100",
                    auth=AUTH)
    text = k.fetch("Fetch package.json", "GET", f"{base}/contents/package.json?ref={pr['sha']}",
                   headers={"accept": "application/vnd.github.raw+json"}, auth=AUTH)
    manifest = json.loads(text["data"]) if isinstance(text.get("data"), str) else text
    changes = changed_packages(files, manifest)
    if not changes:
        k.send("Ask for a human look", "POST", f"{base}/issues/{pr['number']}/labels",
               body={"labels": ["deps:review"]}, auth=AUTH)
        log_row(k, "Log unreadable change", now, pr, "review", "no package.json change")
        k.stop("No package.json dependency change")
    docs = [k.fetch("Fetch registry record", "GET",
                    f"https://registry.npmjs.org/{quote(c['name'], safe='')}", item=i)
            for i, c in enumerate(changes)]
    queries = [{"package": {"name": c["name"], "ecosystem": "npm"}, "version": plain(c[side])}
               for c in changes for side in ("fromSpec", "toSpec")]
    osv = k.fetch("Query OSV", "POST", "https://api.osv.dev/v1/querybatch",
                  body={"queries": queries})
    ids = [[v["id"] for v in r.get("vulns", [])] for r in osv["results"]]
    checks = k.fetch("Fetch check runs", "GET",
                     f"{base}/commits/{pr['sha']}/check-runs?per_page=100", auth=AUTH)
    policy = k.sheet_rows("Read package policy", sheet(k), "Policy")
    packages = [{**c, "old": facts(docs[i], c["fromSpec"], False),
                 "new": facts(docs[i], c["toSpec"], True),
                 "vulnsFrom": ids[2 * i] if c["fromSpec"] else [], "vulnsTo": ids[2 * i + 1]}
                for i, c in enumerate(changes)]
    return {"now": now, "pr": pr, "packages": packages,
            "checks": [{"name": c["name"], "status": c["status"], "conclusion": c["conclusion"]}
                       for c in checks["check_runs"]],
            "policy": {r["package"]: r["rule"] for r in policy},
            "settings": {"minAgeDays": k.setting("MIN_AGE_DAYS", 3)}}


# Decide

def version(spec):
    """(numbers, is pre-release), or None for anything that is not a plain version."""
    m = re.match(r"^[\^~>=v ]*(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$", spec or "", re.ASCII)
    return ([int(m[1]), int(m[2]), int(m[3])], bool(m[4])) if m else None


def bump_of(old, new):
    i = next((x for x in range(3) if old[x] != new[x]), None)
    if i is None: return "patch"
    if new[i] < old[i]: return "downgrade"
    # Before 1.0.0 the minor number carries breaking changes.
    if i == 1 and old[0] == 0: return "major"
    return ("major", "minor", "patch")[i]


def age_days(start, end):
    stamp = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()
    return int((stamp(end) - stamp(start)) // 86400)


def release_doubts(p, fixed, now, min_age):
    new, old = p["new"], p["old"]
    if not new: return ["target version was not found in the registry"]
    out = []
    age = age_days(new["publishedAt"], now)
    # A security fix should not wait out the cooling period.
    if age < min_age and not fixed:
        out.append(f"was published {age} days ago, under the {min_age} day wait")
    if old and old["publisher"] != new["publisher"]:
        out.append(f"was published by {new['publisher']}, not {old['publisher']} as before")
    if old and old["provenance"] and not new["provenance"]:
        out.append("no longer has build provenance")
    return out


def judge(p, rule, now, settings):
    block, review = [], []
    old, new = version(p["fromSpec"]), version(p["toSpec"])
    if not p["fromSpec"]: bump = "new"
    else: bump = bump_of(old[0], new[0]) if old and new else "unknown"
    fixed = [v for v in p["vulnsFrom"] if v not in p["vulnsTo"]]
    target = p["new"] or {}
    if rule == "hold": block.append("is on the hold list")
    if p["vulnsTo"]:
        block.append(f"target version has known vulnerabilities: {', '.join(p['vulnsTo'])}")
    if target.get("deprecated"): block.append("target version is deprecated")
    if target.get("installScript") and p["old"] and not p["old"]["installScript"]:
        block.append("adds an install script that the current version does not have")

    if bump == "new": review.append("is a new dependency")
    if bump == "unknown": review.append(f"version \"{p['toSpec']}\" cannot be compared")
    if bump in ("major", "downgrade"):
        review.append(f"is a {bump}{' change' if bump == 'major' else ''}")
    if bump == "minor" and not p["dev"] and rule != "trusted":
        review.append("is a minor change to a runtime dependency")
    if new and new[1]: review.append("target is a pre-release")
    review += release_doubts(p, fixed, now, settings["minAgeDays"])
    grade = "block" if block else "review" if review else "approve"
    return {"name": p["name"], "from": p["fromSpec"] or "", "to": p["toSpec"], "dev": p["dev"],
            "bump": bump, "fixes": fixed, "grade": grade, "reasons": block + review}


def verdict(results, checks):
    failed = [c["name"] for c in checks if c["status"] == "completed"
              and c["conclusion"] not in ("success", "neutral", "skipped")]
    pending = [c["name"] for c in checks if c["status"] != "completed"]
    blocked = [r["name"] for r in results if r["grade"] == "block"]
    doubtful = [r["name"] for r in results if r["grade"] == "review"]
    if blocked: return "block", f"blocked: {', '.join(blocked)}"
    if failed: return "block", f"checks failed: {', '.join(failed)}"
    if pending or not checks:
        return "wait", (f"waiting for checks: {', '.join(pending)}" if checks
                        else "no checks have reported yet")
    if not results: return "review", "no dependency change could be read"
    if doubtful: return "review", f"needs a person: {', '.join(doubtful)}"
    return "approve", "every update is low risk and checks pass"


def bullet(r):
    kind = r["bump"] + (", dev" if r["dev"] else "")
    why = "; ".join(r["reasons"]) if r["reasons"] else "low risk"
    fixes = f". Fixes {', '.join(r['fixes'])}" if r["fixes"] else ""
    return f"- {r['name']} {r['from'] or '(new)'} -> {r['to']} ({kind}): {why}{fixes}"


def run(data):
    results = [judge(p, data["policy"].get(p["name"], ""), data["now"], data["settings"])
               for p in data["packages"]]
    decision, why = verdict(results, data["checks"])
    security = any(r["fixes"] for r in results)
    lines = "\n".join(bullet(r) for r in results)
    head = f"{'Security update. ' if security else ''}Dependency risk gate: {why}."
    states = {"approve": "success", "block": "failure", "review": "pending", "wait": "pending"}
    return {"decision": decision, "security": security, "packages": results,
            "vulnerable": any(x.startswith("target version has known")
                              for r in results for x in r["reasons"]),
            "state": states[decision], "description": why[:140], "label": f"deps:{decision}",
            "comment": f"{head}\n{lines}", "message": f"{head}\n{data['pr']['url']}\n{lines}"}


# Act

def act(k, data, out):
    pr, channel = data["pr"], k.setting("SLACK_CHANNEL", "#dependencies")
    base = f"https://api.github.com/repos/{pr['repo']}"
    post = lambda step, path, body: k.send(step, "POST", base + path, body=body, auth=AUTH)

    def status(step, state, text):
        post(step, f"/statuses/{pr['sha']}",
             {"state": state, "context": "dependency-risk-gate", "description": text})

    def review(step, event, body):
        post(step, f"/pulls/{pr['number']}/reviews",
             {"event": event, "commit_id": pr["sha"], "body": body})

    status("Set commit status", out["state"], out["description"])
    post("Label the risk", f"/issues/{pr['number']}/labels", {"labels": [out["label"]]})
    post("Explain the verdict", f"/issues/{pr['number']}/comments", {"body": out["comment"]})
    outcome = out["decision"]
    if outcome == "approve":
        review("Approve low risk", "APPROVE", "Low risk under the dependency policy.")
    elif outcome == "block":
        k.slack("Alert on block", k.setting("SECURITY_CHANNEL", "#security")
                if out["vulnerable"] else channel, out["message"])
    elif outcome == "review":
        if k.approval("Ask a maintainer", channel, f"{out['message']}\n\nApprove this update?"):
            review("Approve after review", "APPROVE", "Approved by a maintainer in Slack.")
            status("Mark approved", "success", "Approved by a maintainer")
            outcome = "approved_by_person"
        else:
            review("Request changes", "REQUEST_CHANGES", "A maintainer did not approve this update.")
            status("Mark rejected", "failure", "Not approved by a maintainer")
            outcome = "rejected_by_person"
    log_row(k, "Log decision", data["now"], pr, outcome, out["description"])


if __name__ == "__main__":
    main(build_input, run, act)
