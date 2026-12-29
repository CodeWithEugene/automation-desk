"""VIP ticket escalation with reply deadlines. See ../README.md."""
import re
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

DAY = 86400
WORDS = {1: ["outage", "down", "breach", "data loss", "cannot log in", "can't log in"], 2: ["error", "broken", "failing", "fails", "blocked"]}
AUTH = "basic:ZENDESK_USER:ZENDESK_API_TOKEN"
COLUMNS = ["ticketId", "severity", "outcome", "detail", "at"]
MINUTES = {"platinum": [15, 60, 240], "gold": [30, 120, 480]}


def ts(t): return datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp()


def iso(t):
    d = datetime.fromtimestamp(t, timezone.utc)
    return d.strftime("%Y-%m-%dT%H:%M:%S.") + f"{d.microsecond // 1000:03d}Z"


FAILED = " PagerDuty did not open a new incident; one may already be open. Check PagerDuty."


def zendesk(k): return k.setting("ZENDESK_URL", "https://example.zendesk.com")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def agent_replied(talk):
    staff = {u["id"] for u in talk.get("users") or [] if u["role"] != "end-user"}
    return any(c["public"] and c["author_id"] in staff for c in talk["comments"])


# Collect

def build_input(k):
    ticket_id = int(k.event("Ticket changed")["ticket_id"])
    t = k.fetch("Fetch ticket", "GET", f"{zendesk(k)}/api/v2/tickets/{ticket_id}", auth=AUTH)["ticket"]
    talk = k.fetch("Fetch replies", "GET", f"{zendesk(k)}/api/v2/tickets/{t['id']}/comments?include=users", auth=AUTH)
    org = t.get("organization_id")
    others = k.fetch("Fetch organisation tickets", "GET", f"{zendesk(k)}/api/v2/organizations/{org or 0}/tickets", auth=AUTH, soft=True).get("tickets") or []
    accounts = k.sheet_rows("Read accounts", sheet(k), "Accounts")
    logged = k.sheet_rows("Read escalation log", sheet(k), "Escalations")
    account = next((a for a in accounts if org and a.get("orgId") == org), None)
    role = {u["id"]: u["role"] for u in talk.get("users") or []}
    return {"now": k.now(),
            "ticket": {"id": t["id"], "subject": t.get("subject") or "", "description": str(t.get("description") or "")[:2000], "priority": t["priority"], "status": t["status"], "tags": t["tags"]},
            "account": {"name": account["name"], "tier": account["tier"], "manager": account.get("manager") or None} if account else None,
            "comments": [{"public": c["public"], "fromAgent": role.get(c["author_id"]) in ("agent", "admin")} for c in talk["comments"]],
            "openCount": sum(o["status"] not in ("solved", "closed") for o in others),
            "log": [{"severity": l["severity"]} for l in logged if l.get("ticketId") == t["id"] and l.get("outcome") == "escalated"],
            "settings": {"pileUp": k.setting("PILE_UP", 3), "ackMinutes": k.setting("ACK_MINUTES", MINUTES), "fallbackManager": k.setting("FALLBACK_MANAGER", "cs-team@example.com")}}


# Decide

def add_working_minutes(t, minutes):
    """Adds working minutes, Monday to Friday 09:00 to 17:00 UTC."""
    left = minutes * 60
    while True:
        midnight = t // DAY * DAY
        weekday = datetime.fromtimestamp(t, timezone.utc).weekday()
        opening, closing = midnight + 9 * 3600, midnight + 17 * 3600
        if weekday < 5 and t < closing:
            start = max(t, opening)
            if left <= closing - start: return start + left
            left -= closing - start
        t = opening + DAY


