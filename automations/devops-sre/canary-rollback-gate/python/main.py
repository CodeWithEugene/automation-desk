"""Judge each canary step against the baseline and roll back a bad one. See ../README.md."""
import math
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

SETTINGS = {"minRequests": 500, "severeMinRequests": 100, "severeMinErrors": 20, "severeErrorPct": 5, "maxErrorGapPct": 0.5,
            "maxLatencyRatio": 1.3, "minLatencyGapMs": 100, "maxHolds": 3, "retryAfterSeconds": 600}
INSERT = "INSERT INTO canary_checks (release_id, verdict, breach, reasons) VALUES ($1, $2, $3, $4) RETURNING id"
PAGERDUTY = "https://events.pagerduty.com/v2/enqueue"


def kube(k, request):
    base = k.setting("KUBERNETES_URL", "https://kube.example.com")
    return f"{base}/apis/argoproj.io/v1alpha1/namespaces/{request['namespace']}/rollouts/{request['rollout']}"


# Collect

def checked(body):
    """These values go into URLs and PromQL, so only plain names are accepted."""
    name, digest = re.compile(r"[a-z0-9][a-z0-9-]{0,62}"), re.compile(r"[a-z0-9]{5,16}")
    text = lambda pattern, key: isinstance(body.get(key), str) and pattern.fullmatch(body[key])
    step = body.get("step")
    ok = all(text(name, f) for f in ("service", "namespace", "rollout")) and text(digest, "canaryHash") and text(digest, "stableHash") \
        and isinstance(step, int) and not isinstance(step, bool) and step >= 0 and isinstance(body.get("finalStep"), bool)
    return {f: body[f] for f in ("service", "namespace", "rollout", "canaryHash", "stableHash", "step", "finalStep")} if ok else None


def build_input(k):
    request = checked(k.event("Canary check requested") or {})
    if not request: k.stop("Rejected: the request is missing a field or has an unsafe value")
    now = k.now()
    r = k.fetch("Read rollout", "GET", kube(k, request), auth="bearer:KUBERNETES_TOKEN", soft=True)
    release = f"{request['namespace']}/{request['rollout']}/{request['canaryHash']}/{request['step']}"
    rows = k.sql_rows("Read earlier checks", "SELECT verdict, breach FROM canary_checks WHERE release_id = $1 ORDER BY id", [release])
    prom = k.setting("PROMETHEUS_URL", "https://prometheus.example.com") + "/api/v1/query"
    svc = f'service="{request["service"]}"'
    queries = [("Query request counts", f"sum by (rollouts_pod_template_hash, route) (increase(http_requests_total{{{svc}}}[10m]))"),
               ("Query error counts", f'sum by (rollouts_pod_template_hash, route) (increase(http_requests_total{{{svc},code=~"5.."}}[10m]))'),
               ("Query p99 latency", f"histogram_quantile(0.99, sum by (rollouts_pod_template_hash, le) (increase(http_request_duration_seconds_bucket{{{svc}}}[10m])))")]
    replies = [k.fetch(step, "GET", prom, query={"query": q}, auth="bearer:PROMETHEUS_TOKEN", soft=True) for step, q in queries]
    firing = k.fetch("Fetch firing alerts", "GET", k.setting("ALERTMANAGER_URL", "https://alertmanager.example.com") + "/api/v2/alerts",
                     query={"filter": svc, "active": "true", "silenced": "false"}, auth="bearer:ALERTMANAGER_TOKEN", soft=True)

    bad = next((i for i, x in enumerate(replies) if x.get("status") != "success"), None)
    error = f"{queries[bad][0]} failed" if bad is not None else "Fetch firing alerts failed" if isinstance(firing, dict) and "error" in firing else None
    counts, errors, p99 = [x["data"]["result"] if bad is None else [] for x in replies]
    canary, stable = request["canaryHash"], request["stableHash"]
    hashed = lambda s: s["metric"].get("rollouts_pod_template_hash")

    def side(digest, route):
        get = lambda series: rnd(float(next((s["value"][1] for s in series if hashed(s) == digest and s["metric"].get("route") == route), 0)))
        return {"requests": get(counts), "errors": get(errors)}

    def ms(digest):
        seconds = float(next((s["value"][1] for s in p99 if hashed(s) == digest), "nan"))
        return rnd(seconds * 1000) if math.isfinite(seconds) else None

    names = sorted({s["metric"]["route"] for s in counts if hashed(s) in (canary, stable)})
    status = r.get("status") or {}
    rollout = {"currentHash": status["currentPodHash"], "stableHash": status.get("stableRS", ""), "aborted": status.get("abort") is True} if isinstance(status, dict) and status.get("currentPodHash") else None
    alerts = sorted({a["labels"]["alertname"] for a in (firing if isinstance(firing, list) else []) if a.get("labels", {}).get("alertname")})
    history = [{"verdict": h["verdict"], "breach": h.get("breach") is True} for h in rows if h.get("verdict")]
    return {"now": now, "request": request, "rollout": rollout, "metricsError": error,
            "routes": [{"route": n, "canary": side(canary, n), "baseline": side(stable, n)} for n in names],
            "latency": {"canaryMs": ms(canary), "baselineMs": ms(stable)}, "alerts": alerts, "history": history,
            "settings": {key: k.setting(re.sub(r"([A-Z])", r"_\1", key).upper(), value) for key, value in SETTINGS.items()}}


