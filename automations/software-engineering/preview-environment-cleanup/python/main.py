"""Preview environment cleanup: warn, sleep and, with approval, delete stale Kubernetes previews. See ../README.md."""
import math
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

COLUMNS = ["at", "kind", "namespace", "prNumber", "detail"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def cluster(k): return k.setting("CLUSTER_URL", "https://k8s.example.com")
def github(k): return "https://api.github.com/repos/" + k.setting("GITHUB_REPO", "acme/shop")
def neon(k): return f"https://console.neon.tech/api/v2/projects/{k.setting('NEON_PROJECT_ID', 'prj-example')}/branches"


GH = "bearer:GITHUB_TOKEN"
K8S = "bearer:KUBE_TOKEN"
NEON = "bearer:NEON_API_KEY"


# Collect

def build_input(k):
    settings = {name: k.setting(env, default) for name, env, default in (
        ("graceHours", "GRACE_HOURS", 4), ("idleDays", "IDLE_DAYS", 5), ("noticeHours", "NOTICE_HOURS", 24), ("maxDeletes", "MAX_DELETES", 20),
        ("namespacePrefix", "NAMESPACE_PREFIX", "preview-pr-"), ("branchPrefix", "BRANCH_PREFIX", "preview/pr-"))}
    selector = {"labelSelector": "preview=true"}
    namespaces = k.fetch("List preview namespaces", "GET", cluster(k) + "/api/v1/namespaces", query=selector, auth=K8S).get("items") or []
    deployments = k.fetch("List preview deployments", "GET", cluster(k) + "/apis/apps/v1/deployments", query=selector, auth=K8S).get("items") or []
    branches = k.fetch("List database branches", "GET", neon(k), auth=NEON).get("branches") or []
    log = k.sheet_rows("Read event log", sheet(k), "Events")

    environments = []
    for i, ns in enumerate(namespaces):
        meta = ns["metadata"]
        name, notes = meta["name"], meta.get("annotations") or {}
        text = str(notes.get("preview/pr", name[len(settings["namespacePrefix"]):]))
        number = int(text) if re.fullmatch(r"[0-9]+", text) else None
        pr = k.fetch("Fetch pull request", "GET", f"{github(k)}/pulls/{number or 0}", auth=GH, item=i, soft=True)
        warned = sorted(r["at"] for r in log if r.get("kind") == "warned" and r.get("namespace") == name)
        readable = number is not None and not pr.get("error") and pr.get("state")
        environments.append({
            "namespace": name, "phase": ns["status"]["phase"], "prNumber": number,
            "protected": (meta.get("labels") or {}).get("preview/protected") == "true", "keepUntil": notes.get("preview/keep-until"),
            "deployedAt": notes.get("preview/last-deployed", meta["creationTimestamp"]),
            "pr": {"state": pr["state"], "merged": pr.get("merged") is True, "closedAt": pr.get("closed_at")} if readable else None,
            "warnedAt": warned[-1] if warned else None,
            "deployments": [{"name": d["metadata"]["name"], "replicas": d["spec"].get("replicas") or 0} for d in deployments if d["metadata"]["namespace"] == name],
        })
    kept = [{"id": b["id"], "name": b["name"], "default": b.get("default") is True, "protected": b.get("protected") is True} for b in branches]
    return {"now": k.now(), "settings": settings, "environments": environments, "branches": kept}


# Decide

def hours_since(now, then):
    parse = lambda t: datetime.fromisoformat(t.replace("Z", "+00:00"))
    return (parse(now) - parse(then)).total_seconds() / 3600


def judge(env, settings, now):
    """One verdict per namespace. Anything that cannot be proved goes to a person, never to deletion."""
    review = lambda reason: {"verdict": "review", "reason": reason}
    keep = lambda reason: {"verdict": "keep", "reason": reason}
    number, until = env["prNumber"], env["keepUntil"]
    if env["protected"] or not env["namespace"].startswith(settings["namespacePrefix"]): return keep("protected")
    if env["phase"] == "Terminating": return review("stuck in Terminating, check its finalizers")
    if number is None: return review("no pull request number")
    if not env["pr"]: return review(f"pull request #{number} could not be read")
    if until is not None and not re.fullmatch(r"\d{4}-\d{2}-\d{2}", until): return review(f'keep-until "{until}" is not a date (YYYY-MM-DD)')
    if until is not None and until >= now[:10]: return keep(f"kept until {until}")
    if env["pr"]["state"] == "closed":
        hours = math.floor(hours_since(now, env["pr"]["closedAt"]))
        if hours < settings["graceHours"]: return keep("closed too recently")
        return {"verdict": "delete", "reason": f"#{number} {'merged' if env['pr']['merged'] else 'closed'} {hours} hours ago"}
    idle = math.floor(hours_since(now, env["deployedAt"]) / 24)
    if idle < settings["idleDays"]: return keep("recently deployed")
    running = [d for d in env["deployments"] if d["replicas"] > 0]
    if not running: return keep("already asleep")
    # A warning only counts if it was sent after the latest deployment.
    if env["warnedAt"] is None or hours_since(env["warnedAt"], env["deployedAt"]) < 0: return {"verdict": "warn", "idleDays": idle}
    if hours_since(now, env["warnedAt"]) < settings["noticeHours"]: return keep("warned, waiting out the notice")
    return {"verdict": "sleep", "idleDays": idle, "running": running}


def run(data):
    now, settings, environments = data["now"], data["settings"], data["environments"]
    deletions, warnings, sleeps, review, kept = [], [], [], [], 0
    prefix = settings["branchPrefix"]
    ours = [b for b in data["branches"] if b["name"].startswith(prefix) and not b["default"] and not b["protected"]]
    for env in environments:
        v = judge(env, settings, now)
        base = {"namespace": env["namespace"], "prNumber": env["prNumber"]}
        if v["verdict"] == "keep": kept += 1
        if v["verdict"] == "review": review.append({"name": env["namespace"], "reason": v["reason"]})
        if v["verdict"] == "delete":
            branch = next((b for b in ours if b["name"] == f"{prefix}{env['prNumber']}"), None)
            deletions.append({**base, "reason": v["reason"], "closedAt": env["pr"]["closedAt"],
                              "branchId": branch["id"] if branch else None, "branchName": branch["name"] if branch else None})
        if v["verdict"] == "warn":
            warnings.append({**base, "idleDays": v["idleDays"], "comment": (
                f"The preview environment `{env['namespace']}` has not been deployed for {v['idleDays']} days. It will be scaled to zero in {settings['noticeHours']} hours. "
                "Push a commit, or set the namespace annotation preview/keep-until to a date, to keep it running.")})
        if v["verdict"] == "sleep":
            sleeps += [{**base, "deployment": d["name"], "replicas": d["replicas"], "idleDays": v["idleDays"]} for d in v["running"]]
    for b in ours:
        number = b["name"][len(prefix):]
        if not any(str(e["prNumber"]) == number for e in environments): review.append({"name": b["name"], "reason": "database branch has no namespace"})
    deletions.sort(key=lambda d: (d["closedAt"], d["namespace"]))
    deferred = max(0, len(deletions) - settings["maxDeletes"])
    chosen = deletions[:settings["maxDeletes"]]
    lines = "\n".join(f"- {d['namespace']}: {d['reason']}" + (f", with database branch {d['branchName']}" if d["branchName"] else "") for d in chosen)
    listed = "\n".join(f"- {r['name']}: {r['reason']}" for r in review)
    return {
        "deletions": chosen, "deferred": deferred, "warnings": warnings, "sleeps": sleeps, "review": review, "kept": kept,
        "approvalMessage": f"Delete {len(chosen)} preview environment(s)? This cannot be undone.\n{lines}" if chosen else "",
        "reviewMessage": f"Preview environments that need a person:\n{listed}" if review else "",
        "summary": f"{len(environments)} preview(s): {len(chosen)} to delete, {len(warnings)} to warn, {len(sleeps)} deployment(s) to scale down, {len(review)} to check, {kept} kept, {deferred} deferred.",
    }


# Act

def record(k, step, rows): k.sheet_append(step, sheet(k), "Events", COLUMNS, rows)


def comment(k, step, number, text):
    k.send(step, "POST", f"{github(k)}/issues/{number}/comments", {"body": text}, auth=GH)


def delete(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#dev-platform")
    if not k.approval("Approve deletion", channel, out["approvalMessage"]):
        record(k, "Log declined deletion", [{"at": data["now"], "kind": "declined", "detail": ", ".join(d["namespace"] for d in out["deletions"])}])
        return
    fresh = [k.fetch("Recheck pull request", "GET", f"{github(k)}/pulls/{d['prNumber']}", auth=GH, item=i, soft=True) for i, d in enumerate(out["deletions"])]
    closed = [d for d, pr in zip(out["deletions"], fresh) if pr.get("state") == "closed"]
    for d in closed: k.send("Delete namespace", "DELETE", f"{cluster(k)}/api/v1/namespaces/{d['namespace']}", auth=K8S)
    for d in closed:
        if d["branchId"] is not None: k.send("Delete database branch", "DELETE", f"{neon(k)}/{d['branchId']}", auth=NEON)
    for d in closed: comment(k, "Tell the pull request", d["prNumber"], f"The preview environment `{d['namespace']}` was removed: {d['reason']}.")
    record(k, "Log deletion", [{"at": data["now"], "kind": "deleted", "namespace": d["namespace"], "prNumber": d["prNumber"], "detail": d["reason"]} for d in closed])


def act(k, data, out):
    at = data["now"]
    record(k, "Log run", [{"at": at, "kind": "run", "detail": out["summary"]}])
    if out["review"]: k.slack("Report for a person", k.setting("SLACK_CHANNEL", "#dev-platform"), out["reviewMessage"])
    for w in out["warnings"]: comment(k, "Warn on the pull request", w["prNumber"], w["comment"])
    record(k, "Record warning", [{"at": at, "kind": "warned", "namespace": w["namespace"], "prNumber": w["prNumber"], "detail": f"Idle {w['idleDays']} days"} for w in out["warnings"]])
    for s in out["sleeps"]:
        k.send("Scale to zero", "PATCH", f"{cluster(k)}/apis/apps/v1/namespaces/{s['namespace']}/deployments/{s['deployment']}/scale",
               {"spec": {"replicas": 0}}, headers={"content-type": "application/merge-patch+json"}, auth=K8S)
    record(k, "Record scale down", [{"at": at, "kind": "slept", "namespace": s["namespace"], "prNumber": s["prNumber"], "detail": f"{s['deployment']} had {s['replicas']} replica(s)"} for s in out["sleeps"]])
    if out["deletions"]: delete(k, data, out)  # last, because a live run stops here until someone decides


if __name__ == "__main__":
    main(build_input, run, act)
