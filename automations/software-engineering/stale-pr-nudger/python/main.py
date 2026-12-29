"""Remind whoever has the next move on a stale pull request. See ../README.md."""
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LOG_COLUMNS = ["loggedAt", "prNumber", "kind", "to", "detail"]
QUERY = (
    "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){"
    "pullRequests(states:OPEN,first:50,orderBy:{field:UPDATED_AT,direction:ASC}){nodes{"
    "number title url isDraft createdAt mergeable reviewDecision author{login} "
    "labels(first:20){nodes{name}} "
    "reviewRequests(first:20){nodes{requestedReviewer{... on User{login} ... on Team{slug}}}} "
    "reviews(last:30){nodes{author{login} state submittedAt}} "
    "comments(last:20){nodes{author{login} createdAt}} "
    "commits(last:1){nodes{commit{committedDate statusCheckRollup{state}}}}}}}}")
WHY = {"conflict": "has merge conflicts", "checks": "has failing checks",
       "changes": "has review feedback to answer", "review": "is waiting for your review",
       "merge": "is approved and not merged", "unassigned": "has no reviewer"}


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def login(node): return (node.get("author") or {}).get("login", "ghost")


# Collect

def pull_request(n):
    commit = n["commits"]["nodes"][0]["commit"]
    asked = [r["requestedReviewer"] or {} for r in n["reviewRequests"]["nodes"]]
    return {
        "number": n["number"], "title": n["title"], "url": n["url"], "draft": n["isDraft"],
        "createdAt": n["createdAt"], "author": login(n), "mergeable": n["mergeable"],
        "decision": n["reviewDecision"], "labels": [x["name"] for x in n["labels"]["nodes"]],
        "requested": [w for w in (r.get("login") or r.get("slug") for r in asked) if w],
        "reviews": [{"author": login(r), "state": r["state"], "at": r["submittedAt"]}
                    for r in n["reviews"]["nodes"] if r["submittedAt"]],
        "comments": [{"author": login(c), "at": c["createdAt"]} for c in n["comments"]["nodes"]],
        "lastCommitAt": commit["committedDate"],
        "checks": (commit["statusCheckRollup"] or {}).get("state"),
    }


def build_input(k):
    now = k.now()
    owner = k.setting("REPO_OWNER", "example-org")
    name = k.setting("REPO_NAME", "shop")
    reply = k.fetch("Fetch open pull requests", "POST", "https://api.github.com/graphql",
                    body={"query": QUERY, "variables": {"owner": owner, "name": name}},
                    auth="bearer:GITHUB_TOKEN")
    if reply.get("errors"): raise RuntimeError(f"GitHub GraphQL: {reply['errors']}")
    log = k.sheet_rows("Read reminder log", sheet(k), "Reminders")
    team = k.sheet_rows("Read team", sheet(k), "Team")
    return {
        "now": now, "repo": f"{owner}/{name}",
        "prs": [pull_request(n) for n in reply["data"]["repository"]["pullRequests"]["nodes"]],
        "log": [{"loggedAt": r["loggedAt"], "prNumber": int(r["prNumber"]), "kind": r["kind"]}
                for r in log if r["prNumber"] not in ("", None)],
        "team": {r["login"]: r["slackId"] for r in team},
        "settings": {
            "reviewerDays": k.setting("REVIEWER_DAYS", 1), "authorDays": k.setting("AUTHOR_DAYS", 2),
            "mergeDays": k.setting("MERGE_DAYS", 1), "repeatDays": k.setting("REPEAT_DAYS", 2),
            "maxNudges": k.setting("MAX_NUDGES", 3), "closeDays": k.setting("CLOSE_DAYS", 10),
            "channel": k.setting("SLACK_CHANNEL", "#pull-requests"),
            "holdLabels": k.setting("HOLD_LABELS", ["on-hold", "blocked"]),
            "ignoreUsers": k.setting("IGNORE_USERS", ["github-actions", "codecov"]),
        },
    }


# Decide

def working_days(start, end):
    """Weekdays after the date of `start`, up to and including the date of `end`."""
    day, last, n = date.fromisoformat(start[:10]), date.fromisoformat(end[:10]), 0
    while day < last:
        day += timedelta(days=1)
        n += day.weekday() < 5
    return n


def latest(values): return max((v for v in values if v), default=None)


def ball(pr, ignore):
    """Who has to move next, why, and since when."""
    author = pr["author"]
    person = lambda who: who and who != author and who not in ignore
    reviews = [r for r in pr["reviews"] if person(r["author"])]
    own = [c["at"] for c in pr["comments"] + pr["reviews"] if c["author"] == author]
    author_at = latest([pr["createdAt"], pr["lastCommitAt"], *own])
    others = [c for c in pr["comments"] if person(c["author"])]
    review_at = latest([r["at"] for r in reviews + others])
    mine = lambda why, since: ("merge" if why == "merge" else "author", why, [author], since)
    if pr["mergeable"] == "CONFLICTING": return mine("conflict", author_at)
    if pr["checks"] in ("FAILURE", "ERROR"): return mine("checks", author_at)
    if pr["decision"] == "APPROVED":
        approved = latest([r["at"] for r in reviews if r["state"] == "APPROVED"])
        return mine("merge", approved or author_at)
    if pr["requested"]: return "reviewer", "review", pr["requested"], author_at
    if review_at and review_at > author_at: return mine("changes", review_at)
    reviewers = sorted({r["author"] for r in reviews})
    if reviewers: return "reviewer", "review", reviewers, author_at
    return "lead", "unassigned", [], author_at


