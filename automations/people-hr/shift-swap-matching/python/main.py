"""Shift swap matching. See ../README.md."""
import math
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num

HOUR = 3600
ISO = "'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'"
SHIFTS_SQL = (f"SELECT id, employee_id AS \"employeeId\", to_char(starts_at AT TIME ZONE 'UTC', {ISO}) AS start, to_char(ends_at AT TIME ZONE 'UTC', {ISO}) AS \"end\", role, requires "
              "FROM shifts WHERE starts_at BETWEEN $1::timestamptz - interval '8 days' AND $1::timestamptz + interval '45 days' ORDER BY starts_at, id")
STAFF_SQL = "SELECT id, name, email, slack_id AS \"slackId\", qualifications, max_weekly_hours::float AS \"maxWeeklyHours\" FROM staff WHERE active ORDER BY id"
AWAY_SQL = (f"SELECT employee_id AS \"employeeId\", to_char(starts_at AT TIME ZONE 'UTC', {ISO}) AS start, to_char(ends_at AT TIME ZONE 'UTC', {ISO}) AS \"end\" "
            "FROM unavailability WHERE ends_at >= $1::timestamptz ORDER BY employee_id, starts_at")
SWAPS_SQL = (f"SELECT request_id AS \"requestId\", cover_id AS \"coverId\", status, to_char(at AT TIME ZONE 'UTC', {ISO}) AS at FROM swap_log "
             "WHERE at >= $1::timestamptz - interval '90 days' OR request_id = $2 ORDER BY at, request_id")
OWNER_SQL = "SELECT employee_id AS \"employeeId\" FROM shifts WHERE id = $1"
MOVE_SQL = ("UPDATE shifts SET employee_id = $3 WHERE id = $1 AND employee_id = $2 AND NOT EXISTS (SELECT 1 FROM shifts o WHERE o.employee_id = $3 "
            "AND o.starts_at < shifts.ends_at AND o.ends_at > shifts.starts_at) RETURNING id")
LOG_SQL = ("INSERT INTO swap_log (request_id, shift_id, status, cover_id, at) VALUES ($1, $2, $3, NULLIF($4, ''), $5::timestamptz) "
           "ON CONFLICT (request_id) DO UPDATE SET status = EXCLUDED.status, cover_id = EXCLUDED.cover_id, at = EXCLUDED.at RETURNING request_id")


# Collect

def build_input(k):
    now = k.now()
    body = k.event("Swap request")
    request = {key: str(body.get(key) or "") for key in ("requestId", "employeeId", "shiftId")}
    if not all(request.values()): raise SystemExit("The request needs requestId, employeeId and shiftId")
    settings = {"minRestHours": k.setting("MIN_REST_HOURS", 11), "overtimeHours": k.setting("OVERTIME_HOURS", 40), "maxConsecutiveDays": k.setting("MAX_CONSECUTIVE_DAYS", 6),
                "minNoticeHours": k.setting("MIN_NOTICE_HOURS", 24), "fairnessDays": k.setting("FAIRNESS_DAYS", 30)}
    return {"now": now, "request": request,
            "shifts": k.sql_rows("Read roster", SHIFTS_SQL, [now]),
            "staff": k.sql_rows("Read staff", STAFF_SQL),
            "unavailable": k.sql_rows("Read unavailability", AWAY_SQL, [now]),
            "pastSwaps": k.sql_rows("Read swap log", SWAPS_SQL, [now, request["requestId"]]),
            "settings": settings}


# Decide

def seconds(t): return int(datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp())


def round1(n): return math.floor((n + sys.float_info.epsilon) * 10 + 0.5) / 10


def hours(s): return (seconds(s["end"]) - seconds(s["start"])) / HOUR


def day_number(t): return seconds(t) // 86400


def week_of(t): return (day_number(t) + 3) // 7  # weeks start on Monday; day 0 was a Thursday


def when(s): return f"{s['start'][:10]} from {s['start'][11:16]} to {s['end'][11:16]} UTC"


def run_length(days, day):
    """Length of the run of worked days that would include the new shift."""
    n = 1
    for step in (-1, 1):
        d = day + step
        while d in days:
            n, d = n + 1, d + step
    return n


def ruled_out(person, shift, own, unavailable, cfg):
    date = shift["start"][:10]
    for code in shift["requires"]:
        if not any(q["code"] == code and (not q.get("expires") or q["expires"] >= date) for q in person["qualifications"]): return f"no valid {code}"
    begin, finish = seconds(shift["start"]), seconds(shift["end"])
    spans = [(seconds(s["start"]), seconds(s["end"])) for s in own]
    if any(a < finish and b > begin for a, b in spans): return "already working then"
    if any(u["employeeId"] == person["id"] and seconds(u["start"]) < finish and seconds(u["end"]) > begin for u in unavailable): return "marked unavailable"
    rest = cfg["minRestHours"] * HOUR
    if any((b <= begin and begin - b < rest) or (a >= finish and a - finish < rest) for a, b in spans): return f"less than {cfg['minRestHours']} hours rest"
    if run_length({day_number(s["start"]) for s in own}, day_number(shift["start"])) > cfg["maxConsecutiveDays"]: return f"more than {cfg['maxConsecutiveDays']} days in a row"
    return None


