"""Find a panel and a time for one interview, ask the recruiter, re-check the calendars, then book."""
import math
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared" / "kit" / "python"))
import adesk  # pylint: disable=wrong-import-position

CALENDAR = "https://www.googleapis.com/calendar/v3"
LOG = ["loggedAt", "applicationId", "stage", "status", "start", "interviewers", "eventId"]
NUMBERS = ["utcOffsetMinutes", "startHour", "endHour", "dailyCap", "weeklyCap"]
SETTINGS = {"noticeHours": 24, "horizonDays": 10, "bufferMinutes": 15, "stepMinutes": 30, "candidateStartHour": 9, "candidateEndHour": 18, "maxOptions": 3}


def seconds(iso):
    return datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp()


def minutes(iso):
    return math.floor(seconds(iso) / 60)


def stamp(m, pattern="%Y-%m-%dT%H:%M:00Z"):
    return datetime.fromtimestamp(m * 60, timezone.utc).strftime(pattern)


# Collect

def split(value):
    return [s for s in (x.strip() for x in str(value or "").split(",")) if s]


def prepare(body, stages, people, rows, now, horizon_days):
    row = next((s for s in stages if s.get("jobId") == body.get("jobId") and s.get("stage") == body.get("stage")), None)
    stage = {"durationMinutes": int(row["durationMinutes"]), "skills": split(row["skills"])} if row else None
    interviewers = [{"email": p["email"], "name": p["name"], "skills": split(p["skills"]), **{n: int(p[n]) for n in NUMBERS}}
                    for p in people if p.get("email") and stage and any(s in stage["skills"] for s in split(p["skills"]))]
    log = [r for r in rows if r.get("applicationId")]
    mine = [r for r in log if r["applicationId"] == body.get("applicationId") and r.get("stage") == body.get("stage")]
    existing = next((r for r in reversed(mine) if r.get("status") in ("booked", "cancelled")), None)
    attempt = sum(r.get("status") == "cancelled" for r in mine)
    event_id = "iv" + "".join(f"{ord(c):02x}" for c in f"{body.get('applicationId')}|{body.get('stage')}|{attempt}")
    candidate = body.get("candidate") or {}
    email = str(candidate.get("email") or "").strip()
    request = {"applicationId": body.get("applicationId"), "jobId": body.get("jobId"), "stage": body.get("stage"), "candidate": {
        "name": str(candidate.get("name") or ""), "email": email, "emailOk": bool(re.fullmatch(r'[^\s,;<>"]+@[^\s,;<>"]+\.[^\s,;<>"]+', email)),
        "utcOffsetMinutes": int(candidate.get("utcOffsetMinutes") or 0)}}
    cancelled = {r.get("eventId") for r in log if r.get("status") == "cancelled"}
    booked = [{"start": r["start"], "interviewers": split(r["interviewers"])} for r in log if r.get("status") == "booked" and r.get("eventId") not in cancelled]
    first = minutes(now)
    query = {"timeMin": stamp(first), "timeMax": stamp(first + horizon_days * 1440), "items": [{"id": p["email"]} for p in interviewers]}
    return {"eventId": event_id, "already": existing["start"] if existing and existing["status"] == "booked" else None,
            "request": request, "stage": stage, "interviewers": interviewers, "booked": booked, "query": query}


def build_input(k):
    body = k.event("Schedule request")
    settings = {name: k.setting(name, default) for name, default in SETTINGS.items()}
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    stages = k.sheet_rows("Read stage plan", sheet, "Stages")
    people = k.sheet_rows("Read interviewers", sheet, "Interviewers")
    rows = k.sheet_rows("Read booking log", sheet, "Bookings")
    now = k.now()
    p = prepare(body, stages, people, rows, now, settings["horizonDays"])
    if p["already"] is not None:
        r = p["request"]
        k.slack("Say it is booked", k.setting("RECRUITING_CHANNEL", "#recruiting"),
                f"Application {r['applicationId']} already has a {r['stage']} interview at {p['already']}. Cancel it in the Bookings tab before booking again.")
        k.stop("Already booked")
    calendars = k.fetch("Fetch free busy", "POST", f"{CALENDAR}/freeBusy", body=p["query"], auth="bearer:GOOGLE_ACCESS_TOKEN").get("calendars", {})
    errors = [i["email"] for i in p["interviewers"] if i["email"] not in calendars or calendars[i["email"]].get("errors")]
    busy = {i["email"]: calendars.get(i["email"], {}).get("busy", []) for i in p["interviewers"]}
    return {"now": now, "request": p["request"], "stage": p["stage"], "interviewers": p["interviewers"], "busy": busy,
            "calendarErrors": errors, "booked": p["booked"], "settings": settings, "eventId": p["eventId"], "query": p["query"]}


