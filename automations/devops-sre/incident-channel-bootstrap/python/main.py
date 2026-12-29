"""Open one Slack channel for each serious PagerDuty incident. See ../README.md."""
import re
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

EVENTS = {"incident.triggered", "incident.priority_updated", "incident.acknowledged", "incident.escalated", "incident.reopened", "incident.resolved"}
PD_JSON = {"accept": "application/vnd.pagerduty+json;version=2"}
PD_AUTH = "header:Authorization:PAGERDUTY_AUTH"  # the value is "Token token=..."
SLACK_AUTH = "bearer:SLACK_BOT_TOKEN"
ISO = """'YYYY-MM-DD"T"HH24:MI:SS"Z"'"""
CHANNELS = f"""SELECT incident_id AS "incidentId", parent_id AS "parentId", service_id AS "serviceId", channel_id AS "channelId", channel_name AS "channelName", priority,
  to_char(opened_at AT TIME ZONE 'UTC', {ISO}) AS "openedAt", to_char(closed_at AT TIME ZONE 'UTC', {ISO}) AS "closedAt"
FROM incident_channels WHERE channel_id IS NOT NULL AND (incident_id = $1 OR (service_id = $2 AND closed_at IS NULL)) ORDER BY incident_id"""
CARD = """SELECT service_id AS "serviceId", tier, runbook_url AS "runbookUrl", dashboard_url AS "dashboardUrl" FROM service_cards WHERE service_id = $1"""
CLAIM = """INSERT INTO incident_channels AS c (incident_id, service_id, priority, claimed_at) VALUES ($1, $2, nullif($3, 'null'), now())
ON CONFLICT (incident_id) DO UPDATE SET claimed_at = now(), priority = EXCLUDED.priority, parent_id = NULL, channel_id = NULL
WHERE c.parent_id IS NOT NULL OR (c.channel_id IS NULL AND c.claimed_at < now() - interval '2 minutes')
RETURNING incident_id AS "incidentId\""""
LINK = """INSERT INTO incident_channels (incident_id, parent_id, service_id, priority, channel_id, channel_name, claimed_at, opened_at)
SELECT $1, incident_id, service_id, nullif($2, 'null'), channel_id, channel_name, now(), now() FROM incident_channels WHERE channel_id = $3 AND parent_id IS NULL
ON CONFLICT (incident_id) DO NOTHING RETURNING incident_id"""


# Collect

def parse(iso): return datetime.fromisoformat(iso.replace("Z", "+00:00")).astimezone(timezone.utc)


def build_input(k):
    e = (k.event("PagerDuty webhook") or {}).get("event") or {}
    d = e.get("data") or {}
    ref = lambda key, field: (d.get(key) or {}).get(field)
    if not (e.get("event_type") in EVENTS and e.get("id") and d.get("id") and d.get("number") and ref("service", "id") and ref("escalation_policy", "id") and d.get("created_at")):
        k.stop("Not an event this automation handles")
    service, incident_id = ref("service", "id"), d["id"]
    # An event that waits for an answer from triage may run again, because the live program stops while it waits.
    if not k.sql_write("Record event", """INSERT INTO incident_events (event_id, incident_id, event_type) VALUES ($1, $2, $3) ON CONFLICT (event_id) DO UPDATE SET received_at = now() WHERE incident_events.action = 'ask' RETURNING event_id AS "eventId\"""",
                       [e["id"], incident_id, e["event_type"]]):
        k.stop("This event was already handled")
    channels = k.sql_rows("Read incident channels", CHANNELS, [incident_id, service])
    card = next(iter(k.sql_rows("Read service card", CARD, [service])), {})
    oncalls = k.fetch("Fetch on-call people", "GET", "https://api.pagerduty.com/oncalls", headers=PD_JSON, auth=PD_AUTH,
                      query={"escalation_policy_ids[]": ref("escalation_policy", "id"), "include[]": "users", "limit": "100"})["oncalls"]
    alerts = k.fetch("Fetch alerts", "GET", f"https://api.pagerduty.com/incidents/{quote(incident_id, safe='')}/alerts", headers=PD_JSON, auth=PD_AUTH, query={"limit": "25"}, soft=True)
    return {
        "now": k.now(), "event": {"id": e["id"], "type": e["event_type"]},
        "incident": {"id": incident_id, "number": d["number"], "title": d.get("title") or "Untitled incident", "status": d["status"], "urgency": d.get("urgency") or "high",
                     "priority": ref("priority", "summary"), "createdAt": parse(d["created_at"]).strftime("%Y-%m-%dT%H:%M:%S.000Z"), "url": d["html_url"],
                     "bridgeUrl": ref("conference_bridge", "conference_url")},
        "service": {"id": service, "name": ref("service", "summary"), "tier": card.get("tier") or 3, "runbookUrl": card.get("runbookUrl"), "dashboardUrl": card.get("dashboardUrl")},
        "channels": channels,
        "oncalls": [{"userId": o["user"]["id"], "name": o["user"].get("name") or o["user"]["summary"], "email": o["user"].get("email"), "level": o["escalation_level"]} for o in oncalls],
        "alerts": [a["summary"] for a in alerts.get("alerts") or [] if a.get("summary")],
        "settings": {"priorityOrder": k.setting("PRIORITY_ORDER", ["P1", "P2", "P3", "P4", "P5"]), "openAt": k.setting("OPEN_AT", "P2"), "askAt": k.setting("ASK_AT", "P3"),
                     "joinMinutes": k.setting("JOIN_MINUTES", 60), "reviewMinutes": k.setting("REVIEW_MINUTES", 60)}}


