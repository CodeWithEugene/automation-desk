"""Joiner account provisioning in Okta. See ../README.md."""
import re
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

FIELDS = ["employeeId", "firstName", "lastName", "personalEmail", "department", "title", "managerEmail", "startDate", "type", "endDate"]
COLUMNS = ["employeeId", "login", "status", "reason", "oktaId", "at"]
TABLE = {"a": "àáâãäåāăą", "c": "çćč", "d": "đď", "e": "èéêëēėęě", "g": "ğ", "i": "ìíîïīįı", "l": "ł", "n": "ñńň", "o": "òóôõöøōő", "r": "ř", "s": "šśş", "t": "ťţ", "u": "ùúûüūůűų", "y": "ýÿ", "z": "žźż"}
SPECIAL = {"ß": "ss", "æ": "ae", "œ": "oe"}


def slug(value):
    out = "".join(next((k for k, v in TABLE.items() if ch in v), SPECIAL.get(ch, ch)) for ch in value.lower())
    return re.sub(r"[ '’.]", "", out)


def text(value): return "" if value is None else str(value).strip()


# Collect

def build_input(k):
    sheet = k.setting("SHEET_ID", "YOUR_SHEET_ID")
    okta = k.setting("OKTA_URL", "https://example.okta.com")
    lead, now = k.setting("LEAD_DAYS", 7), k.now()
    joiners = k.sheet_rows("Read joiners", sheet, "Joiners")
    roles = k.sheet_rows("Read role matrix", sheet, "Roles")
    log = [{f: text(r.get(f)) for f in ("employeeId", "login", "status", "reason")} for r in k.sheet_rows("Read provisioning log", sheet, "Provisioning") if text(r.get("employeeId"))]
    horizon = (date.fromisoformat(now[:10]) + timedelta(days=lead)).isoformat()
    due = [{f: text(j.get(f)) for f in FIELDS} for j in joiners if text(j.get("employeeId"))]
    due = [j for j in due if not any(r["employeeId"] == j["employeeId"] and r["status"] == "activated" for r in log)
           and not (re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", j["startDate"]) and j["startDate"] > horizon)]
    if not due: k.stop("Nobody is due")
    clean = lambda v: re.sub(r'["\\]', "", v.lower())
    terms = []
    for j in due:
        login = clean(f"{slug(j['firstName'])}.{slug(j['lastName'])}")
        terms += [f'profile.employeeNumber eq "{clean(j["employeeId"]).upper()}"', f'profile.login sw "{login}"', f'profile.login eq "{clean(j["managerEmail"])}"']
    found = k.fetch("Search Okta", "GET", okta + "/api/v1/users", query={"search": " or ".join(dict.fromkeys(terms)), "limit": "200"}, auth="header:authorization:OKTA_AUTHORIZATION")
    accounts = [{"id": u["id"], "status": u["status"], "login": text((u.get("profile") or {}).get("login")).lower(), "employeeNumber": text((u.get("profile") or {}).get("employeeNumber"))}
                for u in found if u.get("id")]
    return {"now": now, "joiners": due, "log": log,
            "roles": [{"department": text(r.get("department")), "title": text(r.get("title")), "groups": text(r.get("groups")), "privileged": text(r.get("privileged")).lower() == "yes"} for r in roles if text(r.get("department"))],
            "accounts": accounts, "settings": {"oktaUrl": okta, "domain": k.setting("DOMAIN", "example.com"), "leadDays": lead}}


# Decide

def days_until(value, now):
    """Days from today to a date, or None when it is not a real date."""
    if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value): return None
    try: return (date.fromisoformat(value) - date.fromisoformat(now[:10])).days
    except ValueError: return None


def same(a, b): return a.lower() == b.lower()


def problem(j, days, now, data):
    """(reason, role) for a new account: the first thing that stops it, else the role row."""
    checks = [("firstName", j["firstName"]), ("lastName", j["lastName"]), ("personalEmail", re.fullmatch(r"[^@\s]+@[^@\s]+\.[^@\s]+", j["personalEmail"])),
              ("department", j["department"]), ("title", j["title"]), ("managerEmail", j["managerEmail"])]
    missing = [name for name, ok in checks if not ok]
    if missing: return f"missing or invalid {', '.join(missing)}", None
    if days is None: return "the start date is not a date (use YYYY-MM-DD)", None
    if days < -14: return "the start date passed more than 14 days ago", None
    if same(j["type"], "contractor") and days_until(j["endDate"], now) is None: return "a contractor needs an end date", None
    in_dept = [r for r in data["roles"] if same(r["department"], j["department"])]
    role = next((r for r in in_dept if same(r["title"], j["title"])), None) or next((r for r in in_dept if r["title"] == "*"), None)
    if not role: return f"no role matrix row for {j['department']} / {j['title']}", None
    if not any(same(a["login"], j["managerEmail"]) and a["status"] == "ACTIVE" for a in data["accounts"]): return "the manager has no active account", None
    if not all(re.fullmatch(r"[a-z0-9-]+", slug(j[f])) for f in ("firstName", "lastName")): return "the name cannot be turned into a login automatically", None
    return "", role


def run(data):
    now, cfg = data["now"], data["settings"]
    plans, waiting, still = [], [], 0
    taken = {a["login"] for a in data["accounts"]} | {r["login"] for r in data["log"] if r["login"]}
    for j in data["joiners"]:
        history = [r for r in data["log"] if r["employeeId"] == j["employeeId"]]
        last = history[-1] if history else None
        days = days_until(j["startDate"], now)
        if (last and last["status"] == "activated") or (days is not None and days > cfg["leadDays"]): continue
        name = f"{j['firstName']} {j['lastName']}".strip()
        account = next((a for a in data["accounts"] if same(a["employeeNumber"], j["employeeId"])), None)
        reason = role = None
        if account:
            if account["status"] in ("DEPROVISIONED", "SUSPENDED"): reason = "an old account exists for this employee id, so a person must decide about the rehire"
            else:
                if account["status"] == "STAGED" and days is not None and days <= 0:
                    plans.append({"action": "activate", "employeeId": j["employeeId"], "login": account["login"], "manager": j["managerEmail"],
                                  "url": f"{cfg['oktaUrl']}/api/v1/users/{account['id']}/lifecycle/activate?sendEmail=true", "subject": f"{name} can sign in today",
                                  "text": f"The account {account['login']} for {name} is now active. The activation email went to their personal address."})
                elif account["status"] == "STAGED": waiting.append(f"{account['login']} activates on {j['startDate']}")
                continue
        else:
            if last and last["status"] == "declined":
                waiting.append(f"{name}: privileged access was declined")
                continue
            reason, role = problem(j, days, now, data)
        if reason:
            if last and last["status"] == "blocked" and last["reason"] == reason: still += 1
            else:
                plans.append({"action": "block", "employeeId": j["employeeId"], "login": account["login"] if account else "", "reason": reason, "subject": f"Joiner blocked: {name or j['employeeId']}",
                              "text": f"{name} ({j['employeeId']}), starting {j['startDate'] or 'unknown'}, cannot be provisioned: {reason}. Fix the joiner record; the next run picks it up."})
            continue
        base = f"{slug(j['firstName'])}.{slug(j['lastName'])}"
        login, n = f"{base}@{cfg['domain']}", 2
        while login in taken:
            login, n = f"{base}{n}@{cfg['domain']}", n + 1
        taken.add(login)
        live = days <= 0
        groups = [g.strip() for g in role["groups"].split(";") if g.strip()]
        profile = {"firstName": j["firstName"], "lastName": j["lastName"], "login": login, "email": login, "secondEmail": j["personalEmail"],
                   "employeeNumber": j["employeeId"], "department": j["department"], "title": j["title"], "manager": j["managerEmail"]}
        question = f"{name} starts {j['startDate']} as {j['title']} ({j['department']}), a privileged role with {len(groups)} group(s). Create {login}?" if role["privileged"] else ""
        state = "It is active now." if live else f"It stays inactive until {j['startDate']}."
        plans.append({"action": "approve" if role["privileged"] else "create", "employeeId": j["employeeId"], "login": login, "manager": j["managerEmail"], "status": "activated" if live else "staged",
                      "url": f"{cfg['oktaUrl']}/api/v1/users?activate={'true' if live else 'false'}", "body": {"profile": profile, "groupIds": groups}, "question": question,
                      "subject": f"Account for {name}", "text": f"{login} was created for {name} with {len(groups)} group(s). {state}"})
    count = lambda action: sum(p["action"] == action for p in plans)
    lines = []
    if plans or waiting or still:
        lines = [f"Joiners: {count('create')} to create, {count('approve')} awaiting approval, {count('activate')} to activate, {count('block')} newly blocked, {still} still blocked.",
                 *[f"- {w}" for w in waiting]]
    return {"plans": plans, "summary": "\n".join(lines)}


# Act

def act(k, data, out):
    sheet, channel = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("IT_CHANNEL", "#it-onboarding")
    okta_auth = "header:authorization:OKTA_AUTHORIZATION"

    def record(step, p, **fields):
        k.sheet_append(step, sheet, "Provisioning", COLUMNS, [{"employeeId": p["employeeId"], "login": p["login"], "at": data["now"], **fields}])

    def create(p, step, record_step, mail_step):
        made = k.send(step, "POST", p["url"], p["body"], auth=okta_auth)
        record(record_step, p, status=p["status"], oktaId=made.get("id"))
        k.gmail(mail_step, p["manager"], p["subject"], p["text"])

    if out["summary"]: k.slack("Post morning summary", channel, out["summary"])
    for p in out["plans"]:
        if p["action"] == "create": create(p, "Create account", "Record account", "Tell manager")
        elif p["action"] == "approve":
            if k.approval("Ask IT to approve", channel, p["question"]): create(p, "Create privileged account", "Record privileged account", "Tell privileged manager")
            else: record("Record refusal", p, status="declined", reason="Privileged access not approved")
        elif p["action"] == "activate":
            k.send("Activate account", "POST", p["url"], auth=okta_auth)
            record("Record activation", p, status="activated")
            k.gmail("Tell manager it is live", p["manager"], p["subject"], p["text"])
        else:
            k.send("Open HR ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
                "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": p["subject"], "description": p["text"]}})
            record("Record block", p, status="blocked", reason=p["reason"])


if __name__ == "__main__":
    main(build_input, run, act)