# Decide

def local_text(m, offset):
    a = abs(offset)
    return f"{stamp(m + offset, '%Y-%m-%d %H:%M')} (UTC{'-' if offset < 0 else '+'}{a // 60:02d}:{a % 60:02d})"


def day_of(m, offset):
    return (m + offset) // 1440


def week_of(day):
    return (day + 3) // 7


def in_hours(t, length, offset, start_hour, end_hour):
    day = day_of(t, offset)
    start = t + offset - day * 1440
    return 1 <= (day + 4) % 7 <= 5 and start >= start_hour * 60 and start + length <= end_hour * 60


def fill_seats(seats, taken):
    """One different person per skill, least loaded first."""
    if not seats:
        return []
    (order, skill, people), rest = seats[0], seats[1:]
    for person in people:
        if person["email"] in taken:
            continue
        others = fill_seats(rest, [*taken, person["email"]])
        if others is not None:
            return [{**person, "skill": skill, "order": order}, *others]
    return None


def free_people(t, length, usable, spans, booked, buffer):
    out = []
    for p in usable:
        offset = p["utcOffsetMinutes"]
        if not in_hours(t, length, offset, p["startHour"], p["endHour"]) or any(s < t + length + buffer and e > t - buffer for s, e in spans[p["email"]]):
            continue
        day = day_of(t, offset)
        days = [day_of(minutes(b["start"]), offset) for b in booked if p["email"] in b["interviewers"]]
        week = sum(week_of(d) == week_of(day) for d in days)
        if week < p["weeklyCap"] and days.count(day) < p["dailyCap"]:
            out.append({**p, "week": week})
    return sorted(out, key=lambda p: (p["week"], p["email"]))


def find_options(data, usable):
    stage, s, candidate = data["stage"], data["settings"], data["request"]["candidate"]
    length, step, offset = stage["durationMinutes"], s["stepMinutes"], candidate["utcOffsetMinutes"]
    t = math.ceil((minutes(data["now"]) + s["noticeHours"] * 60) / step) * step
    last = minutes(data["now"]) + s["horizonDays"] * 1440
    spans = {p["email"]: [(minutes(b["start"]), minutes(b["end"])) for b in data["busy"].get(p["email"], [])] for p in usable}
    best = {}
    while t + length <= last:
        if in_hours(t, length, offset, s["candidateStartHour"], s["candidateEndHour"]):
            free = free_people(t, length, usable, spans, data["booked"], s["bufferMinutes"])
            seats = [(order, skill, [p for p in free if skill in p["skills"]]) for order, skill in enumerate(stage["skills"])]
            panel = fill_seats(sorted(seats, key=lambda x: (len(x[2]), x[0])), [])
            if panel is not None:
                load, day = sum(p["week"] for p in panel), day_of(t, offset)
                if day not in best or load < best[day][1]:
                    best[day] = (t, load, panel)
        t += step
    return [{"startUtc": stamp(t), "endUtc": stamp(t + length), "candidateTime": local_text(t, offset), "load": load,
             "panel": [{"skill": p["skill"], "email": p["email"], "name": p["name"]} for p in sorted(panel, key=lambda p: p["order"])]}
            for t, load, panel in list(best.values())[:s["maxOptions"]]]


def run(data):
    request, stage = data["request"], data["stage"]
    warnings = [f"The calendar of {e} cannot be read, so they are left out" for e in data["calendarErrors"]]
    usable = [p for p in data["interviewers"] if p["email"] not in data["calendarErrors"]]
    missing = [skill for skill in stage["skills"] if not any(skill in p["skills"] for p in usable)] if stage else []
    reasons = []
    if not stage:
        reasons.append(f"there is no stage plan for {request['jobId']} {request['stage']}")
    elif not stage["skills"]:
        reasons.append("the stage plan lists no skills")
    if missing:
        reasons.append(f"no interviewer with a readable calendar covers: {', '.join(missing)}")
    if not request["candidate"]["emailOk"]:
        reasons.append("the candidate has no valid email address")
    options = [] if reasons else find_options(data, usable)
    status = "blocked" if reasons else "proposed" if options else "no_slot"
    head = f"{request['stage']} interview for application {request['applicationId']}"
    first = (f"{head}. Book the first option that is still free?" if status == "proposed"
             else f"No common time for the {head} in {data['settings']['horizonDays']} days." if status == "no_slot"
             else f"Cannot schedule the {head}: {'; '.join(reasons)}.")
    listed = [f"{i + 1}. {o['candidateTime']} for the candidate, with {', '.join(p['name'] + ' (' + p['skill'] + ')' for p in o['panel'])}" for i, o in enumerate(options)]
    return {"status": status, "applicationId": request["applicationId"], "stage": request["stage"], "options": options, "reasons": reasons,
            "warnings": warnings, "message": "\n".join([first, *listed, *[f"Note: {w}." for w in warnings]])}


