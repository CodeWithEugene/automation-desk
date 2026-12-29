"""Early warning for support deadlines that will be missed. See ../README.md."""
import math
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

MIN = 60000
DAY = 1440 * MIN
AUTH = "basic:ZENDESK_EMAIL_TOKEN:ZENDESK_API_TOKEN"
QUERY = "type:ticket status<pending"
RANK = {"tight": 1, "late": 2, "escalated": 3, "breached": 4}
NAMES = {"first_reply_time": "first reply", "next_reply_time": "next reply", "periodic_update_time": "update", "pausable_update_time": "update",
         "requester_wait_time": "resolution", "agent_work_time": "resolution", "total_resolution_time": "resolution"}
HANDLE = {"first_reply_time": 15, "next_reply_time": 10, "periodic_update_time": 5, "pausable_update_time": 5, "total_resolution_time": 45, "other": 30}
MISSED = ["loggedAt", "ticketId", "metric", "breachAt", "cause"]
ISO = """'YYYY-MM-DD"T"HH24:MI:SS".000Z"'"""
OPEN = f"""SELECT ticket_id AS "ticketId", metric, level, to_char(breach_at AT TIME ZONE 'UTC', {ISO}) AS "breachAt", to_char(warned_at AT TIME ZONE 'UTC', {ISO}) AS "warnedAt"
FROM sla_warnings WHERE outcome IS NULL ORDER BY ticket_id, metric"""
SAVE = """INSERT INTO sla_warnings (ticket_id, metric, breach_at, level, owner, warned_at)
SELECT "ticketId", metric, "breachAt", level, owner, now() FROM jsonb_to_recordset($1::jsonb) AS w("ticketId" bigint, metric text, "breachAt" timestamptz, level text, owner text)
ON CONFLICT (ticket_id, metric, breach_at) DO UPDATE SET level = EXCLUDED.level, owner = EXCLUDED.owner, warned_at = EXCLUDED.warned_at, outcome = NULL, ended_at = NULL
RETURNING ticket_id"""
CLOSE = """UPDATE sla_warnings w SET outcome = e.outcome, ended_at = now()
FROM jsonb_to_recordset($1::jsonb) AS e("ticketId" bigint, metric text, "breachAt" timestamptz, outcome text)
WHERE w.ticket_id = e."ticketId" AND w.metric = e.metric AND w.breach_at = e."breachAt" RETURNING w.ticket_id"""


