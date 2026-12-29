"""CODEOWNERS gap check: unowned files, ignored lines, thin teams and a proposed owner. See ../README.md."""
import re
import sys
from datetime import datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

GH = "bearer:GITHUB_TOKEN"
SENSITIVE = [".github/", "infra/", "src/auth/", "src/payments/", "*.tf"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def api(k): return "https://api.github.com/repos/" + k.setting("GITHUB_REPO", "acme/shop")
def channel(k): return k.setting("SLACK_CHANNEL", "#engineering")


# Collect

def build_input(k):
    path = k.setting("CODEOWNERS_PATH", ".github/CODEOWNERS")
    head = k.fetch("Read head commit", "GET", f"{api(k)}/commits/{k.setting('BRANCH', 'main')}", auth=GH)
    sha = head["sha"]
    tree = k.fetch("Read file tree", "GET", f"{api(k)}/git/trees/{sha}", query={"recursive": "1"}, auth=GH)
    owners = k.fetch("Read CODEOWNERS", "GET", f"{api(k)}/contents/{path}", query={"ref": sha}, headers={"accept": "application/vnd.github.raw+json"}, auth=GH, soft=True)
    errors = k.fetch("Read broken lines", "GET", f"{api(k)}/codeowners/errors", query={"ref": sha}, auth=GH).get("errors") or []
    exceptions = [{"path": str(e["path"]), "until": str(e.get("until", ""))} for e in k.sheet_rows("Read exceptions", sheet(k), "Exceptions") if e.get("path")]
    rows = [r for r in k.sheet_rows("Read last snapshot", sheet(k), "Gaps") if r.get("at")]
    last = max((r["at"] for r in rows), default=None)
    text = owners.get("data") if isinstance(owners.get("data"), str) else None
    lines = [line for line in (text or "").split("\n") if not line.strip().startswith("#")]
    names = sorted({t for line in lines for t in re.split(r"[ \t]+", line) if re.fullmatch(r"@[^/ ]+/[^/ ]+", t)})
    teams = []
    for i, name in enumerate(names):
        org, slug = name[1:].split("/")
        answer = k.fetch("Fetch team members", "GET", f"https://api.github.com/orgs/{org}/teams/{slug}", auth=GH, item=i, soft=True)
        teams.append({"name": name, "members": answer.get("members_count")})
    return {"now": k.now(),
            "settings": {"sensitive": k.setting("SENSITIVE_PATHS", SENSITIVE), "minTeamMembers": k.setting("MIN_TEAM_MEMBERS", 2), "bigGap": k.setting("BIG_GAP", 10)},
            "files": [t["path"] for t in tree.get("tree") or [] if t["type"] == "blob"], "truncated": tree.get("truncated") is True,
            "codeowners": text, "errors": [{"line": e["line"], "kind": e["kind"]} for e in errors], "teams": teams,
            "exceptions": exceptions, "previous": [r["dir"] for r in rows if r["at"] == last]}


# Decide

def fits(pattern, name):
    """One path segment against one pattern segment with * and ?."""
    p, n, star, mark = 0, 0, -1, 0
    at = lambda i: pattern[i] if i < len(pattern) else ""
    while n < len(name):
        if at(p) == "*": star, p, mark = p, p + 1, n
        elif at(p) in ("?", name[n]): p, n = p + 1, n + 1
        elif star >= 0: p, mark = star + 1, mark + 1; n = mark
        else: return False
    while at(p) == "*": p += 1
    return p == len(pattern)


def compile_pattern(pattern):
    """GitHub's gitignore-like rules: a slash anchors to the root, a matched directory covers what is below it, docs/* does not go deeper."""
    body = pattern.removeprefix("/").removesuffix("/")
    anchored = pattern.startswith("/") or "/" in body
    segments = body.split("/")
    return {"segments": segments if anchored else ["**", *segments], "dirOnly": pattern.endswith("/"), "shallow": anchored and segments[-1] == "*"}


def matches(rule, parts, i=0, j=0):
    segments = rule["segments"]
    if i == len(segments): return not rule["dirOnly"] if j == len(parts) else not rule["shallow"]
    if segments[i] == "**":
        if i == len(segments) - 1: return j < len(parts)
        return matches(rule, parts, i + 1, j) or (j < len(parts) and matches(rule, parts, i, j + 1))
    return j < len(parts) and fits(segments[i], parts[j]) and matches(rule, parts, i + 1, j + 1)


def parse(text, errors):
    """GitHub skips lines it cannot read, so ownership that looks present on screen is not there."""
    bad = {e["line"] for e in errors}
    rules = []
    for number, raw in enumerate(text.split("\n"), 1):
        tokens = re.split(r"[ \t]+", raw.strip())
        if not tokens[0] or tokens[0].startswith(("#", "!")) or number in bad or "[" in tokens[0]: continue
        end = next((i for i, t in enumerate(tokens) if t.startswith("#")), len(tokens))
        rules.append({"line": number, "pattern": tokens[0], "owners": tokens[1:end], "used": False, **compile_pattern(tokens[0])})
    return rules


def area_of(path):
    dirs = path.split("/")[:-1][:2]
    return "/".join(dirs) + "/" if dirs else "/"


def run(data):
    empty = {"coverage": None, "unowned": 0, "gaps": [], "broken": [], "deadRules": [], "thinTeams": [], "target": None, "rows": []}
    if data["truncated"]: return {"status": "blocked", **empty, "report": "CODEOWNERS check blocked: GitHub cut the file list short, so coverage cannot be measured."}
    if data["codeowners"] is None: return {"status": "blocked", **empty, "report": "CODEOWNERS check blocked: the CODEOWNERS file could not be read."}
    now, settings, files, errors = data["now"], data["settings"], data["files"], data["errors"]
    rules = parse(data["codeowners"], errors)
    watched = [compile_pattern(p) for p in settings["sensitive"]]
    excused = [e for e in data["exceptions"] if e["until"] >= now[:10]]
    areas, unowned = {}, 0
    for path in files:
        parts = path.split("/")
        winner = None
        for rule in rules:
            if matches(rule, parts): winner, rule["used"] = rule, True
        if winner and winner["owners"]: continue
        sensitive = any(matches(c, parts) for c in watched)
        # An ownerless line is a deliberate hole, accepted unless the file is sensitive.
        if winner and not sensitive: continue
        if any(path.startswith(e["path"]) for e in excused): continue
        unowned += 1
        folder = area_of(path)
        area = areas.setdefault(folder, {"dir": folder, "files": 0, "sensitive": False, "example": path})
        area["files"] += 1
        area["sensitive"] = area["sensitive"] or sensitive
    order = {"high": 0, "medium": 1, "low": 2}
    gaps = [{**a, "severity": "high" if a["sensitive"] else "medium" if a["files"] >= settings["bigGap"] else "low", "isNew": a["dir"] not in data["previous"]} for a in areas.values()]
    gaps.sort(key=lambda g: (order[g["severity"]], -g["files"], g["dir"]))
    lines = data["codeowners"].split("\n")
    broken = [{"line": e["line"], "text": lines[e["line"] - 1].strip() if 0 < e["line"] <= len(lines) else "", "kind": e["kind"]} for e in errors]
    dead = [{"line": r["line"], "pattern": r["pattern"]} for r in rules if not r["used"]]
    thin = [{"team": t["name"], "members": t["members"]} for t in data["teams"] if t["members"] is None or t["members"] < settings["minTeamMembers"]]
    coverage = rnd((len(files) - unowned) / len(files) * 100, 1) if files else 100

    report = [f"CODEOWNERS coverage: {num(coverage)}% of {len(files)} files. {unowned} without an owner."]
    if gaps: report += ["", "Unowned areas:"] + [f"- [{g['severity']}{', new' if g['isNew'] else ''}] {g['dir']} ({g['files']} file(s), for example {g['example']})" for g in gaps[:15]]
    if len(gaps) > 15: report.append(f"- and {len(gaps) - 15} more")
    if broken: report += ["", "Lines GitHub ignores:"] + [f"- line {b['line']} ({b['kind']}): {b['text']}" for b in broken]
    if dead: report += ["", "Patterns that match no file:"] + [f"- line {d['line']}: {d['pattern']}" for d in dead]
    if thin: report += ["", "Teams that cannot cover each other:"] + [f"- {t['team']}: " + ("could not be read" if t["members"] is None else f"{t['members']} member(s)") for t in thin]
    target = next((g for g in gaps if g["dir"] != "/" and (g["sensitive"] or g["isNew"])), None)
    return {
        "status": "gaps" if gaps or broken or dead or thin else "ok", "coverage": coverage, "unowned": unowned, "gaps": gaps, "broken": broken, "deadRules": dead, "thinTeams": thin,
        "target": {"dir": target["dir"], "files": target["files"], "severity": target["severity"]} if target else None,
        "rows": [{"at": now, "dir": g["dir"], "files": g["files"], "severity": g["severity"]} for g in gaps],
        "report": "\n".join(report),
    }


# Act

def suggest(commits, dir_name, data, min_commits, min_share):
    counts = {}
    for c in commits:
        login = (c.get("author") or {}).get("login")
        if login and not login.endswith("[bot]"): counts[login] = counts.get(login, 0) + 1
    total = sum(counts.values())
    login, most = min(counts.items(), key=lambda x: (-x[1], x[0]), default=(None, 0))
    owner = f"@{login}" if most >= min_commits and most / total >= min_share else None
    current = data["codeowners"].rstrip("\n") + "\n"
    return {"owner": owner, "dir": dir_name, "commits": most, "total": total, "branch": f"codeowners-gap-{data['now'][:10]}", "content": f"{current}/{dir_name} {owner}\n"}


def propose(k, data, out):
    pulls = k.fetch("List open pull requests", "GET", f"{api(k)}/pulls", query={"state": "open", "per_page": "100"}, auth=GH)
    if out["target"] is None or any(str((p.get("head") or {}).get("ref", "")).startswith("codeowners-gap-") for p in pulls): return
    since = datetime.fromisoformat(data["now"].replace("Z", "+00:00")) - timedelta(days=k.setting("HISTORY_DAYS", 180))
    folder = out["target"]["dir"]
    commits = k.fetch("Read recent commits", "GET", f"{api(k)}/commits", query={"path": folder, "since": since.strftime("%Y-%m-%dT%H:%M:%S.000Z"), "per_page": "100"}, auth=GH)
    s = suggest(commits, folder, data, k.setting("MIN_COMMITS", 3), k.setting("MIN_SHARE", 0.5))
    if s["owner"] is None:
        k.slack("Ask for a person to choose", channel(k), f"No clear owner for {s['dir']}: {s['total']} recent commit(s), at most {s['commits']} by one person. Please add a line to CODEOWNERS.")
        return
    question = f"Open a pull request adding `/{s['dir']} {s['owner']}` to CODEOWNERS? {s['owner']} wrote {s['commits']} of the last {s['total']} commits there."
    if not k.approval("Approve the new line", channel(k), question):
        k.sheet_append("Log declined proposal", sheet(k), "Runs", ["at", "status", "coverage", "detail"], [{"at": data["now"], "status": "declined", "detail": s["dir"]}])
        return
    head = k.fetch("Read head commit", "GET", f"{api(k)}/commits/{k.setting('BRANCH', 'main')}", auth=GH) if k.live else k.fixtures["Read head commit"]
    path = k.setting("CODEOWNERS_PATH", ".github/CODEOWNERS")
    tree = k.send("Create tree", "POST", f"{api(k)}/git/trees", {"base_tree": head["commit"]["tree"]["sha"], "tree": [{"path": path, "mode": "100644", "type": "blob", "content": s["content"]}]}, auth=GH)
    commit = k.send("Create commit", "POST", f"{api(k)}/git/commits", {"message": f"Add owner for {s['dir']}", "tree": tree["sha"], "parents": [head["sha"]]}, auth=GH)
    k.send("Create branch", "POST", f"{api(k)}/git/refs", {"ref": f"refs/heads/{s['branch']}", "sha": commit["sha"]}, auth=GH)
    k.send("Open pull request", "POST", f"{api(k)}/pulls", {"title": f"Add CODEOWNERS entry for {s['dir']}", "head": s["branch"], "base": k.setting("BRANCH", "main"),
                                                          "body": f"This area had no owner. {s['owner']} wrote most of its recent commits. Change the owner here if that is wrong."}, auth=GH)


def act(k, data, out):
    if out["status"] == "ok":
        k.sheet_append("Log clean run", sheet(k), "Runs", ["at", "status", "coverage", "detail"], [{"at": data["now"], "status": "ok", "coverage": out["coverage"]}])
    elif out["status"] == "blocked":
        k.slack("Warn check blocked", channel(k), out["report"])
    else:
        k.slack("Post report", channel(k), out["report"])
        k.sheet_append("Record snapshot", sheet(k), "Gaps", ["at", "dir", "files", "severity"], out["rows"])
        propose(k, data, out)


if __name__ == "__main__":
    main(build_input, run, act)