def run(data):
    now, repo, cfg, team = data["now"], data["repo"], data["settings"], data["team"]
    per_person, rows, escalations, closes = {}, [], [], []
    counts = {"open": len(data["prs"]), "skipped": 0, "moving": 0, "nudged": 0, "quiet": 0}
    limit = {"reviewer": cfg["reviewerDays"], "author": cfg["authorDays"],
             "merge": cfg["mergeDays"], "lead": cfg["reviewerDays"]}

    def row(pr, kind, to, detail):
        rows.append({"loggedAt": now, "prNumber": pr["number"], "kind": kind, "to": to,
                     "detail": detail})

    for pr in sorted(data["prs"], key=lambda p: p["number"]):
        if pr["draft"] or set(pr["labels"]) & set(cfg["holdLabels"]):
            counts["skipped"] += 1
            continue
        role, why, who_list, since = ball(pr, cfg["ignoreUsers"])
        age = working_days(since, now)
        if age < limit[role]:
            counts["moving"] += 1
            continue
        # Only reminders sent since the ball last moved count. A reply or a push starts again.
        past = [x for x in data["log"]
                if x["prNumber"] == pr["number"] and x["loggedAt"] >= since]
        line = f"<{pr['url']}|#{pr['number']} {pr['title']}> {WHY[why]} ({age} working days)"
        if role == "author" and age >= cfg["closeDays"]:
            if any(x["kind"] == "kept" for x in past): counts["quiet"] += 1
            else:
                closes.append({"number": pr["number"], "line": line, "author": pr["author"],
                               "days": age})
            continue
        nudged = [x for x in past if x["kind"] in ("reviewer", "author", "merge")]
        last = latest([x["loggedAt"] for x in past])
        done = any(x["kind"] == "escalate" for x in past)
        if done or (last and working_days(last, now) < cfg["repeatDays"]):
            counts["quiet"] += 1
            continue
        if role == "lead" or len(nudged) >= cfg["maxNudges"]:
            names = ", ".join(who_list)
            tail = "" if role == "lead" else f". {len(nudged)} reminders to {names} had no effect"
            escalations.append(line + tail)
            row(pr, "escalate", "lead", WHY[why])
            continue
        for who in who_list: per_person.setdefault(who, []).append(line)
        counts["nudged"] += 1
        row(pr, role, ", ".join(who_list), WHY[why])

    nudges = []
    for who in sorted(per_person):
        opening = "These are" if team.get(who) else f"{who}: these are"
        listed = "\n".join(f"- {x}" for x in per_person[who])
        nudges.append({"login": who, "to": team.get(who) or cfg["channel"],
                       "text": f"{opening} waiting on you in {repo}:\n{listed}"})
    digest = (f"Open pull requests in {repo}: {counts['open']}. Reminded about {counts['nudged']}, "
              f"escalated {len(escalations)}, {len(closes)} proposed for closing, "
              f"{counts['moving']} moving, {counts['quiet']} recently reminded, "
              f"{counts['skipped']} draft or on hold.")
    stuck = "\n".join(f"- {e}" for e in escalations)
    listed = "\n".join(f"- {c['line']}, by {c['author']}" for c in closes)
    ask = f"Close these abandoned pull requests in {repo}? Branches are kept and they can be reopened."
    return {"nudges": nudges, "rows": rows, "closes": closes, "escalations": escalations,
            "counts": counts, "digest": digest,
            "escalationText": f"Stuck pull requests in {repo}:\n{stuck}" if escalations else "",
            "closeText": f"{ask}\n{listed}" if closes else ""}


# Act

def act(k, data, out):
    channel, lead = data["settings"]["channel"], k.setting("LEAD_CHANNEL", "#eng-leads")
    base = f"https://api.github.com/repos/{data['repo']}"
    for n in out["nudges"]: k.slack("Remind the person", n["to"], n["text"])
    k.sheet_append("Log reminders", sheet(k), "Reminders", LOG_COLUMNS, out["rows"])
    if out["escalations"]: k.slack("Escalate to lead", lead, out["escalationText"])
    if out["closes"]:
        yes = k.approval("Ask lead to close", lead, out["closeText"])
        if yes:
            note = ("Closed after a long wait for the author. The branch is kept. "
                    "Reopen it when you pick the work up again.")
            for c in out["closes"]:
                k.send("Explain the close", "POST", f"{base}/issues/{c['number']}/comments",
                       body={"body": note}, auth="bearer:GITHUB_TOKEN")
                k.send("Close the pull request", "PATCH", f"{base}/pulls/{c['number']}",
                       body={"state": "closed"}, auth="bearer:GITHUB_TOKEN")
        kind = "closed" if yes else "kept"
        step = "Log closed" if yes else "Log kept open"
        k.sheet_append(step, sheet(k), "Reminders", LOG_COLUMNS, [
            {"loggedAt": data["now"], "prNumber": c["number"], "kind": kind, "to": c["author"],
             "detail": f"{c['days']} working days"} for c in out["closes"]])
    k.slack("Post the digest", channel, out["digest"])


if __name__ == "__main__":
    main(build_input, run, act)
