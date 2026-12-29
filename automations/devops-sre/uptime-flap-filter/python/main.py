"""Hold back uptime alerts until they mean something. See ../README.md."""
import os
import sys
import time
from datetime import datetime
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

GLOBALPING = "https://api.globalping.io/v1/measurements"
ISO = """'YYYY-MM-DD"T"HH24:MI:SS"Z"'"""
SAVE_EVENT = """INSERT INTO uptime_events (monitor_id, status, at, detail) VALUES ($1::int, $2, $3::timestamptz, $4) ON CONFLICT (monitor_id, at, status) DO NOTHING RETURNING id::int AS "eventId\""""
CARD = """SELECT m.id AS "monitorId", c.tier, c.team_channel AS "channel", c.depends_on AS "dependsOn", c.probe_host AS "probeHost", c.probe_path AS "probePath", s.status
FROM (SELECT $1::int AS id) m LEFT JOIN monitor_cards c ON c.monitor_id = m.id LEFT JOIN monitor_state s ON s.monitor_id = m.id"""
HISTORY = f"""SELECT id::int AS id, status, to_char(at AT TIME ZONE 'UTC', {ISO}) AS at
FROM uptime_events WHERE monitor_id = $1::int AND at > now() - interval '24 hours' ORDER BY uptime_events.at, uptime_events.id"""
STATES = f"""SELECT monitor_id AS "monitorId", name, status, paged, to_char(since AT TIME ZONE 'UTC', {ISO}) AS since
FROM monitor_state WHERE status <> 'ok' ORDER BY monitor_id"""
SAVE_STATE = """INSERT INTO monitor_state AS m (monitor_id, name, status, paged, since) VALUES ($1::int, $2, $3, $4::boolean, $5::timestamptz)
ON CONFLICT (monitor_id) DO UPDATE SET name = EXCLUDED.name, status = EXCLUDED.status, paged = EXCLUDED.paged, since = EXCLUDED.since
WHERE m.status <> EXCLUDED.status RETURNING monitor_id AS "monitorId\""""
LATE_PAGE = """UPDATE monitor_state SET paged = true WHERE monitor_id = $1::int AND status = 'down' AND since = $2::timestamptz AND NOT paged RETURNING monitor_id AS "monitorId\""""


# Collect

def wait(k, seconds):
    if k.live: time.sleep(seconds)


def vote(r):
    """What one outside probe says. 401, 403 and 429 mean that the probe was blocked, which says nothing about the service."""
    if r["status"] == "failed": return "failed" if r.get("failureSource") == "target" else ""
    if r["status"] != "finished" or r["statusCode"] in (401, 403, 429): return ""
    return "ok" if r["statusCode"] < 400 else "failed"


def ask_outside(k, card):
    started = k.fetch("Start outside check", "POST", GLOBALPING, soft=True, body={
        "type": "http", "target": card["probeHost"], "locations": [{"continent": "EU"}, {"continent": "NA"}, {"continent": "AS"}],
        "measurementOptions": {"protocol": "HTTPS", "request": {"method": "GET", "path": card.get("probePath") or "/"}}})
    if not started.get("id"): return None
    wait(k, 15)
    reply = k.fetch("Read outside result", "GET", f"{GLOBALPING}/{quote(started['id'], safe='')}", soft=True)
    votes = [v for v in (vote(r["result"]) for r in reply.get("results") or []) if v]
    return {"ok": votes.count("ok"), "failed": votes.count("failed")} if len(votes) >= 2 else None


