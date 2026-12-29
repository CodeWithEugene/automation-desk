"""Work out the next version from commits and keep a release pull request. See ../README.md."""
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

LOG_COLUMNS = ["loggedAt", "repo", "head", "outcome", "detail"]
AUTH = "bearer:GITHUB_TOKEN"
BRANCH = "release/next"
RAW = {"accept": "application/vnd.github.raw+json"}


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def log_row(k, step, data, outcome, detail):
    k.sheet_append(step, sheet(k), "Versions", LOG_COLUMNS, [
        {"loggedAt": data["now"], "repo": data["repo"], "head": data["head"], "outcome": outcome,
         "detail": detail}])


def semver(v):
    m = re.match(r"^v?(\d+)\.(\d+)\.(\d+)$", v, re.ASCII)
    return [int(x) for x in m.groups()] if m else None


# Collect

def build_input(k):
    event, now = k.event("Push to main"), k.now()
    repo, head = event["repository"]["full_name"], event["after"]
    main_branch = k.setting("MAIN_BRANCH", "main")
    meta = {"now": now, "repo": repo, "head": head}
    message = (event.get("head_commit") or {}).get("message", "")
    if event["ref"] != f"refs/heads/{main_branch}" or message.startswith("chore(release): "):
        log_row(k, "Log ignored push", meta, "ignored", "not a normal push to the main branch")
        k.stop("Not a normal push to the main branch")
    base = f"https://api.github.com/repos/{repo}"
    tags = k.fetch("List tags", "GET", f"{base}/tags?per_page=100", auth=AUTH)
    versions = [t["name"] for t in tags if semver(t["name"])]
    if not versions:
        k.slack("Ask for a first tag", k.setting("SLACK_CHANNEL", "#releases"),
                f"{repo}: no version tag yet. Tag the current release once, for example v0.1.0.")
        k.stop("No version tag")
    last = max(versions, key=semver)
    diff = k.fetch("Compare since last tag", "GET", f"{base}/compare/{last}...{head}?per_page=250",
                   auth=AUTH)
    manifest = k.fetch("Fetch package.json", "GET", f"{base}/contents/package.json?ref={head}",
                       headers=RAW, auth=AUTH)
    owner = repo.split("/")[0]
    pulls = k.fetch("Find release pull request", "GET",
                    f"{base}/pulls?state=open&head={owner}:{BRANCH}", auth=AUTH)
    pr = pulls[0] if pulls else None
    on_branch = []
    if pr:
        on_branch = k.fetch("Fetch release branch commits", "GET",
                            f"{base}/pulls/{pr['number']}/commits?per_page=100", auth=AUTH)
    refs = k.fetch("Look for release branch", "GET",
                   f"{base}/git/matching-refs/heads/{BRANCH}", auth=AUTH)
    data = {
        **meta, "lastTag": last,
        "manifest": manifest.get("data") if isinstance(manifest.get("data"), str) else "",
        "commits": [{"sha": c["sha"], "message": c["commit"]["message"]} for c in diff["commits"]],
        "files": [{"filename": f["filename"], "status": f["status"],
                   "previous": f.get("previous_filename")} for f in diff.get("files", [])],
        "releasePr": {"number": pr["number"], "title": pr["title"], "body": pr["body"] or ""}
        if pr else None,
        "branchCommits": [c["commit"]["message"].split("\n")[0] for c in on_branch],
        "branchExists": any(r["ref"] == f"refs/heads/{BRANCH}" for r in refs),
        "settings": {"publicPaths": k.setting("PUBLIC_PATHS", ["src/api/"])},
    }
    return data


# Decide

HEADER = re.compile(r"^([A-Za-z]+)(\([^)]*\))?(!)?: (.+)$")


def parse(commit):
    header, *rest = commit["message"].split("\n")
    m = HEADER.match(header)
    kind = m[1].lower() if m else ""
    breaking = bool(m and m[3]) or any(
        x.startswith(("BREAKING CHANGE: ", "BREAKING-CHANGE: ")) for x in rest)
    revert = header.startswith('Revert "')
    # 3 breaking, 2 feature, 1 fix, 0 nothing to release.
    if breaking: level = 3
    elif kind == "feat": level = 2
    else: level = 1 if kind in ("fix", "perf", "revert") or revert else 0
    release_as = next((x[12:].strip() for x in rest
                       if x.startswith("Release-As: ") and x[12:].strip()), None)
    return {"sha": commit["sha"][:7], "header": header, "type": kind, "breaking": breaking,
            "level": level, "conventional": bool(m) or revert, "releaseAs": release_as}


def without_reverted(items):
    bare = lambda h: re.sub(r" \(#\d+\)$", "", h)
    cancelled = set()
    for i, c in enumerate(items):
        m = re.match(r'^Revert "(.*)"$', c["header"])
        target = m[1] if m else None
        if target is None and c["type"] == "revert": target = HEADER.match(c["header"])[4]
        if target is None: continue
        found = next((j for j in range(i) if j not in cancelled
                      and bare(items[j]["header"]) == bare(target)), None)
        if found is not None: cancelled |= {found, i}
    return [c for i, c in enumerate(items) if i not in cancelled]


def bump(last, level):
    """Before 1.0.0 a breaking change moves the minor number."""
    major, minor, patch = last
    if level == 3 and major > 0: return f"{major + 1}.0.0"
    if level >= 2: return f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch + 1}"


def done(repo, status, detail):
    return {"status": status, "detail": detail, "needsConfirm": False, "normal": None,
            "breaking": None, "warnings": [], "message": f"{repo}: {detail}"}