# Decide

def rate(s): return s["errors"] / s["requests"] if s["requests"] > 0 else 0


def z_score(c, b):
    """Two-proportion z score: standard errors by which the canary's error rate is above the baseline's."""
    if not (c["requests"] > 0 and b["requests"] > 0): return 0
    p = (c["errors"] + b["errors"]) / (c["requests"] + b["requests"])
    se = math.sqrt(p * (1 - p) * (1 / c["requests"] + 1 / b["requests"]))
    return rnd((rate(c) - rate(b)) / se, 2) if se > 0 else 0


def run(data):
    req, cfg, routes, history, rollout = data["request"], data["settings"], data["routes"], data["history"], data["rollout"]
    canary, baseline = [{f: sum(r[side][f] for r in routes) for f in ("requests", "errors")} for side in ("canary", "baseline")]
    pct = lambda s: rnd(rate(s) * 100, 2)
    stats = {"canaryRequests": canary["requests"], "canaryErrorPct": pct(canary), "baselineRequests": baseline["requests"], "baselineErrorPct": pct(baseline), "z": z_score(canary, baseline)}

    def answer(verdict, reasons, breach=False, waiting=False):
        return {"verdict": verdict, "reasons": reasons, "breach": breach, "waiting": waiting,
                "releaseId": f"{req['namespace']}/{req['rollout']}/{req['canaryHash']}/{req['step']}", "stats": stats,
                "retryAfterSeconds": cfg["retryAfterSeconds"] if verdict in ("hold", "ask") else 0,
                "message": f"Canary {req['service']} step {req['step']}: {verdict.upper()}. {' '.join(reasons)} Canary {num(stats['canaryErrorPct'])}% errors of {canary['requests']} requests, "
                           f"baseline {num(stats['baselineErrorPct'])}% of {baseline['requests']}."}

    if rollout and (rollout["aborted"] or rollout["currentHash"] != req["canaryHash"] or rollout["stableHash"] == req["canaryHash"]):
        return answer("stale", ["The rollout was aborted, finished or replaced since this check was requested."])
    # A canary that is clearly broken goes back at once, without waiting for more traffic or a second look.
    if canary["requests"] >= cfg["severeMinRequests"] and canary["errors"] >= cfg["severeMinErrors"] and rate(canary) * 100 >= cfg["severeErrorPct"] and rate(canary) >= 3 * rate(baseline):
        return answer("rollback", ["Severe error rate."], True)

    breaches = []
    enough = canary["requests"] >= cfg["minRequests"] and baseline["requests"] >= cfg["minRequests"]
    if enough and (rate(canary) - rate(baseline)) * 100 >= cfg["maxErrorGapPct"] and stats["z"] >= 2.58:
        breaches.append(f"Errors are higher than baseline (z {num(stats['z'])}).")
    for r in routes:  # one broken route can hide inside a healthy total; many routes are tested, so the bar is higher
        c, b = r["canary"], r["baseline"]
        z = z_score(c, b)
        if c["requests"] >= 100 and b["requests"] >= 100 and c["errors"] >= 10 and (rate(c) - rate(b)) * 100 >= 2 and z >= 3.29:
            breaches.append(f"Route {r['route']} fails {num(pct(c))}% against {num(pct(b))}% (z {num(z)}).")
    c_ms, b_ms = data["latency"]["canaryMs"], data["latency"]["baselineMs"]
    if enough and c_ms is not None and b_ms is not None and c_ms >= cfg["maxLatencyRatio"] * b_ms and c_ms - b_ms >= cfg["minLatencyGapMs"]:
        breaches.append(f"p99 latency is {c_ms} ms against {b_ms} ms.")

    judged = [h for h in history if h["verdict"] not in ("approved", "declined", "waiting")]
    if breaches:  # noise rarely repeats, so a second breach in a row is acted on
        if judged and judged[-1]["breach"]: return answer("rollback", [*breaches, "Second breach in a row."], True)
        return answer("hold", breaches, True)

    said = {h["verdict"] for h in history}
    if "approved" in said: return answer("promote", ["A person approved this step and no check is failing."])
    if "ask" in said and "declined" not in said: return answer("hold", ["Waiting for a person to decide."], waiting=True)

    blockers = []
    if data["metricsError"]: blockers.append(f"Metrics could not be read: {data['metricsError']}.")
    if not rollout: blockers.append("The rollout could not be read.")
    if not data["metricsError"] and not enough: blockers.append(f"Not enough traffic yet: {cfg['minRequests']} requests are needed on each side.")
    if rate(baseline) * 100 >= cfg["severeErrorPct"]: blockers.append("The baseline is failing too, so this is not a fair comparison.")
    if data["alerts"]: blockers.append(f"Alerts are firing: {', '.join(data['alerts'])}.")
    if blockers:
        holds = 0
        for h in reversed(judged):
            if h["verdict"] != "hold": break
            holds += 1
        return answer("ask", [*blockers, f"Held {holds} times already."]) if holds >= cfg["maxHolds"] else answer("hold", blockers)
    if req["finalStep"]: return answer("ask", ["All checks pass. This is the last step before full traffic."])
    return answer("promote", ["All checks pass."])