def build_input(k):
    body = k.event("Uptime Kuma webhook") or {}
    beat, monitor = body.get("heartbeat"), body.get("monitor")
    # A test message has no heartbeat. Pending and maintenance are not outages.
    if not beat or not monitor or beat.get("status") not in (0, 1) or not beat.get("time"): k.stop("Not an up or down message")
    ident, status = beat["monitorID"], "up" if beat["status"] == 1 else "down"
    at, detail = beat["time"][:19].replace(" ", "T") + "Z", (beat.get("msg") or "")[:300]
    saved = k.sql_write("Save event", SAVE_EVENT, [ident, status, at, detail])
    if not saved: k.stop("This event was delivered before")

    cfg = {name: k.setting(env, default) for name, env, default in (
        ("windowMinutes", "WINDOW_MINUTES", 60), ("flapStart", "FLAP_START", 6), ("flapDownMinutes", "FLAP_DOWN_MINUTES", 10), ("flapUpMinutes", "FLAP_UP_MINUTES", 20),
        ("blipNotice", "BLIP_NOTICE", 4), ("monitorChannel", "MONITOR_CHANNEL", "#monitoring-host"))}
    card = k.sql_rows("Read monitor card", CARD, [ident])[0]
    if card.get("status") == "flapping": wait(k, 60 * (cfg["flapDownMinutes"] if status == "down" else cfg["flapUpMinutes"]))
    else: wait(k, k.setting("DOWN_SECONDS", 90) if status == "down" else k.setting("UP_SECONDS", 300))  # most blips are over before this ends

    history, states = k.sql_rows("Read last 24 hours", HISTORY, [ident]), k.sql_rows("Read open states", STATES)
    own = next((s for s in states if s["monitorId"] == ident), None)
    probe = status == history[-1]["status"] == "down" and not (own and own["status"] == "down") and card.get("probeHost")
    outside = ask_outside(k, card) if probe else None
    return {"now": k.now(), "event": {"id": saved[0]["eventId"], "status": status, "at": at, "detail": detail},
            "monitor": {"id": ident, "name": monitor["name"], "tier": card.get("tier") or 3, "channel": card.get("channel") or k.setting("DEFAULT_CHANNEL", "#uptime"), "dependsOn": card.get("dependsOn")},
            "state": {f: own[f] for f in ("status", "paged", "since")} if own else {"status": "ok", "paged": False, "since": None},
            "history": history, "neighbours": [{f: s[f] for f in ("monitorId", "name", "status")} for s in states if s is not own], "outside": outside, "settings": cfg}


# Decide

