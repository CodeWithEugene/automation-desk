"""Quarantine flaky tests with approval and release them when stable. See ../README.md."""
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

AUTH = "bearer:GITHUB_TOKEN"
RUNS_SQL = """
SELECT test_id AS "testId", file, sha, run_id AS "runId", branch, passed, message,
       to_char(ran_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS at,
       run_failed::int AS "runFailed", run_total::int AS "runTotal"
FROM (SELECT *, count(*) FILTER (WHERE NOT passed) OVER w AS run_failed, count(*) OVER w AS run_total
      FROM test_results WHERE ran_at > $1::timestamptz - interval '14 days'
      WINDOW w AS (PARTITION BY run_id, attempt)) r
WHERE test_id IN (SELECT test_id FROM test_results WHERE NOT passed
                  UNION SELECT test_id FROM quarantine WHERE status = 'active')
ORDER BY ran_at, test_id"""
QUARANTINE_SQL = """
SELECT test_id AS "testId", status, issue_number::int AS "issueNumber",
       to_char(since AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS since,
       to_char(reminded_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "remindedAt",
       to_char(decided_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "decidedAt"
FROM quarantine WHERE status IN ('active', 'rejected')"""
ADD_SQL = """
INSERT INTO quarantine (test_id, file, status, since, issue_number, decided_at)
VALUES ($1, $2, 'active', $3::timestamptz, NULLIF($4, '')::int, $3::timestamptz)
ON CONFLICT (test_id) DO UPDATE SET status = 'active', since = excluded.since,
  issue_number = excluded.issue_number, reminded_at = NULL, decided_at = excluded.decided_at
RETURNING test_id"""
REJECT_SQL = """
INSERT INTO quarantine (test_id, file, status, decided_at)
VALUES ($1, $2, 'rejected', $3::timestamptz)
ON CONFLICT (test_id) DO UPDATE SET status = 'rejected', decided_at = excluded.decided_at
RETURNING test_id"""
RELEASE_SQL = """
UPDATE quarantine SET status = 'released', decided_at = $2::timestamptz
WHERE test_id = $1 RETURNING test_id"""
REMIND_SQL = """
UPDATE quarantine SET reminded_at = $2::timestamptz WHERE test_id = $1 RETURNING test_id"""


# Collect

def build_input(k):
    now = k.now()
    repo = k.setting("REPO", "example-org/shop")
    runs = k.sql_rows("Read test results", RUNS_SQL, [now])
    quarantine = k.sql_rows("Read quarantine", QUARANTINE_SQL)
    owners = k.fetch("Fetch CODEOWNERS", "GET",
                     f"https://api.github.com/repos/{repo}/contents/.github/CODEOWNERS",
                     headers={"accept": "application/vnd.github.raw+json"}, auth=AUTH, soft=True)
    names = {"windowDays": 14, "infraShare": 0.3, "infraMinTests": 20, "brokenStreak": 5,
             "minFlakyShas": 2, "askAgainDays": 7, "maxQuarantined": 10, "releasePasses": 30,
             "maxDays": 14, "remindDays": 7}
    settings = {key: k.setting("".join("_" + c if c.isupper() else c for c in key).upper(), value)
                for key, value in names.items()}
    settings["mainBranch"] = k.setting("MAIN_BRANCH", "main")
    return {"now": now, "repo": repo, "runs": runs, "quarantine": quarantine,
            "codeowners": owners.get("data"), "settings": settings}


# Decide

def segment(p, s):
    """One * matches inside a path segment."""
    if not p: return not s
    if p[0] == "*": return segment(p[1:], s) or (bool(s) and segment(p, s[1:]))
    return bool(s) and p[0] == s[0] and segment(p[1:], s[1:])


def matches(pattern, file):
    """CODEOWNERS follows .gitignore rules for directories and stars."""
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


def owners_of(codeowners, file):
    table = [p for line in (codeowners or "").split("\n") if (p := line.split("#")[0].split())]
    return next((r[1:] for r in reversed(table) if matches(r[0], file)), [])