# Act

def abort(k, data, out):
    req, channel = data["request"], k.setting("SLACK_CHANNEL", "#releases")
    try:
        reply = k.send("Abort rollout", "PATCH", kube(k, req) + "/status", {"status": {"abort": True}}, headers={"content-type": "application/merge-patch+json"}, auth="bearer:KUBERNETES_TOKEN")
    except (RuntimeError, OSError) as e:
        reply = {"error": str(e)}
    if reply.get("error"):
        body = {"event_action": "trigger", "dedup_key": f"canary:{out['releaseId']}", "payload": {
            "summary": f"Canary abort failed: {req['service']}", "source": req["rollout"], "severity": "critical", "custom_details": {"verdict": out["message"]}}}
        k.send("Page: abort failed", "POST", PAGERDUTY, {**body, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else body)
        return
    k.slack("Report rollback", channel, f"{out['message']} The rollout is aborted.")
    k.send("Open follow-up ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
        "summary": f"Canary rolled back: {req['service']} {req['canaryHash']}", "description": out["message"]}})


def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#releases")
    record = lambda step, verdict, breach: k.sql_write(step, INSERT, [out["releaseId"], verdict, breach, " ".join(out["reasons"])])
    record("Record check", "waiting" if out["waiting"] else out["verdict"], out["breach"])
    if out["verdict"] == "hold" and out["breach"]:
        k.slack("Warn release channel", channel, out["message"])
    elif out["verdict"] == "ask":
        if k.approval("Ask release owner", channel, f"{out['message']}\n\nContinue the rollout? Declining aborts it."):
            record("Record approval", "approved", False)
        else:
            record("Record decline", "declined", False)
            abort(k, data, out)
    elif out["verdict"] == "rollback":
        abort(k, data, out)


if __name__ == "__main__":
    main(build_input, run, act)