# Decide

def esc(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def minutes(start, end): return int((parse(end) - parse(start)).total_seconds() // 60)
def span(m): return f"{m} min" if m < 60 else f"{m // 60} h {m % 60} min"


def channel_name(number, title):
    """Slack allows lowercase letters, digits, hyphens and underscores, 80 characters at most."""
    slug = re.sub(r"[^a-z0-9]+", "-", title.lower())[:50].strip("-")
    return f"inc-{number}-{slug}" if slug else f"inc-{number}"


def responders(oncalls, max_level):
    """The same person can be on call through several schedules. Keep the lowest level."""
    best = {}
    for o in oncalls:
        if o["level"] <= max_level and (o["userId"] not in best or o["level"] < best[o["userId"]]["level"]): best[o["userId"]] = o
    return sorted(best.values(), key=lambda o: (o["level"], o["userId"]))


def choose(data):
    """(action, reason, target channel)"""
    incident, service, channels, cfg, kind = data["incident"], data["service"], data["channels"], data["settings"], data["event"]["type"]
    order = cfg["priorityOrder"]
    rank_of = lambda p: order.index(p) if p in order else len(order)  # an unknown or missing priority ranks below every known one
    rank, label = rank_of(incident["priority"]), incident["priority"] or "no priority"
    own = next((c for c in channels if c["incidentId"] == incident["id"]), None)
    mine = own if own and not own["parentId"] else None

    if kind == "incident.resolved":
        if mine and not mine["closedAt"]: return "close", "resolved", mine
        return "ignore", "the channel is already closed" if mine else "no channel of its own", None
    if incident["status"] == "resolved": return "ignore", "the incident is already resolved", None
    if mine:
        if mine["closedAt"]: return ("update", "reopened", mine) if kind == "incident.reopened" else ("ignore", "the channel is already closed", None)
        if mine["priority"] != incident["priority"]: return "update", f"priority changed from {mine['priority'] or 'none'} to {label}", mine
        return "ignore", "the channel is already open", None

    action = "ignore"
    if rank <= rank_of(cfg["openAt"]): action = "open"
    elif service["tier"] == 1 and (rank < len(order) and rank <= rank_of(cfg["askAt"]) or rank == len(order) and incident["urgency"] == "high"): action = "ask"
    if action == "ignore": return action, f"{label} on a tier {service['tier']} service does not need a channel", None

    if own:
        parent = next((c for c in channels if c["incidentId"] == own["parentId"]), None)
        if not parent or action != "open" or rank >= rank_of(parent["priority"]): return "ignore", "already linked to another incident channel", None
        return "open", f"now {label}, above the incident it was linked to", None
    # Several incidents on one service within a short time are usually one problem.
    siblings = [c for c in channels if not c["parentId"] and not c["closedAt"] and c["serviceId"] == service["id"]
                and minutes(c["openedAt"], data["now"]) <= cfg["joinMinutes"] and rank_of(c["priority"]) <= rank]
    if siblings:
        newest = max(siblings, key=lambda c: c["openedAt"])
        return "join", f"#{newest['channelName']} is open for the same service", newest
    return action, f"{label} is at or above {cfg['openAt']}" if action == "open" else f"{label} on a tier 1 service", None


def brief(data, title, link, people):
    incident, service, alerts = data["incident"], data["service"], data["alerts"]
    shown = [f"- {esc(a)}" for a in alerts[:3]] + ([f"- and {len(alerts) - 3} more"] if len(alerts) > 3 else [])
    listed = ", ".join(f"{esc(p['name'])} (level {p['level']})" for p in people) or "nobody found, page the duty manager"
    lines = [f"*{title}*", f"{esc(service['name'])} (tier {service['tier']}), {incident['status']} since {incident['createdAt'][11:16]} UTC. {link}", f"On call: {listed}"]
    lines += ["Alerts:", *shown] if shown else ["No alert details were available."]
    lines.append(f"Runbook: {service['runbookUrl']}" if service["runbookUrl"] else "No runbook is registered for this service.")
    if service["dashboardUrl"]: lines.append(f"Dashboard: {service['dashboardUrl']}")
    if incident["bridgeUrl"]: lines.append(f"Call: {incident['bridgeUrl']}")
    return "\n".join(lines)


def run(data):
    incident, service, cfg = data["incident"], data["service"], data["settings"]
    action, reason, target = choose(data)
    top, label = cfg["priorityOrder"][0], incident["priority"] or "No priority"
    title, link = f"{label}: {esc(incident['title'])}", f"<{incident['url']}|PagerDuty #{incident['number']}>"
    people = responders(data["oncalls"], 2 if incident["priority"] == top else 1) if action in ("open", "ask", "update") else []
    age = minutes(target["openedAt"] if target else incident["createdAt"], data["now"])

    text = ""
    if action in ("open", "ask"): text = brief(data, title, link, people)
    elif action == "join":
        text = (f"Another incident on {esc(service['name'])}: *{title}*. {link}\nIt is tracked here because this channel opened {span(age)} ago. "
                "If it is a separate problem, raise its priority in PagerDuty and it gets its own channel.")
    elif action == "update": text = f"*{title}*\nThis incident was updated: {reason}. {link}"
    elif action == "close": text = f"Resolved after {span(age)}: *{title}*. {link}\nWrite down what is still unclear while it is fresh."

    # A review is due after every top incident, and after any other that ran long.
    review = action == "close" and (target["priority"] == top or age >= cfg["reviewMinutes"])
    name = channel_name(incident["number"], incident["title"]) if action in ("open", "ask") else target["channelName"] if target else None
    return {"action": action, "reason": reason, "channelName": name, "channelId": target["channelId"] if target else None,
            "people": [{f: p[f] for f in ("name", "email", "level")} for p in people], "text": text,
            "topic": f"{'RESOLVED' if action == 'close' else label} | {service['name']} | {incident['url']}"[:250], "review": review, "minutes": age}


# Act

def create_channel(k, data, out):
    """Returns the saved channel, or None when another run opens it or Slack refuses."""
    incident = data["incident"]
    if not k.sql_write("Claim incident", CLAIM, [incident["id"], data["service"]["id"], incident["priority"]]): return None
    url = "https://slack.com/api/conversations.create"
    made = k.send("Create channel", "POST", url, {"name": out["channelName"], "is_private": False}, auth=SLACK_AUTH)
    if not made["ok"]: made = k.send("Create under second name", "POST", url, {"name": out["channelName"] + "-b", "is_private": False}, auth=SLACK_AUTH)
    if not made["ok"]:
        k.slack("Report failure", k.setting("FEED_CHANNEL", "#incidents"), f":warning: No channel could be created for this incident (Slack said {made['error']}). Use this channel.\n{out['text']}")
        return None
    return k.sql_write("Save channel", """UPDATE incident_channels SET channel_id = $2, channel_name = $3, opened_at = now(), closed_at = NULL WHERE incident_id = $1
RETURNING channel_id AS "channelId", channel_name AS "channelName\"""", [incident["id"], made["channel"]["id"], made["channel"]["name"]])[0]


def topic(k, step, channel, text): k.send(step, "POST", "https://slack.com/api/conversations.setTopic", {"channel": channel, "topic": text}, auth=SLACK_AUTH)


def bring_in(k, data, out, saved):
    channel, manager = saved["channelId"], k.setting("DUTY_MANAGER_EMAIL", "duty-manager@example.com")
    people = [p for p in out["people"] if p["email"]]
    if all(p["email"] != manager for p in people): people.append({"name": "Duty manager", "email": manager})
    users, missing = [], [p["name"] for p in out["people"] if not p["email"]]
    for i, p in enumerate(people):
        r = k.fetch("Find in Slack", "GET", "https://slack.com/api/users.lookupByEmail", query={"email": p["email"]}, auth=SLACK_AUTH, item=i)
        if r["ok"] and not r["user"].get("deleted"): users.append(r["user"]["id"])
        else: missing.append(p["name"])
    if users: k.send("Invite people", "POST", "https://slack.com/api/conversations.invite", {"channel": channel, "users": ",".join(users), "force": True}, auth=SLACK_AUTH)
    note = f"\n:warning: Not reachable in Slack: {', '.join(missing)}. Phone them." if missing else ""
    posted = k.slack("Post brief", channel, out["text"] + note)
    topic(k, "Set topic", channel, out["topic"])
    if out["action"] == "update": return
    k.send("Pin brief", "POST", "https://slack.com/api/pins.add", {"channel": channel, "timestamp": posted["message"]["ts"]}, auth=SLACK_AUTH)
    k.slack("Announce in feed", k.setting("FEED_CHANNEL", "#incidents"), f"Incident channel <#{channel}> is open. {out['topic']}")
    k.send("Note in PagerDuty", "POST", f"https://api.pagerduty.com/incidents/{quote(data['incident']['id'], safe='')}/notes", {"note": {"content": f"Slack channel: #{saved['channelName']}"}},
           headers={**PD_JSON, "From": k.setting("PAGERDUTY_FROM", "incident-bot@example.com")}, auth=PD_AUTH)


def act(k, data, out):
    incident, action = data["incident"], out["action"]
    k.sql_write("Log decision", "UPDATE incident_events SET action = $2, reason = $3 WHERE event_id = $1 RETURNING event_id", [data["event"]["id"], action, out["reason"]])
    if action == "ask" and not k.approval("Ask triage", k.setting("TRIAGE_CHANNEL", "#incident-triage"), f"{out['text']}\n\nOpen an incident channel? Reason for asking: {out['reason']}."):
        k.sql_write("Log declined", "UPDATE incident_events SET action = 'declined' WHERE event_id = $1 RETURNING event_id", [data["event"]["id"]])
    elif action in ("open", "ask"):
        saved = create_channel(k, data, out)
        if saved: bring_in(k, data, out, saved)
    elif action == "update":
        bring_in(k, data, out, k.sql_write("Save new priority", """UPDATE incident_channels SET priority = nullif($2, 'null'), closed_at = NULL WHERE incident_id = $1
RETURNING channel_id AS "channelId", channel_name AS "channelName\"""", [incident["id"], incident["priority"]])[0])
    elif action == "join":
        k.slack("Post in open channel", out["channelId"], out["text"])
        k.sql_write("Link to that channel", LINK, [incident["id"], incident["priority"], out["channelId"]])
    elif action == "close":
        k.slack("Post resolution", out["channelId"], out["text"])
        topic(k, "Mark topic resolved", out["channelId"], out["topic"])
        k.sql_write("Close record", "UPDATE incident_channels SET closed_at = now() WHERE incident_id = $1 RETURNING incident_id", [incident["id"]])
        if out["review"]:
            k.send("Open review task", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
                "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                "summary": f"Incident review: #{incident['number']} {incident['title']}", "description": f"Lasted {out['minutes']} minutes. Slack channel: #{out['channelName']}. {incident['url']}"}})


if __name__ == "__main__":
    main(build_input, run, act)
