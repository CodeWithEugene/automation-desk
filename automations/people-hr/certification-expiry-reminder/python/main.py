"""Remind certificate holders in stages, verify uploads and keep uncovered shifts off the roster."""
import re
import sys
from datetime import date
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared" / "kit" / "python"))
import adesk  # pylint: disable=wrong-import-position

SENT = ["date", "key"]
BLOCK = ["shiftId", "date", "employeeId", "type", "blockedOn"]
STAGES = (7, 14, 30, 60, 90)


# Collect

def yes(value):
    return value is True or str(value).lower() == "yes"


def build_input(k):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    settings = {"leadFromDays": k.setting("LEAD_FROM_DAYS", 30)}
    people = k.sheet_rows("Read people", sheet, "People")
    requirements = k.sheet_rows("Read requirements", sheet, "Requirements")
    certificates = k.sheet_rows("Read certificates", sheet, "Certificates")
    shifts = k.sheet_rows("Read roster", sheet, "Shifts")
    sent = k.sheet_rows("Read sent reminders", sheet, "Sent")
    blocks = k.sheet_rows("Read shift blocks", sheet, "Blocks")
    now = k.now()
    return {"now": now, "today": now[:10], "people": [p for p in people if p.get("employeeId")],
            "requirements": [{"role": r["role"], "type": r["type"], "graceDays": int(r.get("graceDays") or 0), "blocksShifts": yes(r.get("blocksShifts"))} for r in requirements if r.get("type")],
            "certificates": [{"certId": str(c["certId"]), "employeeId": c["employeeId"], "type": c["type"], "expires": str(c["expires"]), "verified": yes(c.get("verified")),
                              "evidence": c.get("evidence") or ""} for c in certificates if c.get("certId")],
            "shifts": [{"shiftId": str(s["shiftId"]), "employeeId": s["employeeId"], "date": s["date"], "requires": s["requires"]} for s in shifts if s.get("shiftId")],
            "sent": [{"key": s["key"]} for s in sent if s.get("key")], "blocks": [{"shiftId": str(b["shiftId"])} for b in blocks if b.get("shiftId")], "settings": settings}


# Decide

def is_date(text):
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(text)):
        return False
    try:
        date.fromisoformat(text)
    except ValueError:
        return False
    return True


def days_between(start, end):
    return (date.fromisoformat(end) - date.fromisoformat(start)).days


def notice(person, kind, current, left, stage):
    expires = current["expires"]
    subject = f"Your {kind} has expired" if left < 0 else f"Your {kind} expires in {left} day(s)"
    fact = f"Your {kind} expired on {expires}." if left < 0 else f"Your {kind} expires on {expires}, in {left} day(s)."
    return {"email": person["email"], "name": person["name"], "type": kind, "stage": str(stage), "daysLeft": left, "expires": expires, "subject": subject,
            "text": "\n".join([f"Hello {person['name']},", "", fact, "Please book the renewal and upload the new certificate. It counts once somebody has checked it."])}


class Check:
    def __init__(self, data):
        self.data, self.today = data, data["today"]
        self.sent = {s["key"] for s in data["sent"]}
        names = ["notices", "verify", "blockShifts", "leadAlerts", "missing", "problems", "logRows"]
        self.out = {"status": "nothing", "today": self.today, **{n: [] for n in names}}

    def once(self, key):
        """True the first time a message is due; records it."""
        if key in self.sent:
            return False
        self.out["logRows"].append({"date": self.today, "key": key})
        return True

    def one(self, person, kind, rule, held):
        out = self.out
        rows = sorted((c for c in held if c["type"] == kind and is_date(c["expires"])), key=lambda c: c["expires"], reverse=True)
        current = next((c for c in rows if c["verified"]), None)
        pending = next((c for c in rows if not c["verified"] and (not current or c["expires"] > current["expires"])), None)
        if pending and self.once(f"verify|{pending['certId']}"):
            out["verify"].append({"certId": pending["certId"], "name": person["name"], "type": kind, "expires": pending["expires"], "evidence": pending["evidence"]})
        if not current:
            if not rule:
                return
            if not pending and self.once(f"missing|{person['employeeId']}|{kind}"):
                out["missing"].append(f"{person['name']} ({person['role']}) has no verified {kind}")
        left = days_between(self.today, current["expires"]) if current else None
        lapsed = not current or left < -(rule["graceDays"] if rule else 0)
        if current:
            stage = "expired" if left < 0 else next((s for s in STAGES if left <= s), None)
            if stage is not None and not (pending and stage != "expired") and self.once(f"{current['certId']}|{current['expires']}|{stage}"):
                out["notices"].append(notice(person, kind, current, left, stage))
                if stage == "expired" or stage <= self.data["settings"]["leadFromDays"]:
                    what = f"expired on {current['expires']}" if left < 0 else f"expires {current['expires']}"
                    out["leadAlerts"].append(f"{person['name']}: {kind} {what} (lead: {person['leadName']})")
        if not rule or not rule["blocksShifts"]:
            return
        blocked = {b["shiftId"] for b in self.data["blocks"]}
        for s in self.data["shifts"]:
            if (s["employeeId"] == person["employeeId"] and s["requires"] == kind and s["date"] >= self.today and s["shiftId"] not in blocked
                    and (lapsed or days_between(current["expires"], s["date"]) > rule["graceDays"])):
                out["blockShifts"].append({"shiftId": s["shiftId"], "date": s["date"], "employeeId": person["employeeId"], "name": person["name"], "type": kind})


