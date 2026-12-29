"""Assign reviewers from code ownership, load and availability. See ../README.md."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LOG_COLUMNS = ["loggedAt", "repo", "prNumber", "outcome", "reviewers", "detail"]
GH = "https://api.github.com/repos/"


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def split(text): return [x.strip() for x in str(text).split(",") if x.strip()]


# Collect

def build_input(k):
    event = k.event("PR opened or updated")
    pr, repo, now = event["pull_request"], event["repository"]["full_name"], k.now()
    if event["action"] not in ("opened", "ready_for_review", "reopened") or pr["draft"]:
        reason = "draft" if pr["draft"] else f"action {event['action']}"
        k.sheet_append("Log ignored event", sheet(k), "Assignments", LOG_COLUMNS, [{"loggedAt": now, "repo": repo, "prNumber": pr["number"], "outcome": "ignored", "reviewers": "", "detail": reason}])
        k.stop(f"Ignored: {reason}")
    base = f"{GH}{repo}"
    files = k.fetch("Fetch changed files", "GET", f"{base}/pulls/{pr['number']}/files?per_page=100", auth="bearer:GITHUB_TOKEN")
    owners = k.fetch("Fetch CODEOWNERS", "GET", f"{base}/contents/.github/CODEOWNERS?ref={pr['base']['ref']}", headers={"accept": "application/vnd.github.raw+json"}, auth="bearer:GITHUB_TOKEN", soft=True)
    open_prs = k.fetch("Fetch open PRs", "GET", f"{base}/pulls?state=open&per_page=100", auth="bearer:GITHUB_TOKEN")
    reviews = k.fetch("Fetch reviews", "GET", f"{base}/pulls/{pr['number']}/reviews?per_page=100", auth="bearer:GITHUB_TOKEN")
    team = k.sheet_rows("Read team roster", sheet(k), "Team")
    log = k.sheet_rows("Read assignment log", sheet(k), "Assignments")
    return {
        "now": now,
        "pr": {"repo": repo, "number": pr["number"], "title": pr["title"], "url": pr["html_url"], "author": pr["user"]["login"], "additions": pr["additions"], "deletions": pr["deletions"]},
        "files": [name for f in files for name in (f["filename"], f.get("previous_filename")) if name],
        "codeowners": owners.get("data"),
        "openPrs": [{"number": p["number"], "requested": [u["login"] for u in p["requested_reviewers"]]} for p in open_prs],
        "reviews": [{"login": r["user"]["login"], "state": r["state"]} for r in reviews],
        "requested": [u["login"] for u in pr["requested_reviewers"]],
        "roster": [{"login": m["login"], "slackId": m["slackId"], "teams": split(m["teams"]), "senior": m["senior"] == "yes",
                    "maxOpen": None if m["maxOpen"] in ("", None) else int(m["maxOpen"]), "awayUntil": m["awayUntil"]} for m in team],
        "history": [{"reviewers": split(r["reviewers"]), "assignedAt": r["loggedAt"]} for r in log if r["outcome"] == "assigned"],
        "settings": {"largeLines": k.setting("LARGE_LINES", 400), "maxOpenDefault": k.setting("MAX_OPEN_DEFAULT", 4), "riskPaths": k.setting("RISK_PATHS", ["infra/", "db/migrations/", "src/auth/"])},
    }


# Decide

def segment(p, s):
    """One * matches inside a path segment."""
    if not p: return not s
    if p[0] == "*": return segment(p[1:], s) or (bool(s) and segment(p, s[1:]))
    return bool(s) and p[0] == s[0] and segment(p[1:], s[1:])


def matches(pattern, file):
    """CODEOWNERS follows .gitignore rules: a directory match covers everything below it, "docs/*" only direct children."""
    dir_only = pattern.endswith("/")
    p = pattern[:-1] if dir_only else pattern
    anchored = "/" in p
    p = p.removeprefix("/")
    pat = p.split("/") if anchored else ["**", *p.split("/")]
    path = file.split("/")

    def walk(i, j):
        if i == len(pat):
            if j == len(path): return not dir_only
            return pat[i - 1] != "*" or dir_only
        if pat[i] == "**": return walk(i + 1, j) or (j < len(path) and walk(i, j + 1))
        return j < len(path) and segment(pat[i], path[j]) and walk(i + 1, j + 1)

    return walk(0, 0)


def owner_counts(table, files, roster):
    owned, unowned = {}, 0
    for file in files:
        rule = next((r for r in reversed(table) if matches(r[0], file)), None)
        logins = []
        for owner in rule[1:] if rule else []:
            if not owner.startswith("@"): continue
            name = owner[1:].lower()
            if "/" in name: logins += [m["login"].lower() for m in roster if name.split("/")[1] in m["teams"]]
            else: logins.append(name)
        unowned += not logins
        for login in set(logins): owned[login] = owned.get(login, 0) + 1
    return owned, unowned


def run(data):
    pr, files, roster, settings = data["pr"], data["files"], data["roster"], data["settings"]
    table = [parts for line in (data["codeowners"] or "").split("\n") if (parts := line.split("#")[0].split())]
    today, author = data["now"][:10], pr["author"].lower()
    owned, unowned = owner_counts(table, files, roster)
    risky = [f for f in files if any(f.startswith(p) for p in settings["riskPaths"])]
    lines = pr["additions"] + pr["deletions"]
    needed = 2 if risky or lines > settings["largeLines"] else 1
    done = data["requested"] + [r["login"] for r in data["reviews"] if r["state"] in ("APPROVED", "CHANGES_REQUESTED")]
    already = sorted({x.lower() for x in done} - {author})

    excluded, eligible = [], []
    for member in roster:
        login = member["login"].lower()
        if login == author or login in already: continue
        load = sum(o["number"] != pr["number"] and login in [r.lower() for r in o["requested"]] for o in data["openPrs"])
        limit = settings["maxOpenDefault"] if member["maxOpen"] is None else member["maxOpen"]
        if member["awayUntil"] and member["awayUntil"] >= today: excluded.append({"login": login, "why": f"away until {member['awayUntil']}"})
        elif load >= limit: excluded.append({"login": login, "why": f"already has {load} open review requests (limit {limit})"})
        else:
            last = max((h["assignedAt"] for h in data["history"] if login in h["reviewers"]), default="")
            eligible.append({"login": login, "load": load, "last": last, "owns": owned.get(login, 0), "senior": member["senior"], "slackId": member["slackId"]})
    eligible.sort(key=lambda p: (-p["owns"], p["load"], p["last"], p["login"]))

    base = {"prNumber": pr["number"], "needed": needed, "risky": bool(risky), "unownedFiles": unowned, "excluded": excluded}
    head = f"{pr['repo']}#{pr['number']} \"{pr['title']}\" by {pr['author']} ({lines} changed lines) {pr['url']}"
    if len(already) >= needed:
        names = ", ".join(already)
        return {**base, "status": "covered", "reviewers": [], "message": f"{head}\nAlready covered by {names}.", "comment": "", "detail": f"covered by {names}"}

    picks = eligible[:needed - len(already)]
    seniors = {m["login"].lower() for m in roster if m["senior"]}
    senior_missing = False
    if risky and picks and not seniors & set(already) and not any(p["senior"] for p in picks):
        senior = next((p for p in eligible if p["senior"]), None)
        if senior: picks[-1] = senior
        else: senior_missing = True

    listed = "; ".join(f"{e['login']} {e['why']}" for e in excluded)
    skipped = f" Skipped: {listed}." if excluded else ""
    if not picks or senior_missing:
        why = f"It touches {risky[0]} and no senior reviewer is free." if senior_missing else "No one on the roster is free to review it."
        return {**base, "status": "no_reviewer", "reviewers": [], "message": f":warning: {head}\n{why}{skipped}", "comment": "", "detail": why}

    def reason(p):
        first = f"owns {p['owns']} of {len(files)} changed files" if p["owns"] else "no owner was free, picked by lowest load"
        return f"{first}, {p['load']} open review requests" + (", senior for a risky path" if risky and p["senior"] else "")

    bullets = "\n".join(f"- @{p['login']}: {reason(p)}" for p in picks)
    short = f"\nOnly {len(already) + len(picks)} of {needed} reviewers could be found." if len(picks) < needed - len(already) else ""
    mentions = " ".join(f"<@{p['slackId']}>" if p["slackId"] else p["login"] for p in picks)
    return {**base, "status": "assign", "reviewers": [p["login"] for p in picks],
            "comment": f"Review requested automatically ({needed} needed).\n{bullets}{short}{skipped}",
            "message": f"{mentions} please review {head}\n{bullets}{short}",
            "detail": "; ".join(f"{p['login']}: {reason(p)}" for p in picks)}


# Act

def act(k, data, out):
    pr, channel, lead = data["pr"], k.setting("SLACK_CHANNEL", "#code-review"), k.setting("LEAD_CHANNEL", "#eng-leads")
    base = f"{GH}{pr['repo']}"
    log = lambda step, outcome, reviewers, detail: k.sheet_append(step, sheet(k), "Assignments", LOG_COLUMNS, [
        {"loggedAt": data["now"], "repo": pr["repo"], "prNumber": pr["number"], "outcome": outcome, "reviewers": reviewers, "detail": detail}])
    if out["status"] == "covered": return log("Log already covered", "covered", "", out["detail"])
    if out["status"] == "no_reviewer":
        k.send("Label needs-reviewer", "POST", f"{base}/issues/{pr['number']}/labels", body={"labels": ["needs-reviewer"]}, auth="bearer:GITHUB_TOKEN")
        k.slack("Tell the lead", lead, out["message"])
        return log("Log no reviewer", "no_reviewer", "", out["detail"])
    try:
        reply = k.send("Request reviewers", "POST", f"{base}/pulls/{pr['number']}/requested_reviewers", body={"reviewers": out["reviewers"]}, auth="bearer:GITHUB_TOKEN")
    except RuntimeError as e:
        reply = {"error": str(e)}
    if not reply.get("number"):
        k.slack("Report refused request", lead, f":warning: GitHub refused the review request for {pr['url']}. Check that {', '.join(out['reviewers'])} can access the repository.")
        return log("Log refused request", "refused", ", ".join(out["reviewers"]), "GitHub refused the request")
    k.send("Explain on the PR", "POST", f"{base}/issues/{pr['number']}/comments", body={"body": out["comment"]}, auth="bearer:GITHUB_TOKEN")
    k.slack("Notify reviewers", channel, out["message"])
    if out["risky"]: k.slack("Flag risky change", lead, f"Risky paths in {pr['url']}. Reviewers: {', '.join(out['reviewers'])}.")
    return log("Log assignment", "assigned", ", ".join(out["reviewers"]), out["detail"])


if __name__ == "__main__":
    main(build_input, run, act)