def run(data):
    ticket, account, cfg = data["ticket"], data["account"], data["settings"]
    skip = lambda reason: {"action": "skip", "reason": reason, "tier": None, "severity": None, "ackBy": None, "finalBy": None, "page": False, "priority": None,
                           "summary": "", "accountManager": None}
    tier = account["tier"] if account else "gold" if "vip" in ticket["tags"] else None
    if tier not in ("platinum", "gold"): return skip("not a VIP account")
    if ticket["status"] in ("solved", "closed"): return skip(f"ticket is {ticket['status']}")
    if any(c["public"] and c["fromAgent"] for c in data["comments"]): return skip("an agent already replied")

    text = f"{ticket['subject']} {ticket['description']}".lower()
    words = re.split(r"[^a-z']+", text)
    has = lambda level: next((w for w in WORDS[level] if (w in text if " " in w else w in words)), None)
    severity, why = 3, "no urgent words"
    if ticket["priority"] == "urgent" or has(1): severity, why = 1, f'says "{has(1)}"' if has(1) else "marked urgent"
    elif ticket["priority"] == "high" or has(2): severity, why = 2, f'says "{has(2)}"' if has(2) else "marked high"
    open_count = data["openCount"]
    if severity > 1 and open_count >= cfg["pileUp"]: severity, why = severity - 1, f"{why}, {open_count} open tickets"

    if any(l["severity"] <= severity for l in data["log"]): return skip("already escalated at this severity")

    minutes = cfg["ackMinutes"][tier][severity - 1]
    now = ts(data["now"])
    # Severity 1 and 2 run around the clock. Severity 3 counts working hours only.
    due = lambda start: start + minutes * 60 if severity < 3 else add_working_minutes(start, minutes)
    ack = due(now)
    moment = datetime.fromtimestamp(now, timezone.utc)
    off_hours = moment.weekday() >= 5 or moment.hour < 9 or moment.hour >= 17
    who = account["name"] if account else "a tagged VIP"
    return {"action": "escalate", "reason": why, "tier": tier, "severity": severity, "ackBy": iso(ack), "finalBy": iso(due(ack)),
            "page": severity == 1 or (severity == 2 and tier == "platinum" and off_hours), "priority": {1: "urgent", 2: "high", 3: "normal"}[severity],
            "summary": f"Severity {severity} {tier} ticket {ticket['id']} from {who}: {ticket['subject']} ({why}). Reply due {iso(ack)[:16]}Z.",
            "accountManager": (account or {}).get("manager") or cfg["fallbackManager"]}


# Act

def act(k, data, out):
    ticket = data["ticket"]["id"]
    log = lambda step, row: k.sheet_append(step, sheet(k), "Escalations", COLUMNS, [{"ticketId": ticket, **row}])
    if out["action"] != "escalate": return log("Record why not", {"outcome": "skipped", "detail": out["reason"], "at": data["now"]})
    k.send("Raise priority", "PUT", f"{zendesk(k)}/api/v2/tickets/{ticket}", {"ticket": {"priority": out["priority"]}}, auth=AUTH)
    paged = {}
    if out["page"]:
        try: paged = k.send("Page on-call", "POST", "https://api.pagerduty.com/incidents", auth="header:Authorization:PAGERDUTY_AUTHORIZATION",
               headers={"from": k.setting("PAGERDUTY_FROM", "oncall@example.com")}, body={"incident": {"type": "incident", "title": out["summary"],
               "service": {"id": k.setting("PAGERDUTY_SERVICE", "PSERVICE1"), "type": "service_reference"}, "incident_key": f"zendesk-{ticket}"}})
        except RuntimeError as e: paged = {"error": str(e)}  # a repeated incident key is refused
    k.slack("Tell the VIP channel", k.setting("VIP_CHANNEL", "#vip"), out["summary"] + (FAILED if paged.get("error") else ""))
    k.gmail("Email account manager", out["accountManager"], f"VIP ticket {ticket}", out["summary"])
    log("Log escalation", {"severity": out["severity"], "outcome": "escalated", "detail": out["reason"], "at": data["now"]})

    def replied(step, deadline):
        # shortcut: sleeps until the deadline; a restart loses the wait, so use n8n where the process is not kept running.
        if k.live: time.sleep(max(0, ts(deadline) - ts(k.now())))
        return agent_replied(k.fetch(step, "GET", f"{zendesk(k)}/api/v2/tickets/{ticket}/comments?include=users", auth=AUTH))

    if replied("Read replies again", out["ackBy"]): return log("Log answered in time", {"outcome": "answered", "at": out["ackBy"]})
    k.slack("Escalate to the lead", k.setting("LEAD_CHANNEL", "#support-leads"), f":warning: No reply yet. {out['summary']} Take it over now.")
    if replied("Read replies once more", out["finalBy"]): return log("Log late answer", {"outcome": "answered late", "at": out["finalBy"]})
    k.gmail("Email the director", k.setting("DIRECTOR_EMAIL", "director@example.com"), f"Unanswered VIP ticket {ticket}",
            f"{out['summary']}\n\nNobody has replied, including after the support lead was told.")
    return log("Log missed target", {"outcome": "missed", "at": out["finalBy"]})


if __name__ == "__main__":
    main(build_input, run, act)