def days(start, end):
    stamp = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()
    return int((stamp(end) - stamp(start)) // 86400)


def who(owners): return " ".join(owners) or "no owner"


def classify(data, tests, known):
    """Sort every unquarantined test into flaky, broken or watch."""
    cfg, now = data["settings"], data["now"]
    found, broken, watch = [], [], []
    for test_id in sorted(tests):
        rows = tests[test_id]
        q = known.get(test_id) or {}
        if q.get("status") == "active": continue
        file = rows[-1]["file"]
        owners = owners_of(data["codeowners"], file)
        head = [r for r in rows if r["branch"] == cfg["mainBranch"]][-cfg["brokenStreak"]:]
        # Failing every time on the main branch is a real break. Hiding it would be wrong.
        if len(head) >= cfg["brokenStreak"] and not any(r["passed"] for r in head):
            broken.append({"testId": test_id, "owners": owners, "message": head[-1]["message"]})
            continue
        # Flaky means the same commit both passed and failed.
        shas = {}
        for r in rows: shas.setdefault(r["sha"], set()).add(r["passed"])
        flaky = sum(len(s) == 2 for s in shas.values())
        if not flaky: continue
        if flaky < cfg["minFlakyShas"]:
            watch.append(test_id)
            continue
        if q.get("status") == "rejected" and days(q["decidedAt"], now) < cfg["askAgainDays"]:
            continue
        fails = [r for r in rows if not r["passed"]]
        found.append({"testId": test_id, "file": file, "owners": owners, "flakyShas": flaky,
                      "failPct": rnd(len(fails) / len(rows) * 100),
                      "message": (fails[-1]["message"] or "").split("\n")[0]})
    return found, broken, watch


def proposal(c, cfg):
    owners = " ".join(c["owners"]) or "none in CODEOWNERS"
    body = (f"`{c['testId']}` passed and failed on the same commit {c['flakyShas']} times in "
            f"{cfg['windowDays']} days and failed {c['failPct']}% of runs.\nFile: {c['file']}\n"
            f"Owners: {owners}\nLast failure: {c['message']}\n\nIt is quarantined. It returns "
            f"after {cfg['releasePasses']} passing runs in a row. Please fix or delete it within "
            f"{cfg['maxDays']} days.")
    return {**c, "title": f"Flaky test: {c['testId']}", "body": body}


def review_active(active, tests, cfg, now):
    releases, overdue = [], []
    for q in sorted(active, key=lambda x: x["testId"]):
        since = [r for r in tests.get(q["testId"], []) if r["at"] > q["since"]]
        passes = 0
        while passes < len(since) and since[-1 - passes]["passed"]: passes += 1
        age = days(q["since"], now)
        quiet = q["remindedAt"] and days(q["remindedAt"], now) < cfg["remindDays"]
        if passes >= cfg["releasePasses"]:
            releases.append({"testId": q["testId"], "issueNumber": q["issueNumber"],
                             "passes": passes})
        elif age > cfg["maxDays"] and not quiet:
            overdue.append({"testId": q["testId"], "issueNumber": q["issueNumber"], "days": age,
                            "comment": f"Still quarantined after {age} days, {passes} passing runs "
                            "in a row. It protects nothing while it is off. Fix it or delete it."})
    return releases, overdue


def run(data):
    now, repo, cfg = data["now"], data["repo"], data["settings"]
    # A run where much of the suite failed points at the runner, not at single tests.
    broad = lambda r: (r["runTotal"] >= cfg["infraMinTests"]
                       and r["runFailed"] / r["runTotal"] > cfg["infraShare"])
    infra = sorted({r["runId"] for r in data["runs"] if broad(r)})
    tests = {}
    for r in sorted(data["runs"], key=lambda r: r["at"]):
        if broad(r) or days(r["at"], now) >= cfg["windowDays"]: continue
        tests.setdefault(r["testId"], []).append(r)
    active = [q for q in data["quarantine"] if q["status"] == "active"]
    found, broken, watch = classify(data, tests, {q["testId"]: q for q in data["quarantine"]})
    found.sort(key=lambda c: (-c["flakyShas"], -c["failPct"], c["testId"]))
    room = max(0, cfg["maxQuarantined"] - len(active))
    candidates = [proposal(c, cfg) for c in found[:room]]
    over = [c["testId"] for c in found[room:]]
    releases, overdue = review_active(active, tests, cfg, now)

    listed = "\n".join(f"- {c['testId']} ({who(c['owners'])}): {c['flakyShas']} flaky commits, "
                       f"{c['failPct']}% failures" for c in candidates)
    dead = "\n".join(f"- {b['testId']} ({who(b['owners'])}): "
                     f"{(b['message'] or '').split(chr(10))[0]}" for b in broken)
    ask = (f"Quarantine {len(candidates)} flaky test(s) in {repo}? They will stop blocking merges."
           f"\n{listed}")
    red = f":red_circle: Broken on {cfg['mainBranch']} in {repo}, not quarantined:\n{dead}"
    digest = (f"Flaky tests in {repo}: {len(candidates)} proposed, {len(releases)} released, "
              f"{len(overdue)} overdue, {len(broken)} broken, {len(watch)} on watch, "
              f"{len(active) - len(releases)} stay quarantined, {len(over)} over the limit of "
              f"{cfg['maxQuarantined']}, {len(infra)} infrastructure run(s) ignored.")
    return {"candidates": candidates, "releases": releases, "overdue": overdue, "broken": broken,
            "watch": watch, "overCap": over, "infraRuns": infra,
            "approvalText": ask if candidates else "", "brokenText": red if broken else "",
            "digest": digest}


# Act

def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#ci-health")
    base = f"https://api.github.com/repos/{data['repo']}/issues"
    now = data["now"]
    if out["broken"]: k.slack("Report broken tests", channel, out["brokenText"])
    if out["candidates"]:
        if k.approval("Ask before quarantine", channel, out["approvalText"]):
            for c in out["candidates"]:
                issue = k.send("Open tracking issue", "POST", base, auth=AUTH, body={
                    "title": c["title"], "body": c["body"], "labels": ["flaky-test"]})
                k.sql_write("Add to quarantine", ADD_SQL,
                            [c["testId"], c["file"], now, str(issue.get("number") or "")])
        else:
            for c in out["candidates"]:
                k.sql_write("Remember the no", REJECT_SQL, [c["testId"], c["file"], now])
    for r in out["releases"]:
        if r["issueNumber"]:
            k.send("Close fixed issue", "PATCH", f"{base}/{r['issueNumber']}",
                   body={"state": "closed"}, auth=AUTH)
        k.sql_write("Release from quarantine", RELEASE_SQL, [r["testId"], now])
    for o in out["overdue"]:
        if o["issueNumber"]:
            k.send("Remind on the issue", "POST", f"{base}/{o['issueNumber']}/comments",
                   body={"body": o["comment"]}, auth=AUTH)
        k.sql_write("Note the reminder", REMIND_SQL, [o["testId"], now])
    k.slack("Post the digest", channel, out["digest"])


if __name__ == "__main__":
    main(build_input, run, act)
