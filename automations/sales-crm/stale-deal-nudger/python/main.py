"""Remind reps about deals without customer contact, step by step. See ../README.md."""
import math
import re
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

DAY = 86400000
API, AUTH, WEB = "https://api.pipedrive.com/api/v2", "header:x-api-token:PIPEDRIVE_API_TOKEN", "https://example.pipedrive.com"
COLUMNS = ["loggedAt", "dealId", "kind", "step", "ownerId", "outcome"]
RULES = {"webUrl": WEB, "pageSize": 500, "utcOffsetMinutes": 180, "defaultLimitDays": 14, "parkDays": 30, "gapDays": [3, 4, 7, 7], "dateRepeatDays": 7, "maxSnoozeDays": 30, "keepDays": 30, "maxPerRep": 5,
         "minWon": 10, "cycleFactor": 2, "rates": {"USD": 1, "EUR": 1.1, "KES": 0.0077}}

parse = lambda iso: datetime.fromisoformat(iso.replace("Z", "+00:00"))
ms = lambda iso: round(parse(iso).timestamp() * 1000)
slack_safe = lambda s: s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
count = lambda n, word: f"{n} {word}{'' if n == 1 else 's'}"


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def iso(v):
    if not v: return None
    return v if re.search(r"[zZ]|[+-][0-9]{2}:[0-9]{2}$", v) else v.replace(" ", "T", 1) + "Z"


def shortlist(now, deals, stages, rules, most):
    """Field edits do not count as contact. Activities are read only for deals that look quiet or late."""
    limits, out = {s["id"]: s["limitDays"] for s in stages}, []
    for d in deals:
        mails = sorted(filter(None, (iso(d.get("last_incoming_mail_time")), iso(d.get("last_outgoing_mail_time")))), key=ms)
        x = {"id": d["id"], "title": d["title"], "value": d.get("value") or 0, "currency": d["currency"], "ownerId": d["owner_id"], "stageId": d["stage_id"], "addedAt": iso(d["add_time"]), "stageChangedAt": iso(d.get("stage_change_time")),
             "lastMailAt": mails[-1] if mails else None, "closeDate": d.get("expected_close_date") or None, "nextActivityDate": d.get("next_activity_date") or None}
        limit = limits.get(x["stageId"]) or rules["defaultLimitDays"]
        last = max(ms(t) for t in (x["addedAt"], x["stageChangedAt"], x["lastMailAt"]) if t)
        if ms(now) - last > (limit - 1) * DAY or (x["closeDate"] is not None and x["closeDate"] <= now[:10]): out.append(x)
    return out[:most]


