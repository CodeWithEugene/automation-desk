"""Alert deduplication and routing for Alertmanager. See ../README.md."""
import math
import re
import os
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

PAGERDUTY = "https://events.pagerduty.com/v2/enqueue"
LEVELS = {"page": "critical", "critical": "critical", "crit": "critical", "error": "error", "high": "error", "major": "error", "warning": "warning", "warn": "warning", "info": "info", "none": "info"}
PLACES = {"prod": "production", "live": "production", "production": "production"}
RANK = {"info": 0, "warning": 1, "error": 2, "critical": 3}
ICON = {"page": ":rotating_light:", "notify": ":warning:", "unstable": ":wavy_dash:", "resolve": ":white_check_mark:"}
SETTINGS = {
    "defaultChannel": ("DEFAULT_CHANNEL", "#alerts-triage"), "pageMaxTier": ("PAGE_MAX_TIER", 2), "reminderMinutes": ("REMINDER_MINUTES", {"critical": 60, "error": 240, "warning": 1440}),
    "flapWindowMinutes": ("FLAP_WINDOW_MINUTES", 60), "flapStart": ("FLAP_START", 6), "flapStop": ("FLAP_STOP", 3), "stormSize": ("STORM_SIZE", 4), "staleHours": ("STALE_HOURS", 24)}

DELIVERY_ID = "encode(sha256(convert_to($1, 'UTF8')), 'hex')"
CLAIM = f"""INSERT INTO alert_deliveries AS d (delivery_id, claimed_at, finished)
VALUES ({DELIVERY_ID}, now(), false)
ON CONFLICT (delivery_id) DO UPDATE SET claimed_at = now(), finished = false
WHERE (d.finished AND d.claimed_at < now() - interval '4 minutes') OR (NOT d.finished AND d.claimed_at < now() - interval '2 minutes')
RETURNING delivery_id AS "deliveryId\""""
ISO = """'YYYY-MM-DD"T"HH24:MI:SS"Z"'"""
STATE = f"""WITH mine AS (SELECT * FROM alert_state WHERE alert_key IN (SELECT jsonb_array_elements_text($1::jsonb)))
SELECT alert_key AS "alertKey", severity, notified_severity AS "notifiedSeverity", notified_open AS "notifiedOpen", open, changes, flapping, occurrences, page_key AS "pageKey",
  to_char(opened_at AT TIME ZONE 'UTC', {ISO}) AS "openedAt",
  to_char(last_seen_at AT TIME ZONE 'UTC', {ISO}) AS "lastSeenAt",
  to_char(last_notified_at AT TIME ZONE 'UTC', {ISO}) AS "lastNotifiedAt"
FROM alert_state
WHERE alert_key IN (SELECT alert_key FROM mine) OR page_key = $2 OR page_key IN (SELECT page_key FROM mine)
ORDER BY alert_key"""
ROUTES = "SELECT service, team, channel, tier FROM service_routes WHERE service IN (SELECT jsonb_array_elements_text($1::jsonb)) ORDER BY service"
WINDOWS = f"""SELECT service, environment, alertname, reason,
  to_char(starts_at AT TIME ZONE 'UTC', {ISO}) AS "startsAt",
  to_char(ends_at AT TIME ZONE 'UTC', {ISO}) AS "endsAt"
FROM maintenance_windows WHERE ends_at > now() ORDER BY starts_at, id"""
SAVE = """INSERT INTO alert_state (alert_key, severity, notified_severity, notified_open, open, opened_at, last_seen_at, last_notified_at, page_key, changes, flapping, occurrences)
SELECT "alertKey", severity, "notifiedSeverity", "notifiedOpen", open, "openedAt", "lastSeenAt", "lastNotifiedAt", "pageKey", changes, flapping, occurrences
FROM jsonb_to_recordset($1::jsonb) AS r("alertKey" text, severity text, "notifiedSeverity" text, "notifiedOpen" int, open jsonb, "openedAt" timestamptz, "lastSeenAt" timestamptz, "lastNotifiedAt" timestamptz, "pageKey" text, changes jsonb, flapping boolean, occurrences int)
ON CONFLICT (alert_key) DO UPDATE SET severity = EXCLUDED.severity, notified_severity = EXCLUDED.notified_severity, notified_open = EXCLUDED.notified_open, open = EXCLUDED.open, opened_at = EXCLUDED.opened_at,
  last_seen_at = EXCLUDED.last_seen_at, last_notified_at = EXCLUDED.last_notified_at, page_key = EXCLUDED.page_key, changes = EXCLUDED.changes, flapping = EXCLUDED.flapping, occurrences = EXCLUDED.occurrences
WHERE alert_state.last_seen_at <= EXCLUDED.last_seen_at
RETURNING alert_key"""
LOG = """INSERT INTO alert_decisions (alert_key, action, reason, service, team, decided_at)
SELECT "alertKey", action, reason, service, team, $2::timestamptz FROM jsonb_to_recordset($1::jsonb) AS r("alertKey" text, action text, reason text, service text, team text)
RETURNING id"""