# Act

def pick(options, calendars, now, s):
    pad, earliest = s["bufferMinutes"] * 60, seconds(now) + s["noticeHours"] * 3600

    def free(o):
        start, end = seconds(o["startUtc"]), seconds(o["endUtc"])
        return start >= earliest and all(
            p["email"] in calendars and not calendars[p["email"]].get("errors")
            and not any(seconds(b["start"]) < end + pad and seconds(b["end"]) > start - pad for b in calendars[p["email"]]["busy"]) for p in o["panel"])

    return next((o for o in options if free(o)), None)


def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    channel = k.setting("RECRUITING_CHANNEL", "#recruiting")
    request, event_id = data["request"], data["eventId"]
    name, email = request["candidate"]["name"], request["candidate"]["email"]
    app, stage = out["applicationId"], out["stage"]

    def log(step, status, extra):
        k.sheet_append(step, sheet, "Bookings", LOG, [{"loggedAt": data["now"], "applicationId": app, "stage": stage, "status": status, **extra, "eventId": event_id}])

    def not_booked(step, text):
        k.slack(step, channel, text)
        log("Log not booked", "not_booked", {})

    if out["status"] == "blocked":
        k.slack("Report blocked request", channel, f":warning: {out['message']}")
        return
    if out["status"] == "no_slot":
        k.gmail("Ask candidate for times", email, f"Finding a time for your {stage} interview",
                f"Hello {name},\n\nWe could not find a shared time yet. Please reply with a few times that suit you over the next two weeks, with your time zone.")
        fields = {"project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                  "summary": f"Find a time by hand: {stage} for {app}",
                  "description": {"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [{"type": "text", "text": out["message"]}]}]}}
        k.send("Open scheduling task", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/3/issue", {"fields": fields}, auth="basic:JIRA_EMAIL:JIRA_API_TOKEN")
        return
    if not k.approval("Ask recruiter", channel, out["message"]):
        not_booked("Report no approval", f"Nothing was booked for {app}: no approval. Schedule it by hand or send the request again.")
        return
    calendars = k.fetch("Recheck free busy", "POST", f"{CALENDAR}/freeBusy", body=data["query"], auth="bearer:GOOGLE_ACCESS_TOKEN").get("calendars", {})
    slot = pick(out["options"], calendars, k.now(), data["settings"])
    if not slot:
        not_booked("Report slot taken", f"All proposed times for {app} were taken or too close by the time of approval. Send the request again.")
        return
    event = {"id": event_id, "summary": f"{stage} interview ({app})", "start": {"dateTime": slot["startUtc"]}, "end": {"dateTime": slot["endUtc"]},
             "guestsCanSeeOtherGuests": False, "attendees": [*[{"email": p["email"]} for p in slot["panel"]], {"email": email}],
             "conferenceData": {"createRequest": {"requestId": event_id, "conferenceSolutionKey": {"type": "hangoutsMeet"}}}}
    url = f"{CALENDAR}/calendars/{adesk.urllib.parse.quote(k.setting('CALENDAR_ID', 'primary'), safe='')}/events?conferenceDataVersion=1&sendUpdates=all"
    try:
        created = k.send("Create calendar event", "POST", url, event, auth="bearer:GOOGLE_ACCESS_TOKEN")
    except RuntimeError as e:
        created = {"error": str(e)}
    if not created.get("id"):
        not_booked("Report booking failure", f":warning: Google Calendar did not create the {stage} event for {app}. Check the calendar before retrying.")
        return
    k.gmail("Email candidate", email, f"Your {stage} interview",
            f"Hello {name},\n\nYour interview is set for {slot['candidateTime']}. You will also get a calendar invitation with the video link. If the time does not work, reply to this email.")
    k.slack("Tell the panel", channel, f"Booked {stage} for {app} at {slot['startUtc']}: {', '.join(p['name'] for p in slot['panel'])}.")
    log("Log booking", "booked", {"start": slot["startUtc"], "interviewers": ", ".join(p["email"] for p in slot["panel"])})


if __name__ == "__main__":
    adesk.main(build_input, run, act)