def build_input(k):
    now, rules = k.now(), k.setting("RULES", RULES)
    tab = lambda step, name, key: [r for r in k.sheet_rows(step, sheet(k), name) if r.get(key)]
    reps, nudges, snoozes = tab("Read reps", "Reps", "ownerId"), tab("Read reminders", "Reminders", "dealId"), tab("Read snoozes", "Snooze", "dealId")
    get = lambda step, path, query, item=None: k.fetch(step, "GET", f"{API}/{path}", query=query, auth=AUTH, item=item)
    found = get("Get open deals", "deals", {"status": "open", "sort_by": "update_time", "sort_direction": "asc", "include_fields": "next_activity_date,last_incoming_mail_time,last_outgoing_mail_time", "limit": rules["pageSize"]})
    stages = [{"id": s["id"], "name": s["name"], "limitDays": s["days_to_rotten"] if s["is_deal_rot_enabled"] else None} for s in get("Get stages", "stages", {"limit": 500})["data"]]
    won = get("Get won deals", "deals", {"status": "won", "sort_by": "update_time", "sort_direction": "desc", "limit": 200})["data"]
    deals = shortlist(now, found["data"], stages, rules, k.setting("MAX_CHECKS", 100))
    if not deals: k.stop("No quiet or late deals")
    kinds = k.setting("CONTACT_TYPES", ["call", "meeting", "email", "lunch"])
    for i, d in enumerate(deals):
        done = get("Get finished activities", "activities", {"deal_id": d["id"], "done": "true", "sort_by": "due_date", "sort_direction": "desc", "limit": 20}, i)["data"] or []
        d["lastContactAt"] = max((a["marked_as_done_time"] for a in done if a["type"] in kinds and a.get("marked_as_done_time")), key=ms, default=None)
    return {
        "now": now, "stages": stages, "deals": deals, "listCut": bool((found.get("additional_data") or {}).get("next_cursor")), "settings": rules,
        "reps": [{"ownerId": int(r["ownerId"]), "name": r["name"], "slackId": r["slackId"], "managerSlackId": r["managerSlackId"], "awayUntil": r.get("awayUntil") or None} for r in reps],
        "nudges": [{"loggedAt": r["loggedAt"], "dealId": int(r["dealId"]), "kind": r["kind"], "step": int(r["step"]), "outcome": r["outcome"]} for r in nudges],
        "snoozes": [{"dealId": int(r["dealId"]), "until": r["until"]} for r in snoozes if re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", str(r["until"]))],
        "wonDays": [(ms(d["won_time"]) - ms(d["add_time"])) // DAY for d in won if d.get("won_time")]}


# Decide

def next_step(log, quiet, touched, since, s):
    """The reminder that is due now, or None. Reminders start again from the first step after any contact."""
    if any(n["outcome"] == "kept" and since(n["loggedAt"]) < s["keepDays"] for n in log): return None
    if not quiet: return None if any(n["kind"] == "date" and since(n["loggedAt"]) < s["dateRepeatDays"] for n in log) else 1
    earlier = [n for n in log if n["kind"] == "quiet" and ms(n["loggedAt"]) > ms(touched)]
    last = max((n["step"] for n in earlier), default=0)
    if last > 0 and min(since(n["loggedAt"]) for n in earlier if n["step"] == last) < s["gapDays"][min(last, len(s["gapDays"])) - 1]: return None
    return min(last + 1, 4)


def run(data):
    s, now, reps = data["settings"], data["now"], data["reps"]
    local = lambda t: (parse(t).astimezone(timezone.utc) + timedelta(minutes=s["utcOffsetMinutes"])).date()
    today = local(now)
    since = lambda t: (today - (local(t) if "T" in t else date.fromisoformat(t))).days  # whole days; negative for a day ahead
    won = sorted(data["wonDays"])
    mid = len(won) // 2
    usual = None if len(won) < s["minWon"] else won[mid] if len(won) % 2 else (won[mid - 1] + won[mid]) // 2
    by_owner, stages = {r["ownerId"]: r for r in reversed(reps)}, {x["id"]: x for x in reversed(data["stages"])}

    due, notes = [], []
    for d in data["deals"]:
        stage = stages.get(d["stageId"], {"name": "this stage", "limitDays": None})
        limit = stage["limitDays"] or s["defaultLimitDays"]
        touched = max((t for t in (d["addedAt"], d["stageChangedAt"], d["lastMailAt"], d["lastContactAt"]) if t), key=ms)
        quiet_days, ahead = since(touched), -since(d["nextActivityDate"]) if d["nextActivityDate"] else None
        quiet = quiet_days > limit and not (ahead is not None and 0 <= ahead <= s["parkDays"])
        late = d["closeDate"] is not None and since(d["closeDate"]) > 0
        if not quiet and not late: continue
        snooze = next((x for x in data["snoozes"] if x["dealId"] == d["id"] and since(x["until"]) <= 0), None)
        if snooze and -since(snooze["until"]) > s["maxSnoozeDays"]: notes.append(f"Snooze for deal {d['id']} until {snooze['until']} is ignored. The limit is {s['maxSnoozeDays']} days")
        elif snooze: continue
        step = next_step([n for n in data["nudges"] if n["dealId"] == d["id"]], quiet, touched, since, s)
        if step is None: continue
        age, why = since(d["addedAt"]), []
        if quiet:
            why.append(f"no customer contact for {count(quiet_days, 'day')} (limit {limit} in {stage['name']})")
            why.append("nothing is planned" if ahead is None else f"the planned activity of {d['nextActivityDate']} is overdue" if ahead < 0 else f"the next activity is {ahead} days away")
        if late: why.append(f"the expected close date {d['closeDate']} has passed")
        if usual is not None and age > usual * s["cycleFactor"]: why.append(f"open for {age} days, while won deals take {usual}")
        rate = s["rates"].get(d["currency"], 0)
        if not rate: notes.append(f"No exchange rate for {d['currency']}, so deal {d['id']} is ranked last")
        due.append({"deal": d, "rep": by_owner.get(d["ownerId"]), "kind": "quiet" if quiet else "date", "step": step, "quietDays": quiet_days, "why": why, "weight": d["value"] * rate * min(3, quiet_days / limit),
                    "line": f"- <{s['webUrl']}/deal/{d['id']}|{slack_safe(d['title'])}> ({d['currency']} {math.floor(d['value'] + 0.5):,}): {slack_safe('; '.join(why))}"})
    due.sort(key=lambda x: (-x["weight"], x["deal"]["id"]))

    messages, tasks, log = [], [], []
    record = lambda xs: log.extend({"loggedAt": now, "dealId": x["deal"]["id"], "kind": x["kind"], "step": x["step"], "ownerId": x["deal"]["ownerId"], "outcome": "sent"} for x in xs)
    for rep in reps:
        mine = [x for x in due if x["rep"] is rep and x["step"] <= 2]
        chosen, rest = mine[:s["maxPerRep"]], len(mine) - s["maxPerRep"]
        if not chosen: continue
        record(chosen)
        away = rep["awayUntil"] is not None and since(rep["awayUntil"]) <= 0
        lines = [f"{slack_safe(rep['name'])} is away until {rep['awayUntil']}. Please find cover for {count(len(chosen), 'deal')}:" if away
                 else f"Hello {slack_safe(rep['name'])}, {count(len(chosen), 'deal')} {'needs' if len(chosen) == 1 else 'need'} a next step."]
        for step, title in ((1, "*First reminder*"), (2, "*Second reminder, your manager sees these next*")):
            part = [x["line"] for x in chosen if x["step"] == step]
            if part: lines += [title, *part]
        if rest > 0: lines.append(f"{count(rest, 'more deal')} will follow another day.")
        lines.append("Contact the customer, plan an activity, or add the deal to the Snooze tab with a reason.")
        messages.append({"slackId": rep["managerSlackId"] if away else rep["slackId"], "text": "\n".join(lines)})
        tasks += [{"dealId": x["deal"]["id"], "ownerId": x["deal"]["ownerId"], "subject": f"Plan the next step for {x['deal']['title']}", "note": "; ".join(x["why"]), "dueDate": today.isoformat()}
                  for x in chosen if x["kind"] == "quiet" and x["step"] == 1]
    for manager in dict.fromkeys(r["managerSlackId"] for r in reps):
        late = [x for x in due if x["rep"] and x["rep"]["managerSlackId"] == manager and x["step"] == 3]
        if not late: continue
        record(late)
        messages.append({"slackId": manager, "text": "\n".join([f"{count(len(late), 'deal')} had two reminders and still no customer contact.", *(f"{x['line']} ({slack_safe(x['rep']['name'])})" for x in late),
                                                                  "Without contact, you will be asked whether to close them."])})

    orphans = [x["deal"]["id"] for x in due if not x["rep"]]
    if orphans: notes.append(f"The owner is not on the Reps tab for deal {', '.join(map(str, orphans))}")
    if data["listCut"]: notes.append(f"More than {s['pageSize']} open deals. Only the ones updated longest ago were checked")
    # One question at a time, for the deal that has been quiet longest.
    c = min((x for x in due if x["rep"] and x["step"] == 4), key=lambda x: (-x["quietDays"], x["deal"]["id"]), default=None)
    return {"messages": messages, "tasks": tasks, "log": log,
            "close": {"dealId": c["deal"]["id"], "ownerId": c["deal"]["ownerId"], "title": c["deal"]["title"], "stageChangedAt": c["deal"]["stageChangedAt"], "managerSlackId": c["rep"]["managerSlackId"], "repSlackId": c["rep"]["slackId"],
                      "question": f"Close this deal as lost? {slack_safe(c['rep']['name'])} and you were reminded, and nothing happened.\n{c['line']}"} if c else None,
            "opsMessage": "\n".join(["Deal reminders need attention", *(f"- {slack_safe(n)}" for n in notes)]) if notes else None}


# Act

def close_deal(k, c, log):
    """Asks after everything else is logged. A live run that stops here asks the same question when it is repeated."""
    approved = k.approval("Ask manager", c["managerSlackId"], c["question"])
    log("Log question", "asked")
    if not approved:
        log("Log kept", "kept")
        return k.slack("Tell the rep it stays", c["repSlackId"], f"Deal {c['dealId']} stays open. Reminders about it stop for {k.setting('RULES', RULES)['keepDays']} days.")
    deal = k.fetch("Read deal again", "GET", f"{API}/deals/{c['dealId']}", auth=AUTH)["data"]
    if deal["status"] != "open" or (deal.get("stage_change_time") or None) != c["stageChangedAt"]:
        return k.slack("Say it moved", c["managerSlackId"], f"Deal {c['dealId']} changed while you were deciding, so it was not closed.")
    k.send("Mark as lost", "PATCH", f"{API}/deals/{c['dealId']}", {"status": "lost", "lost_reason": "No customer contact after three reminders"}, auth=AUTH)
    log("Log closed", "lost")
    return k.slack("Tell the rep", c["repSlackId"], f"Deal {c['dealId']} was closed as lost by your manager after three reminders without customer contact. Reopen it in Pipedrive if that is wrong.")


def act(k, data, out):
    for m in out["messages"]: k.slack("Send reminder", m["slackId"], m["text"])
    for t in out["tasks"]:
        k.send("Create task", "POST", f"{API}/activities", {"subject": t["subject"], "type": "task", "owner_id": t["ownerId"], "deal_id": t["dealId"], "due_date": t["dueDate"], "note": t["note"]}, auth=AUTH)
    k.sheet_append("Log reminders", sheet(k), "Reminders", COLUMNS, out["log"])
    if out["opsMessage"]: k.slack("Tell operations", k.setting("OPS_CHANNEL", "#sales-ops"), out["opsMessage"])
    c = out["close"]
    if c: close_deal(k, c, lambda step, outcome: k.sheet_append(step, sheet(k), "Reminders", COLUMNS, [{"loggedAt": data["now"], "dealId": c["dealId"], "kind": "quiet", "step": 4, "ownerId": c["ownerId"], "outcome": outcome}]))


if __name__ == "__main__":
    main(build_input, run, act)