# Collect

def instant(s):
    try: return datetime.fromisoformat(s)
    except (TypeError, ValueError): return None


def fnv(s):
    """FNV-1a keeps a shortened or cleaned key distinct from its neighbours."""
    h = 0x811C9DC5
    for b in s.encode(): h = (h ^ b) * 0x01000193 & 0xFFFFFFFF
    return f"{h:08x}"


def safe_key(raw):
    """PagerDuty allows 255 characters in a dedup key."""
    s = re.sub(r"[^\x21-\x7e]", "_", raw)
    return s if s == raw and len(s) <= 255 else f"{s[:240]}#{fnv(raw)}"


def text(*options): return next((v for v in options if isinstance(v, str) and v), "")


def find_problem(alerts):
    if not alerts: return "the payload has no alerts"
    for i, a in enumerate(alerts, 1):
        labels = a.get("labels") if isinstance(a, dict) else None
        if not (labels and a.get("status") in ("firing", "resolved") and text(a.get("fingerprint")) and text(labels.get("alertname")) and instant(a.get("startsAt"))):
            return f"alert {i} lacks a valid status, fingerprint, startsAt or alertname"
    return None


def normalise(a, key_labels):
    labels, notes = a["labels"], a.get("annotations") or {}
    environment = (text(labels.get("environment"), labels.get("env")) or "unknown").lower()
    return {
        "key": safe_key("|".join(f"{l}={labels[l]}" for l in key_labels if text(labels.get(l)))), "fingerprint": a["fingerprint"], "status": a["status"], "name": labels["alertname"],
        "service": text(labels.get("service"), labels.get("job")) or "unknown", "environment": PLACES.get(environment, environment), "severity": LEVELS.get(text(labels.get("severity")).lower(), "error"),
        "summary": text(notes.get("summary"), notes.get("description"), notes.get("message")), "runbookUrl": text(notes.get("runbook_url")), "sourceUrl": text(a.get("generatorURL")),
        "startsAt": instant(a["startsAt"]).astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")}


def build_input(k):
    body, now = k.event("Alertmanager webhook"), k.now()
    raw = body.get("alerts") if isinstance(body, dict) else None
    raw = raw if isinstance(raw, list) else []
    if problem := find_problem(raw):
        k.sql_write("Keep rejected payload", "INSERT INTO alert_rejects (problem, payload) VALUES ($1, $2::jsonb) RETURNING id", [problem, body])
        k.slack("Warn platform team", k.setting("PLATFORM_CHANNEL", "#platform"), f":warning: An alert delivery could not be read: {problem}. It is saved in alert_rejects. Check Alertmanager directly.")
        k.stop(f"Rejected: {problem}")

    group = text(body.get("groupKey"))
    delivery_text = "\n".join([text(body.get("receiver")), group, *sorted(f"{a['fingerprint']} {a['status']} {a['startsAt']}" for a in raw)])
    if not k.sql_write("Claim delivery", CLAIM, [delivery_text]):
        copy = k.sql_rows("Look up other copy", f"SELECT finished FROM alert_deliveries WHERE delivery_id = {DELIVERY_ID}", [delivery_text])
        if copy and copy[0]["finished"]: k.stop("Duplicate delivery")
        if not k.live: k.stop("Another run is handling this delivery")
        raise SystemExit("Another run is handling this delivery. Retry in 2 minutes")

    alerts = [normalise(a, k.setting("KEY_LABELS", ["alertname", "cluster", "namespace", "service", "environment"])) for a in raw]
    delivery = {"text": delivery_text, "stormKey": f"storm|{fnv(group)}", "truncated": body.get("truncatedAlerts") or 0}
    unique = lambda field: list(dict.fromkeys(a[field] for a in alerts))
    return {"now": now, "delivery": delivery, "alerts": alerts, "states": k.sql_rows("Read alert state", STATE, [unique("key"), delivery["stormKey"]]),
            "services": k.sql_rows("Read service routes", ROUTES, [unique("service")]), "windows": k.sql_rows("Read maintenance windows", WINDOWS),
            "settings": {name: k.setting(*source) for name, source in SETTINGS.items()}}


# Decide

def minutes(start, end): return (instant(end) - instant(start)).total_seconds() / 60
def escape(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")  # Slack's three control characters


def in_window(w, lead, now):
    fits = all(w[f] is None or w[f] == lead[g] for f, g in (("service", "service"), ("environment", "environment"), ("alertname", "name")))
    return fits and minutes(w["startsAt"], now) >= 0 and minutes(now, w["endsAt"]) > 0


def choose(lead, prior, is_open, was_open, severity, changes, flapping, may_page, window, now, cfg):
    """What to do about one alert key, given how many instances are open now and what people were already told."""
    p = prior or {}
    told, tell = p.get("lastNotifiedAt"), "page" if may_page else "notify"
    churn = f"{changes} changes in {cfg['flapWindowMinutes']} min"
    if not was_open and not is_open: return "ignore", "Resolved, but never opened here"
    if is_open and window: return "hold", f"Maintenance: {window['reason']}"
    if flapping:
        if is_open and may_page and not p.get("pageKey"): return "page", f"Unstable: {churn}"
        if not p.get("flapping") and severity != "info": return "unstable", f"Unstable: {churn}. Muted until it settles"
        return "hold", f"Still unstable: {churn}"
    if not is_open: return ("resolve", f"Resolved after {math.floor(minutes(p['openedAt'], now))} min") if told else ("hold", "Closed before anyone was told")
    if severity == "info": return "hold", "Info level is only recorded"
    if not was_open: return tell, "New"
    if not told: return tell, "Still firing, and nobody was told yet"
    if RANK[severity] > RANK[p["notifiedSeverity"]]: return tell, f"Raised from {p['notifiedSeverity']} to {severity}"
    if is_open >= 2 * max(1, p["notifiedOpen"]): return "notify", f"Spread from {p['notifiedOpen']} to {is_open} instances"
    if minutes(told, now) >= cfg["reminderMinutes"][severity]: return "notify", f"Still firing after {math.floor(minutes(p['openedAt'], now))} min"
    return "hold", f"Repeat for {lead['name']}"


def judge(key, alerts, prior, data):
    now, cfg, p = data["now"], data["settings"], prior or {}
    firing = [a for a in alerts if a["status"] == "firing"]
    lead = min(firing or alerts, key=lambda a: (-RANK[a["severity"]], a["fingerprint"]))
    live = {a["fingerprint"] for a in firing}
    gone = {a["fingerprint"] for a in alerts} - live
    before = p.get("open", [])
    is_open, was_open = sorted((set(before) | live) - gone), bool(before)
    severity = lead["severity"] if firing or not prior else p["severity"]
    stamp = now[:19] + "Z"
    changes = [c for c in p.get("changes", []) if minutes(c, now) < cfg["flapWindowMinutes"]] + ([stamp] if was_open != bool(is_open) else [])
    flapping = len(changes) >= cfg["flapStop" if p.get("flapping") else "flapStart"]
    owner = next((s for s in data["services"] if s["service"] == lead["service"]), None)
    route = owner or {"team": "unowned", "channel": cfg["defaultChannel"], "tier": 1}
    may_page = severity == "critical" and lead["environment"] == "production" and route["tier"] <= cfg["pageMaxTier"]
    window = next((w for w in data["windows"] if in_window(w, lead, now)), None)
    action, reason = choose(lead, prior, len(is_open), was_open, severity, len(changes), flapping, may_page, window, now, cfg)

    keep = p if (was_open or p.get("flapping")) and (is_open or flapping) else {}  # what people know carries over until the alert closes
    said = action in ("page", "notify", "unstable")
    state = {
        "alertKey": key, "severity": severity, "open": is_open, "changes": changes, "flapping": flapping,
        "notifiedSeverity": severity if said else keep.get("notifiedSeverity"), "notifiedOpen": len(is_open) if said else keep.get("notifiedOpen", 0),
        "lastNotifiedAt": stamp if said else keep.get("lastNotifiedAt"), "pageKey": key if action == "page" else keep.get("pageKey"),
        "openedAt": p["openedAt"] if was_open else lead["startsAt"], "lastSeenAt": stamp, "occurrences": p.get("occurrences", 0) + 1}
    return {"key": key, "lead": lead, "prior": p, "state": state, "action": action, "reason": reason, "severity": severity, "owned": bool(owner), "route": route}


def line(j, grouped):
    lead, state, action = j["lead"], j["state"], j["action"]
    rows = [f"{ICON[action]} *{escape(lead['name'])}* on {escape(lead['service'])} ({escape(lead['environment'])}, {j['severity']}, {len(state['open'])} open). {escape(j['reason'])}."
            + (" Grouped into one page." if action == "page" and grouped else "")]
    if action != "resolve":
        if lead["summary"]: rows.append(f"> {escape(lead['summary'])}")
        if lead["runbookUrl"]: rows.append(f"> Runbook: {escape(lead['runbookUrl'])}")
        if not j["owned"]: rows.append(f"> No owner on record. Add {escape(lead['service'])} to service_routes.")
        if action == "unstable" and state["pageKey"]: rows.append("> The page stays open. Close it by hand once this is fixed.")
    return "\n".join(rows)


def describe(j):
    lead = j["lead"]
    return {
        "dedupKey": j["state"]["pageKey"], "summary": f"{lead['name']} on {lead['service']}: {lead['summary'] or j['reason']}"[:1000], "source": lead["service"], "component": lead["service"],
        "group": lead["environment"], "class": lead["name"], "timestamp": lead["startsAt"], "links": [{"href": h, "text": t} for t, h in (("Runbook", lead["runbookUrl"]), ("Alert source", lead["sourceUrl"])) if h],
        "details": {"team": j["route"]["team"], "reason": j["reason"], "alerts": [j["key"]]}}


def run(data):
    now, delivery, cfg = data["now"], data["delivery"], data["settings"]
    recent = {s["alertKey"]: s for s in data["states"] if minutes(s["lastSeenAt"], now) <= cfg["staleHours"] * 60}
    keys = sorted({a["key"] for a in data["alerts"]})
    judged = [judge(key, [a for a in data["alerts"] if a["key"] == key], recent.get(key), data) for key in keys]

    # Many new pages at once are one problem, so they share one incident. Later arrivals join it while it is open.
    paging = [j for j in judged if j["action"] == "page"]
    storm = delivery["stormKey"]
    grouped = bool(paging) and (len(paging) >= cfg["stormSize"] or any(s["pageKey"] == storm and s["open"] for s in recent.values()))
    if grouped:
        for j in paging: j["state"]["pageKey"] = storm
    pages = [describe(j) for j in paging]
    unique = lambda items: ", ".join(dict.fromkeys(items))
    if grouped:
        names = unique(f"{j['lead']['name']} on {j['lead']['service']}" for j in paging)
        pages = [{**pages[0], "summary": f"{len(paging)} critical alert(s) in one storm: {names}"[:1000], "class": "alert storm",
                  "details": {"team": unique(j["route"]["team"] for j in paging), "reason": "Grouped storm", "alerts": [j["key"] for j in paging]}}]

    # A shared incident closes only when nothing in it is open any more.
    after = {**recent, **{j["key"]: j["state"] for j in judged}}
    closing = dict.fromkeys(j["prior"]["pageKey"] for j in judged if j["action"] == "resolve" and j["prior"]["pageKey"])
    resolves = [{"dedupKey": key} for key in closing if not any(s["pageKey"] == key and s["open"] for s in after.values())]

    channels, told = {}, [j for j in judged if j["action"] in ICON]
    for j in told: channels.setdefault(j["route"]["channel"], []).append(line(j, grouped))
    if delivery["truncated"] > 0:
        channels.setdefault(cfg["defaultChannel"], []).append(f":scissors: Alertmanager cut {delivery['truncated']} alert(s) from this delivery. Raise max_alerts or split the group.")
    posts = [{"channel": c, "text": "\n".join(lines)} for c, lines in channels.items()]
    return {
        "status": "send" if pages or resolves or posts else "quiet", "counts": {"alerts": len(data["alerts"]), "keys": len(keys), "told": len(told), "held": len(keys) - len(told)},
        "decisions": [{"alertKey": j["key"], "action": j["action"], "reason": j["reason"], "service": j["lead"]["service"], "team": j["route"]["team"]} for j in judged],
        "pages": pages, "resolves": resolves, "posts": posts, "states": [j["state"] for j in judged if j["action"] != "ignore"]}


# Act

def pagerduty(k, step, body):
    # As in n8n, the credential adds the key last. The recorded request leaves it out.
    k.send(step, "POST", PAGERDUTY, {**body, "routing_key": os.environ["PAGERDUTY_ROUTING_KEY"]} if k.live else body)


def act(k, data, out):
    for p in out["pages"]:
        pagerduty(k, "Page on-call", {"event_action": "trigger", "dedup_key": p["dedupKey"], "links": p["links"], "payload": {
            "summary": p["summary"], "source": p["source"], "severity": "critical", "timestamp": p["timestamp"], "component": p["component"], "group": p["group"], "class": p["class"], "custom_details": p["details"]}})
    for r in out["resolves"]:
        pagerduty(k, "Close incident", {"event_action": "resolve", "dedup_key": r["dedupKey"]})
    for p in out["posts"]: k.slack("Post to team", p["channel"], p["text"])
    # State is saved only after people were told, so a crash repeats rather than loses.
    k.sql_write("Save alert state", SAVE, [out["states"]])
    k.sql_write("Log every decision", LOG, [out["decisions"], data["now"]])
    k.sql_write("Finish delivery", f"UPDATE alert_deliveries SET finished = true WHERE delivery_id = {DELIVERY_ID} RETURNING delivery_id", [data["delivery"]["text"]])


if __name__ == "__main__":
    main(build_input, run, act)