def run(data):
    check = Check(data)
    out = check.out
    for person in data["people"]:
        required = [r for r in data["requirements"] if r["role"] in (person["role"], "*")]
        held = [c for c in data["certificates"] if c["employeeId"] == person["employeeId"]]
        out["problems"] += [f"{person['name']}: {c['type']} has no valid expiry date (\"{c['expires']}\")" for c in held if not is_date(c["expires"])]
        for kind in dict.fromkeys([r["type"] for r in required] + [c["type"] for c in held]):
            check.one(person, kind, next((r for r in required if r["type"] == kind), None), held)
    out["blockShifts"].sort(key=lambda s: (s["date"], s["shiftId"]))
    out["status"] = "work" if any(out[n] for n in ["notices", "verify", "blockShifts", "missing", "problems"]) else "nothing"
    listed = [f"- {s['date']} {s['name']}, shift {s['shiftId']}: {s['type']}" for s in out["blockShifts"]]
    out["blockText"] = f"{len(listed)} rostered shift(s) have no valid certificate:\n" + "\n".join(listed) + "\nMark them as not allowed to be worked?"
    out["leadText"] = "Certificates that need your attention:\n" + "\n".join(f"- {a}" for a in out["leadAlerts"])
    out["gapText"] = "Certificate records to fix:\n" + "\n".join(f"- {a}" for a in out["missing"] + out["problems"])
    return out


# Act

def act(k, data, out):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    lead = k.setting("LEAD_CHANNEL", "#shift-leads")
    compliance = k.setting("COMPLIANCE_CHANNEL", "#compliance")
    for n in out["notices"]:
        k.gmail("Email the holder", n["email"], n["subject"], n["text"])
    if out["leadAlerts"]:
        k.slack("Tell shift leads", lead, out["leadText"])
    for v in out["verify"]:
        text = f"New certificate {v['certId']}, valid to {v['expires']}. Evidence: {v['evidence']}. Check it with the issuer, then set verified to yes."
        fields = {"project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": f"Verify {v['type']} for {v['name']}",
                  "description": {"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]}}
        k.send("Open verification task", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/3/issue", {"fields": fields}, auth="basic:JIRA_EMAIL:JIRA_API_TOKEN")
    if out["missing"] or out["problems"]:
        k.slack("Report record gaps", compliance, out["gapText"])
    if out["blockShifts"]:
        if k.approval("Ask compliance to block", compliance, out["blockText"]):
            rows = [{"shiftId": s["shiftId"], "date": s["date"], "employeeId": s["employeeId"], "type": s["type"], "blockedOn": data["today"]} for s in out["blockShifts"]]
            k.sheet_append("Record blocks", sheet, "Blocks", BLOCK, rows)
            roster = k.setting("ROSTER_CHANNEL", "#rostering")
            for r in rows:
                k.slack("Ask rostering for cover", roster, f"Find cover for shift {r['shiftId']} on {r['date']} ({r['type']}).")
        else:
            k.slack("Escalate open shifts", lead, f":rotating_light: Not decided. These shifts still have no valid certificate:\n{out['blockText']}")
    k.sheet_append("Append sent log", sheet, "Sent", SENT, out["logRows"])


if __name__ == "__main__":
    adesk.main(build_input, run, act)