def minutes(start, end):
    parse = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00"))
    return int((parse(end) - parse(start)).total_seconds() // 60)


def span(m): return f"{m} min" if m < 60 else f"{m // 60} h {m % 60} min"


def run(data):
    now, event, monitor, state, cfg, outside = (data[f] for f in ("now", "event", "monitor", "state", "settings", "outside"))
    history = data["history"]
    changes = [h for i, h in enumerate(history) if i == 0 or h["status"] != history[i - 1]["status"]]  # a repeated "down" message is not a change
    current, name, key = changes[-1], f"*{monitor['name']}*", f"uptime-{monitor['id']}"
    recent = [c for c in changes if minutes(c["at"], now) < cfg["windowMinutes"]]
    others = any(n["status"] == "local" for n in data["neighbours"])  # one report is enough when the monitoring host loses its own network
    quiet = lambda reason, **more: {"route": "quiet", "reason": reason, "channel": "", "text": "", "next": None, "page": None, "ticket": None, "checkBack": False, **more}
    move = lambda reason, status, since, **more: quiet(reason, **{"route": "act", "next": {"status": status, "since": since, "paged": False}, "channel": monitor["channel"], **more})

    # Checked first: during fast flapping every event is overtaken by the next one, and no run would ever speak.
    if state["status"] != "flapping" and len(recent) >= cfg["flapStart"]:
        reason, since = f"{len(recent)} changes in {cfg['windowMinutes']} minutes", recent[0]["at"]
        listed = "\n".join(f"{c['at'][11:19]} UTC {c['status']}" for c in recent)
        return move(reason, "flapping", since, next={"status": "flapping", "since": since, "paged": state["paged"]},
                   text=f":wavy_dash: {name} is flapping: {reason}. Further up and down messages are held back until it is stable. "
                        f"You will hear about it again if it stays down for {cfg['flapDownMinutes']} minutes or up for {cfg['flapUpMinutes']} minutes.",
                   ticket={"summary": f"{monitor['name']} is flapping", "description": f"{listed}\n\nLook for a restart loop, a health check with a short timeout, or one bad server behind a load balancer."})
    if current["status"] != event["status"] or any(c["at"] > event["at"] for c in changes): return quiet("a newer change overtook this event")

    if event["status"] == "up":
        if state["status"] == "ok":
            outages = sum(c["status"] == "down" for c in changes)
            reason = f"short outage number {outages} in 24 hours"
            if outages != cfg["blipNotice"]: return quiet(reason)
            return quiet(reason, route="notice", channel=monitor["channel"],
                         text=f":mag: {name} had {outages} short outages in 24 hours. None lasted long enough for an alert, but together they deserve a look.")
        lasted = span(minutes(state["since"], current["at"]))
        said = {"down": f":white_check_mark: {name} is up again after {lasted}.", "flapping": f":white_check_mark: {name} is stable again. It was flapping for {lasted}.",
                "local": "" if others else f":white_check_mark: The monitoring host can reach {name} again after {lasted}. No other monitor is affected now.", "dependent": ""}[state["status"]]
        return move(f"stable after {state['status']}", "ok", current["at"], text=said, channel=cfg["monitorChannel"] if state["status"] == "local" else monitor["channel"],
                   page={"event_action": "resolve", "dedup_key": key} if state["paged"] else None)

    if state["status"] == "down": return quiet("this outage is already reported")
    parent = next((n for n in data["neighbours"] if n["monitorId"] == monitor["dependsOn"] and n["status"] == "down"), None)
    if parent:
        return move(f"{parent['name']} is down", "dependent", current["at"], text=f":link: {name} is down together with {parent['name']}, which it depends on. Only {parent['name']} is alerted.")
    asked = outside["ok"] + outside["failed"] if outside else 0
    if outside and outside["ok"] > outside["failed"]:
        return move("reachable from outside", "local", current["at"], channel=cfg["monitorChannel"], text="" if others else
                   f":satellite: The monitoring host cannot reach {name}, but {outside['ok']} of {asked} probes elsewhere can. Check the network of the monitoring host. Nobody was alerted.")
    proof = f"{outside['failed']} of {asked} probes in other places fail too" if outside else "not confirmed from outside"
    page_now = monitor["tier"] == 1
    page = {"event_action": "trigger", "dedup_key": key, "payload": {"summary": f"{monitor['name']} is down", "source": monitor["name"], "severity": "critical", "timestamp": current["at"],
                                                                     "custom_details": {"error": event["detail"], "proof": proof}}}
    return move(proof, "down", current["at"], next={"status": "down", "since": current["at"], "paged": page_now or state["paged"]}, checkBack=not page_now and not state["paged"],
               text=f":red_circle: {name} has been down for {span(minutes(current['at'], now))} ({proof}). {event['detail'] or 'No error text.'}", page=page if page_now else None)


# Act

def pager(k, step, body):
    k.send(step, "POST", "https://events.pagerduty.com/v2/enqueue", {**body, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else body)


def act_on(k, data, out):
    monitor, state = data["monitor"], out["next"]
    if out["page"]: pager(k, "Open or close page", out["page"])  # before the state is saved, because PagerDuty joins repeats and a lost page is worse
    changed = k.sql_write("Save new state", SAVE_STATE, [monitor["id"], monitor["name"], state["status"], state["paged"], state["since"]])
    if not changed or not out["text"]: return
    k.slack("Post to team", out["channel"], out["text"])
    if out["ticket"]:
        k.send("Open flapping ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
            "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, **out["ticket"]}})
    if not out["checkBack"]: return
    late = k.setting("PAGE_AFTER_MINUTES", 30)
    wait(k, late * 60)
    if not k.sql_write("Claim late page", LATE_PAGE, [monitor["id"], state["since"]]): return
    pager(k, "Page after all", {"event_action": "trigger", "dedup_key": f"uptime-{monitor['id']}", "payload": {
        "summary": f"{monitor['name']} is still down after {late} minutes", "source": monitor["name"], "severity": "error", "timestamp": state["since"]}})
    k.slack("Say that it was paged", out["channel"], f":rotating_light: *{monitor['name']}* is still down. The person on call was paged.")


def act(k, data, out):
    k.sql_write("Log decision", "UPDATE uptime_events SET action = $2, reason = $3 WHERE id = $1::int RETURNING id",
                [data["event"]["id"], out["next"]["status"] if out["next"] else out["route"], out["reason"]])
    if out["route"] == "notice": k.slack("Mention repeated blips", out["channel"], out["text"])
    if out["route"] == "act": act_on(k, data, out)


if __name__ == "__main__":
    main(build_input, run, act)