def option(v, data, items, warnings, current):
    groups = [("Breaking changes", lambda c: c["breaking"]),
              ("Features", lambda c: not c["breaking"] and c["level"] == 2),
              ("Fixes", lambda c: not c["breaking"] and c["level"] == 1)]
    parts = [f"Releases {v} (last tag {data['lastTag']}). Merge to accept, then tag the merge "
             "commit."]
    for title, pick in groups:
        chosen = [f"- {c['header']} ({c['sha']})" for c in items if pick(c)]
        if chosen: parts.append(f"## {title}\n" + "\n".join(chosen))
    if warnings:
        parts.append("## Check before merging\n" + "\n".join(f"- {w}" for w in warnings))
    manifest = data["manifest"]
    manifest = manifest[:current.start(2)] + v + manifest[current.end(2):]
    return {"version": v, "title": f"chore(release): {v}", "body": "\n\n".join(parts),
            "manifest": manifest}


def next_version(items, last, tag):
    level = max([c["level"] for c in items], default=0)
    forced = ([c["releaseAs"] for c in items if c["releaseAs"]] or [None])[-1]
    warnings = []
    version = bump(last, level) if level else None
    if forced:
        if semver(forced) and semver(forced) > last: version = forced
        else: warnings.append(f"Release-As {forced} is not newer than {tag} and was ignored")
    return level, forced, version, warnings


def guard(data, current):
    """Reasons not to write anything, checked before reading the commits."""
    repo = data["repo"]
    if not current: return done(repo, "blocked", "package.json has no version field")
    there = semver(current[2])
    if there and there > semver(data["lastTag"]):
        return done(repo, "none",
                    f"version {current[2]} is already in package.json and waits for its tag")
    # The release branch is rewritten, so hand-made commits on it must not be lost.
    manual = [m for m in data["branchCommits"] if not m.startswith("chore(release): ")]
    if manual:
        return done(repo, "blocked", f"release pull request #{data['releasePr']['number']} has "
                    f"{len(manual)} hand-made commit(s); merge or remove them first")
    return None


def run(data):
    repo, tag, pr = data["repo"], data["lastTag"], data["releasePr"]
    last = semver(tag)
    current = re.search(r'("version"\s*:\s*")([^"]*)(")', data["manifest"])
    stop = guard(data, current)
    if stop: return stop
    items = without_reverted([parse(c) for c in data["commits"]])
    level, forced, version, warnings = next_version(items, last, tag)
    if not version: return done(repo, "none", f"no releasable commits since {tag}")
    odd = [c["sha"] for c in items if not c["conventional"]]
    if odd:
        warnings.append(f"{len(odd)} commit(s) are not Conventional Commits and did not count: "
                        f"{', '.join(odd[:3])}")
    # A public file removed or renamed usually breaks callers, whatever the message says.
    public = tuple(data["settings"]["publicPaths"])
    gone = [name for f in data["files"] if f["status"] in ("removed", "renamed")
            and (name := f["previous"] or f["filename"]).startswith(public)]
    would_be = bump(last, 3)
    confirm = bool(gone) and level < 3 and not forced and would_be != version
    normal = option(version, data, items, warnings, current)
    breaking = option(would_be, data, items, warnings, current) if confirm else None
    if pr and any(o and o["title"] == pr["title"] and o["body"] == pr["body"]
                  for o in (normal, breaking)):
        return done(repo, "none", f"release pull request #{pr['number']} is up to date")
    message = (f"{repo}: the commits say {version}, but public files were removed or renamed: "
               f"{', '.join(gone[:5])}.\nRelease it as {would_be} (breaking) instead? No keeps "
               f"{version}." if confirm else f"{repo}: release pull request for {version} is ready.")
    return {"status": "write", "detail": f"{tag} to {version}", "needsConfirm": confirm,
            "normal": normal, "breaking": breaking, "warnings": warnings, "message": message}


# Act

def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#releases")
    if out["status"] == "blocked":
        k.slack("Report blocked release", channel, out["message"])
        return log_row(k, "Log blocked", data, "blocked", out["detail"])
    if out["status"] == "none": return log_row(k, "Log nothing to do", data, "none", out["detail"])
    chosen = out["normal"]
    if out["needsConfirm"] and k.approval("Confirm the version", channel, out["message"]):
        chosen = out["breaking"]
    base = f"https://api.github.com/repos/{data['repo']}"
    send = lambda step, method, path, body: k.send(step, method, base + path, body=body, auth=AUTH)
    tree = send("Create tree", "POST", "/git/trees", {"base_tree": data["head"], "tree": [
        {"path": "package.json", "mode": "100644", "type": "blob", "content": chosen["manifest"]}]})
    commit = send("Create commit", "POST", "/git/commits", {
        "message": chosen["title"], "tree": tree.get("sha"), "parents": [data["head"]]})
    if data["branchExists"]:
        send("Move release branch", "PATCH", f"/git/refs/heads/{BRANCH}",
             {"sha": commit.get("sha"), "force": True})
    else:
        send("Create release branch", "POST", "/git/refs",
             {"ref": f"refs/heads/{BRANCH}", "sha": commit.get("sha")})
    text = {"title": chosen["title"], "body": chosen["body"]}
    if data["releasePr"]:
        send("Update release pull request", "PATCH", f"/pulls/{data['releasePr']['number']}", text)
    else:
        send("Open release pull request", "POST", "/pulls",
             {**text, "head": BRANCH, "base": k.setting("MAIN_BRANCH", "main")})
    k.slack("Tell the team", channel,
            f"{data['repo']}: release pull request for {chosen['version']} is ready to review.")
    return log_row(k, "Log proposal", data, "proposed", chosen["version"])


if __name__ == "__main__":
    main(build_input, run, act)