def ms(iso): return round(datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp() * 1000)
def iso_z(t): return datetime.fromtimestamp(t / 1000, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")
def clock_time(t): return datetime.fromtimestamp(t / 1000, timezone.utc).strftime("%H:%M UTC")
def slack_safe(s): return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def api(k): return k.setting("ZENDESK_URL", "https://example.zendesk.com") + "/api/v2/"


# Collect

def build_input(k):
    now, get = k.now(), lambda step, path, **kw: k.fetch(step, "GET", api(k) + path, auth=AUTH, **kw)
    max_pages, max_tickets = k.setting("MAX_PAGES", 5), k.setting("MAX_TICKETS", 60)
    first, last = ms(now) - k.setting("OVERDUE_HOURS", 24) * 60 * MIN, ms(now) + k.setting("HORIZON_MINUTES", 240) * MIN

    def clocks(t):
        metrics = [m for m in (t.get("slas") or {}).get("policy_metrics", []) if m["stage"] == "active" and m.get("breach_at")]
        return [{"metric": m["metric"], "breachAt": iso_z(ms(m["breach_at"]))} for m in metrics if first <= ms(m["breach_at"]) <= last]

    def tidy(t, clock): return {"id": t["id"], "subject": t["subject"], "status": t["status"], "assigneeId": t["assignee_id"], "groupId": t["group_id"], "clocks": clock}

    roster = k.sheet_rows("Read shift roster", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Roster")
    warned = k.sql_rows("Read open warnings", OPEN)
    total = get("Count open tickets", "search/count", query={"query": QUERY})["count"]
    seen = {}
    for page in range(1, min(max(math.ceil(total / 100), 1), max_pages) + 1):
        found = get("Fetch tickets with clocks", "search", item=page - 1, query={
            "query": QUERY, "include": "tickets(slas)", "sort_by": "created_at", "sort_order": "asc", "per_page": 100, "page": page})
        seen.update((t["id"], t) for t in found["results"])
    close = sorted((tidy(t, c) for t in seen.values() if (c := clocks(t))), key=lambda t: (min(c["breachAt"] for c in t["clocks"]), t["id"]))
    complete = total <= max_pages * 100 and len(close) <= max_tickets

    tickets = []
    for i, c in enumerate(close[:max_tickets]):
        t = get("Read ticket now", f"tickets/{c['id']}", query={"include": "slas"}, item=i, soft=True).get("ticket")
        # If the second look failed, keep what the search said and mark it.
        t = {**tidy(t, clocks(t)), "stale": False} if t else {**c, "stale": True}
        if t.pop("status") in ("new", "open") and t["clocks"]: tickets.append(t)
    return {
        "now": now, "complete": complete, "tickets": tickets,
        "roster": [{c: a[c] for c in ("agentId", "name", "slackId", "groupId", "startUtc", "endUtc")} for a in roster if a.get("agentId")],
        "open": [{"ticketId": int(w["ticketId"]), **{c: w[c] for c in ("metric", "breachAt", "level", "warnedAt")}} for w in warned if w.get("ticketId")],
        "settings": {"zendeskUrl": k.setting("ZENDESK_URL", "https://example.zendesk.com"), "handleMinutes": k.setting("HANDLE_MINUTES", HANDLE), "tightMinutes": k.setting("TIGHT_MINUTES", 15),
                     "unownedMinutes": k.setting("UNOWNED_MINUTES", 60), "escalateMinutes": k.setting("ESCALATE_MINUTES", 20), "maxMoves": k.setting("MAX_MOVES", 5)}}


# Decide

def shift_of(agent, now):
    """The shift that is running now, or the next one. Shifts may cross midnight."""
    at = lambda s: (int(s[:2]) * 60 + int(s[3:5])) * MIN
    length = (at(agent["endUtc"]) - at(agent["startUtc"]) - 1) % DAY + 1
    first = now // DAY * DAY + at(agent["startUtc"])
    start = next(s for s in (first - DAY, first, first + DAY) if s + length > now)
    return {"on": start <= now, "start": max(start, now), "end": start + length}


def by_deadline(t): return t["due"], t["id"]


def forecast(queue, shift):
    """Work through a queue in order of deadline and see when each ticket would be done."""
    clock, plan = shift["start"], {}
    for t in sorted(queue, key=by_deadline):
        clock += t["minutes"] * MIN
        plan[t["id"]] = {"done": clock, "late": clock > t["due"] or clock > shift["end"], "afterShift": clock > shift["end"]}
    return plan


def late_count(plan): return sum(p["late"] for p in plan.values())


def judge(t, agent, now, cfg):
    if t["due"] <= now: return "breached", f"{agent['name']} owns it" if agent else "nobody on the roster owns it"
    if not agent:
        return "late" if (t["due"] - now) // MIN < cfg["unownedMinutes"] else None, "nobody owns it" if t["assigneeId"] is None else "its owner is not on the roster"
    p, name, shift = agent["plan"][t["id"]], agent["name"], agent["shift"]
    if p["late"]:
        if not shift["on"]: return "late", f"{name} is off shift until {clock_time(shift['start'])}"
        if p["afterShift"]: return "late", f"{name}'s shift ends at {clock_time(shift['end'])}"
        return "late", f"{name}'s queue reaches it too late, done about {clock_time(p['done'])}"
    spare = (t["due"] - p["done"]) // MIN
    return "tight" if spare < cfg["tightMinutes"] else None, f"{name} has {spare} min to spare"


def find_taker(t, agents):
    """A colleague in the same group who can take a late ticket without missing anything of their own."""
    free = [a for a in agents if a["agentId"] != t["assigneeId"] and a["groupId"] == t["groupId"] and a["shift"]["on"]]
    for a in sorted(free, key=lambda a: (sum(q["minutes"] for q in a["queue"]), a["agentId"])):
        plan = forecast([*a["queue"], t], a["shift"])
        if not plan[t["id"]]["late"] and late_count(plan) <= late_count(forecast(a["queue"], a["shift"])): return a
    return None


def run(data):
    now, cfg, warned = ms(data["now"]), data["settings"], data["open"]
    agents = [{**a, "shift": shift_of(a, now), "queue": []} for a in data["roster"]]
    owner_of = lambda t: next((a for a in agents if a["agentId"] == t["assigneeId"]), None)
    work = []
    for t in data["tickets"]:
        clock = min(t["clocks"], key=lambda c: (ms(c["breachAt"]), c["metric"]))
        work.append({**t, **clock, "due": ms(clock["breachAt"]), "minutes": cfg["handleMinutes"].get(clock["metric"], cfg["handleMinutes"]["other"])})
    work.sort(key=by_deadline)
    for t in work:
        if a := owner_of(t): a["queue"].append(t)
    for a in agents: a["plan"] = forecast(a["queue"], a["shift"])

    same = lambda w, t: (w["ticketId"], w["metric"], w["breachAt"]) == (t["id"], t["metric"], t["breachAt"])
    fresh = []
    for t in work:
        agent = owner_of(t)
        level, reason = judge(t, agent, now, cfg)
        if not level: continue
        before = next((w for w in warned if same(w, t)), None)
        # A warning that changed nothing goes up one step.
        if level == "late" and before and now - ms(before["warnedAt"]) >= cfg["escalateMinutes"] * MIN: level = "escalated"
        if before and RANK[level] <= RANK[before["level"]]: continue
        left = (t["due"] - now) // MIN
        line = (f"<{cfg['zendeskUrl']}/agent/tickets/{t['id']}|#{t['id']}> {slack_safe(t['subject'])}: {NAMES.get(t['metric'], t['metric'])} due {clock_time(t['due'])} "
                f"({f'{left} min left' if left > 0 else f'{-left} min ago'}). {reason[0].upper()}{reason[1:]}.{' Zendesk could not confirm this just now.' if t['stale'] else ''}")
        fresh.append({**t, "agent": agent, "level": level, "line": line, "moved": False})

    moves = []
    for t in fresh:
        if t["level"] not in ("late", "escalated") or t["stale"] or len(moves) >= cfg["maxMoves"]: continue
        taker = find_taker(t, agents)
        if not taker: continue
        if t["agent"]: t["agent"]["queue"] = [q for q in t["agent"]["queue"] if q["id"] != t["id"]]
        taker["queue"].append(t)
        t["moved"] = True
        moves.append({"ticketId": t["id"], "fromId": t["assigneeId"], "toId": taker["agentId"], "toName": taker["name"], "toSlackId": taker["slackId"], "line": t["line"]})

    lines = lambda rows: [f"- {r['line']}" for r in rows]
    nudges = []
    for a in agents:
        mine = [t for t in fresh if t["agent"] is a and t["level"] in ("tight", "late")]
        if a["shift"]["on"] and mine: nudges.append({"slackId": a["slackId"], "text": "\n".join([f"{a['name']}, these deadlines are close. Take them in this order:", *lines(mine)])})
    breached = [t for t in fresh if t["level"] == "breached"]
    stuck = [t for t in fresh if t["level"] in ("late", "escalated") and not t["moved"]]
    lead = []
    if breached: lead += [":red_circle: Already breached:", *lines(breached)]
    if stuck: lead += [":warning: Will breach, and nobody in the group has room:", *lines(stuck)]
    if lead and not data["complete"]: lead.append("Not every open ticket was checked. See maxPages and maxTickets.")

    # A clock that stopped or moved ends its warning. With a partial list nothing can be concluded.
    ended = [{"ticketId": w["ticketId"], "metric": w["metric"], "breachAt": w["breachAt"],
              "outcome": "missed" if w["level"] == "breached" else "met" if now < ms(w["breachAt"]) else "unclear"}
             for w in warned if data["complete"] and not any(same(w, t) for t in work)]
    return {
        "warnings": [{"ticketId": t["id"], "metric": t["metric"], "breachAt": t["breachAt"], "level": t["level"], "owner": t["agent"]["name"] if t["agent"] else None} for t in fresh],
        "nudges": nudges, "leadMessage": "\n".join(lead) or None, "moves": moves, "ended": ended,
        "moveMessage": "\n".join(["These tickets will breach where they are. Move them?", *(f"- {m['line']} Move to {m['toName']}." for m in moves)]) if moves else None}


# Act

def move_tickets(k, moves, lead_channel):
    # Read every ticket again first: somebody may have acted during the wait.
    current = [k.fetch("Recheck owner", "GET", f"{api(k)}tickets/{m['ticketId']}", auth=AUTH, item=i)["ticket"] for i, m in enumerate(moves)]
    for m, t in zip(moves, current):
        if t["status"] not in ("new", "open") or t["assignee_id"] != m["fromId"]:
            k.slack("Report skipped move", lead_channel, f"Ticket #{m['ticketId']} was not moved. Its owner or status changed while you decided.")
            continue
        k.send("Reassign ticket", "PUT", f"{api(k)}tickets/{m['ticketId']}", auth=AUTH, body={"ticket": {
            "assignee_id": m["toId"], "comment": {"body": f"Moved to {m['toName']} because the deadline would be missed. Approved by a support lead.", "public": False},
            "safe_update": True, "updated_stamp": t["updated_at"]}})
        k.slack("Tell new owner", m["toSlackId"], f"This ticket is yours now, because it would be late where it was:\n- {m['line']}")


def act(k, data, out):
    lead_channel = k.setting("LEAD_CHANNEL", "#support-leads")
    if out["ended"]:
        k.sql_write("Save outcomes", CLOSE, [out["ended"]])
        k.sheet_append("Add to review list", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Missed", MISSED, [
            {"loggedAt": data["now"], "ticketId": e["ticketId"], "metric": e["metric"], "breachAt": e["breachAt"], "cause": "to be filled in"} for e in out["ended"] if e["outcome"] == "missed"])
    if not out["warnings"]: return
    k.sql_write("Save warnings", SAVE, [out["warnings"]])  # first, so a slow approval cannot cause repeats
    for n in out["nudges"]: k.slack("Message agent", n["slackId"], n["text"])
    if out["leadMessage"]: k.slack("Tell leads", lead_channel, out["leadMessage"])
    if out["moves"]:
        if k.approval("Ask lead to move", lead_channel, out["moveMessage"]): move_tickets(k, out["moves"], lead_channel)
        else: k.slack("Ask for volunteers", k.setting("TEAM_CHANNEL", "#support"), "\n".join(["Can somebody help with these before they breach?", *(f"- {m['line']}" for m in out["moves"])]))


if __name__ == "__main__":
    main(build_input, run, act)