def run(data):
    request, cfg, now = data["request"], data["settings"], seconds(data["now"])
    out = {"status": "offer", "reason": None, "requestId": request["requestId"], "shiftId": request["shiftId"], "requester": None, "candidates": [], "excluded": [],
           "managerText": None, "declinedText": None, "rejectText": None}
    me = next((p for p in data["staff"] if p["id"] == request["employeeId"]), None)
    if me: out["requester"] = {"id": me["id"], "name": me["name"], "email": me["email"]}
    if any(p["requestId"] == request["requestId"] and p["status"] in ("approved", "declined", "escalated", "rejected") for p in data["pastSwaps"]):
        return {**out, "status": "duplicate"}

    shift = next((s for s in data["shifts"] if s["id"] == request["shiftId"]), None)
    problem = None
    if not me: problem = "we do not know that employee number"
    elif not shift: problem = "that shift is not on the roster"
    elif shift["employeeId"] != me["id"]: problem = "that shift is not yours"
    elif seconds(shift["start"]) <= now: problem = "that shift has already started"
    if problem:
        return {**out, "status": "reject", "reason": problem, "rejectText": f"Your swap request {request['requestId']} for shift {request['shiftId']} could not be taken: {problem}."}

    head = f"Shift swap {request['requestId']}: {me['name']} asked to give up the {shift['role']} shift on {when(shift)}."

    def to_manager(reason):
        ruled = "; ".join(f"{x['name']}: {x['why']}" for x in out["excluded"])
        return {**out, "status": "manager", "reason": reason, "managerText": f"{head} {reason}. {ruled}".strip()}

    if seconds(shift["start"]) - now < cfg["minNoticeHours"] * HOUR: return to_manager(f"It starts in under {cfg['minNoticeHours']} hours, so it is not offered automatically")

    eligible = []
    for p in data["staff"]:
        if p["id"] == me["id"]: continue
        own = [s for s in data["shifts"] if s["employeeId"] == p["id"]]
        week = sum(hours(s) for s in own if week_of(s["start"]) == week_of(shift["start"])) + hours(shift)
        why = ruled_out(p, shift, own, data["unavailable"], cfg) or (f"would pass {num(p['maxWeeklyHours'])} hours in the week" if week > p["maxWeeklyHours"] else None)
        if why:
            out["excluded"].append({"id": p["id"], "name": p["name"], "why": why})
            continue
        covers = sum(1 for s in data["pastSwaps"] if s["status"] == "approved" and s["coverId"] == p["id"] and now - seconds(s["at"]) <= cfg["fairnessDays"] * 86400)
        eligible.append({"id": p["id"], "name": p["name"], "email": p["email"], "slackId": p["slackId"], "weekHours": round1(week), "overtime": week > cfg["overtimeHours"], "recentCovers": covers})
    # Nobody on overtime first, then whoever covered least lately, then whoever has the fewest hours.
    eligible.sort(key=lambda c: (c["overtime"], c["recentCovers"], c["weekHours"], c["id"]))
    if not eligible: return to_manager("Nobody can cover it within the rules")

    for c in eligible[:2]:
        total, extra = num(c["weekHours"]), c["overtime"]
        out["candidates"].append({**c,
                                  "ask": f"Can you take {me['name']}'s {shift['role']} shift on {when(shift)}? It would bring your week to {total} hours{', which is overtime' if extra else ''}.",
                                  "approve": f"{head} {c['name']} has agreed to cover. Their week becomes {total} hours{' (overtime)' if extra else ''}. Move the shift?"})
    out["declinedText"] = f"{head} {' and '.join(c['name'] for c in out['candidates'])} did not accept. Please arrange cover."
    return out


# Act

def act(k, data, out):
    channel = k.setting("MANAGER_CHANNEL", "#shift-managers")
    me, request = out["requester"], data["request"]

    def log(step, status, cover=""): k.sql_write(step, LOG_SQL, [request["requestId"], request["shiftId"], status, cover, data["now"]])

    def escalate(text):
        k.slack("Escalate to manager", channel, text)
        log("Log escalation", "escalated")

    if out["status"] == "duplicate": return
    if out["status"] == "reject":
        if me: k.gmail("Explain rejection", me["email"], f"Swap request {out['requestId']}", out["rejectText"])
        else: k.slack("Unknown requester", channel, out["rejectText"])
        log("Log rejection", "rejected")
        return
    if out["status"] == "manager":
        escalate(out["managerText"])
        return
    first, *rest = out["candidates"]
    cover = None
    if k.approval("Ask first colleague", first["slackId"], first["ask"]): cover = first
    elif rest and k.approval("Ask second colleague", rest[0]["slackId"], rest[0]["ask"]): cover = rest[0]
    if not cover:
        escalate(out["declinedText"])
        return
    owner = k.sql_rows("Check shift again", OWNER_SQL, [request["shiftId"]])
    if not owner or owner[0]["employeeId"] != me["id"]:
        escalate(f"Shift swap {out['requestId']}: the roster changed while we were asking. Nothing was moved.")
        return
    if not k.approval("Manager approves", channel, cover["approve"]):
        k.gmail("Tell requester no", me["email"], f"Swap request {out['requestId']}", f"Your manager did not approve the swap. You are still rostered for shift {request['shiftId']}.")
        log("Log refusal", "declined", cover["id"])
        return
    if not k.sql_write("Move shift", MOVE_SQL, [request["shiftId"], me["id"], cover["id"]]):
        escalate(f"Shift swap {out['requestId']}: the roster changed while we were asking. Nothing was moved.")
        return
    k.gmail("Confirm to requester", me["email"], f"Swap request {out['requestId']}", f"{cover['name']} now has shift {request['shiftId']}. You are no longer rostered for it.")
    k.gmail("Confirm to cover", cover["email"], f"Shift added: {request['shiftId']}", f"Shift {request['shiftId']} is now yours, in place of {me['name']}.")
    log("Log swap", "approved", cover["id"])


if __name__ == "__main__":
    main(build_input, run, act)
