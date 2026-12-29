"""Offboard a leaver: inventory, approve, act at the right time, then prove it. See ../README.md."""
import re
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

GOOGLE = "https://admin.googleapis.com/admin/directory/v1/users/"
TRANSFER = "https://admin.googleapis.com/admin/datatransfer/v1"
OAUTH = "bearer:GOOGLE_ADMIN_TOKEN"
OKTA_AUTH = "header:Authorization:OKTA_AUTH_HEADER"
AUDIT = ["email", "outcome", "detail", "loggedAt"]


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def channel(k, kind):
    return k.setting(f"{kind.upper()}_CHANNEL", {"hr": "#people-ops", "it": "#it-offboarding", "security": "#security"}[kind])


def fallback(k): return k.setting("FALLBACK_OWNER", "it-archive@example.com")


def okta_url(k, email): return f"{k.setting('OKTA_URL', 'https://example.okta.com')}/api/v1/users/{quote(email, safe='')}"


def google_url(email): return GOOGLE + quote(email, safe="")


def rows(k, step, tab): return k.sheet_rows(step, sheet(k), tab)


def mine(found, field, email): return [r for r in found if str(r.get(field) or "").lower() == email]


# Collect

def build_input(k):
    body = k.event("HR leaver webhook") or {}
    now = k.now()
    email = str(body.get("email") or "").strip().lower()
    kind, effective = str(body.get("type") or ""), str(body.get("effectiveAt") or "")
    if not (re.fullmatch(r"[a-z0-9._+-]+@[a-z0-9.-]+", email) and email.split("@")[1] == k.setting("COMPANY_DOMAIN", "example.com")
            and kind in ("voluntary", "involuntary") and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", effective)):
        k.slack("Reject the request", channel(k, "hr"), ":warning: An offboarding request was refused. It needs a company address, type voluntary or involuntary, and effectiveAt like 2027-01-15T17:00:00Z.")
        k.stop("Unusable request")

    records = mine(rows(k, "Read HR record", "Leavers"), "email", email)
    hr = records[0] if records else None
    okta = k.fetch("Okta account", "GET", okta_url(k, email), auth=OKTA_AUTH, soft=True)
    apps = k.fetch("Okta applications", "GET", okta_url(k, email) + "/appLinks", auth=OKTA_AUTH, soft=True)
    roles = k.fetch("Okta admin roles", "GET", okta_url(k, str(okta.get("id"))) + "/roles", auth=OKTA_AUTH, soft=True)
    google = k.fetch("Google account", "GET", google_url(email), auth=OAUTH, soft=True)
    manager_email = str((hr or {}).get("managerEmail") or "").lower() or fallback(k)
    manager = k.fetch("Manager account", "GET", google_url(manager_email), auth=OAUTH, soft=True)
    owned = mine(rows(k, "Read owned items", "Owned"), "owner", email)
    assets = mine(rows(k, "Read hardware", "Assets"), "email", email)
    errors = [name for name, r in (("Okta account", okta), ("Okta applications", apps), ("Okta admin roles", roles), ("Google account", google)) if isinstance(r, dict) and r.get("error")]
    return {"now": now, "request": {"email": email, "type": kind, "effectiveAt": effective},
            "hr": {"status": hr["status"], "type": hr["type"], "effectiveAt": hr["effectiveAt"], "managerEmail": hr["managerEmail"], "githubLogin": hr.get("githubLogin") or None} if hr else None,
            "okta": {"id": okta.get("id"), "status": okta.get("status")},
            "roles": [r["type"] for r in roles if r.get("type")] if isinstance(roles, list) else [],
            "apps": [a["label"] for a in apps if a.get("label")] if isinstance(apps, list) else [],
            "google": {"exists": bool(google.get("id")), "id": google.get("id"), "suspended": google.get("suspended") is True,
                       "isAdmin": google.get("isAdmin") is True or google.get("isDelegatedAdmin") is True},
            "manager": {"id": manager["id"], "suspended": manager.get("suspended") is True} if manager.get("id") else None,
            "owned": [{"item": o["item"], "kind": o["kind"], "successor": o.get("successor") or None} for o in owned],
            "assets": [{"asset": a["asset"], "tag": a["tag"]} for a in assets], "readErrors": errors,
            "settings": {"manualApps": k.setting("MANUAL_APPS", ["Figma", "Notion", "Zoom"]), "fallbackOwner": fallback(k),
                         "fallbackOwnerId": k.setting("FALLBACK_OWNER_ID", "100000000000000000000")}}


# Decide

def run(data):
    request, hr, okta, google, manager = data["request"], data["hr"], data["okta"], data["google"], data["manager"]
    cfg, email = data["settings"], data["request"]["email"].lower()
    blockers, warnings = [], []
    if not hr: blockers.append("HR has no leaver record for this address")
    else:
        if hr["status"] != "confirmed": blockers.append(f"The HR record is {hr['status'] or 'not confirmed'}")
        if hr["effectiveAt"] != request["effectiveAt"] or hr["type"] != request["type"]: blockers.append("The request does not match the HR record")
    if data["readErrors"]: blockers.append(f"Could not read: {', '.join(data['readErrors'])}. An unread account is not an absent one")

    privileged = google["isAdmin"] or bool(data["roles"])
    # Transferring to someone who is leaving or suspended would strand the files again.
    manager_email = str((hr or {}).get("managerEmail") or "").lower()
    usable = bool(hr) and bool(manager) and not manager["suspended"] and manager_email != email
    successor = manager_email if usable else cfg["fallbackOwner"].lower()
    successor_id = manager["id"] if usable else cfg["fallbackOwnerId"]
    if not usable: warnings.append(f"No usable manager, so {successor} receives the files and owned items")
    if privileged: warnings.append(f"Privileged account ({', '.join([*data['roles'], *(['Google admin'] if google['isAdmin'] else [])])}): a security approver decides")

    status_now = okta["status"]
    okta_action = "suspend" if status_now == "ACTIVE" else "deactivate" if status_now and status_now not in ("SUSPENDED", "DEPROVISIONED") else "none"
    actions = {"okta": okta_action, "clearSessions": bool(okta["id"]) and status_now != "DEPROVISIONED", "suspendGoogle": google["exists"] and not google["suspended"],
               "signOutGoogle": google["exists"], "transferDrive": google["exists"], "removeGithub": bool(hr and hr["githubLogin"])}

    listed = [a.lower() for a in cfg["manualApps"]]
    manual = [f"Remove the local account in {a}; single sign-on does not delete it" for a in data["apps"] if a.lower() in listed]
    for o in data["owned"]:
        named = str(o["successor"] or "").lower()
        rotate = " and rotate it" if re.search("key|token|secret|password|service account", o["kind"], re.I) else ""
        manual.append(f'Hand {o["kind"]} "{o["item"]}" to {named if named and named != email else successor}{rotate}')
    manual += [f"Collect {a['asset']} ({a['tag']})" for a in data["assets"]]

    urgent = request["type"] == "involuntary"
    run_at = data["now"] if urgent else request["effectiveAt"]
    status = "blocked" if blockers else "ready"
    plan = [None if okta_action == "none" else f"{okta_action} Okta", "clear sessions and tokens" if actions["clearSessions"] else None,
            "suspend Google" if actions["suspendGoogle"] else None, "sign out Google" if actions["signOutGoogle"] else None,
            f"move Drive to {successor}" if actions["transferDrive"] else None, f"remove {hr['githubLogin']} from GitHub" if actions["removeGithub"] else None]
    if status == "blocked": message = "\n".join([f"Offboarding {request['email']} is BLOCKED.", *(f"- {b}" for b in blockers)])
    else:
        message = "\n".join([f"Offboard {request['email']} ({request['type']}) at {run_at}.", f"Automatic: {'; '.join(p for p in plan if p) or 'nothing'}",
                             *(f"By hand: {m}" for m in manual), *(f"Note: {w}" for w in warnings)])
    return {"status": status, "urgent": urgent, "privileged": privileged, "runAt": run_at, "successor": successor, "successorId": successor_id,
            "actions": actions, "manual": manual, "warnings": warnings, "blockers": blockers, "message": message}


# Act

def act(k, data, out):
    email = data["request"]["email"]

    def log(step, outcome):
        k.sheet_append(step, sheet(k), "Audit", AUDIT, [{"email": email, "outcome": outcome, "detail": out["message"], "loggedAt": data["now"]}])

    if out["status"] == "blocked":
        k.slack("Report the block", channel(k, "hr"), out["message"])
        return log("Log blocked", "blocked")
    if not k.approval("Approve the plan", channel(k, "security" if out["privileged"] else "it"), f"{out['message']}\n\nRun this plan?"):
        k.slack("Report refusal", channel(k, "hr"), f":no_entry: The offboarding plan for {email} was not approved. Nothing was changed.")
        return log("Log refusal", "declined")
    if k.live:
        due = datetime.fromisoformat(out["runAt"].replace("Z", "+00:00"))
        time.sleep(max(0, (due - datetime.now(timezone.utc)).total_seconds()))
    again = mine(rows(k, "Read HR record again", "Leavers"), "email", email)
    if not (again and again[0]["status"] == "confirmed" and again[0]["effectiveAt"] == data["request"]["effectiveAt"]):
        k.slack("Report withdrawal", channel(k, "hr"), f":pause_button: The HR record for {email} changed while waiting. Nothing was done.")
        return log("Log withdrawal", "withdrawn")
    close_accounts(k, data, out)
    return prove(k, data, out, log)


def close_accounts(k, data, out):
    email, actions = data["request"]["email"], out["actions"]
    if actions["okta"] == "suspend": k.send("Suspend Okta", "POST", okta_url(k, email) + "/lifecycle/suspend", auth=OKTA_AUTH)
    if actions["okta"] == "deactivate": k.send("Deactivate Okta", "POST", okta_url(k, email) + "/lifecycle/deactivate", auth=OKTA_AUTH)
    if actions["clearSessions"]: k.send("Clear Okta sessions", "DELETE", okta_url(k, data["okta"]["id"]) + "/sessions?oauthTokens=true", auth=OKTA_AUTH)
    if actions["suspendGoogle"]: k.send("Suspend Google", "PUT", google_url(email), auth=OAUTH, body={"suspended": True})
    if actions["signOutGoogle"]:
        k.send("Sign out Google", "POST", google_url(email) + "/signOut", auth=OAUTH)
        applications = k.fetch("Find Drive application", "GET", TRANSFER + "/applications", auth=OAUTH)["applications"]
        drive = next(a["id"] for a in applications if a["name"] == "Drive and Docs")
        k.send("Transfer Drive", "POST", TRANSFER + "/transfers", auth=OAUTH, body={
            "oldOwnerUserId": data["google"]["id"], "newOwnerUserId": out["successorId"],
            "applicationDataTransfers": [{"applicationId": drive, "applicationTransferParams": [{"key": "PRIVACY_LEVEL", "value": ["PRIVATE", "SHARED"]}]}]})
    if actions["removeGithub"]:
        org = k.setting("GITHUB_ORG", "example-org")
        k.send("Remove from GitHub", "DELETE", f"https://api.github.com/orgs/{org}/memberships/{quote(data['hr']['githubLogin'], safe='')}", auth="bearer:GITHUB_TOKEN")


def prove(k, data, out, log):
    """Trust what the systems say now, not the fact that the calls returned."""
    email = data["request"]["email"]
    okta = k.fetch("Check Okta after", "GET", okta_url(k, email), auth=OKTA_AUTH, soft=True)
    google = k.fetch("Check Google after", "GET", google_url(email), auth=OAUTH, soft=True)
    still = []
    if data["okta"]["id"] and okta.get("status") not in ("SUSPENDED", "DEPROVISIONED"): still.append(f"Okta still shows {okta.get('status') or 'an error'}")
    if data["google"]["exists"] and google.get("suspended") is not True: still.append("Google is not confirmed suspended")
    head = (f":rotating_light: Offboarding {email} is NOT complete: {'; '.join(still)}" if still
            else f":white_check_mark: Offboarding {email} verified. {len(out['manual'])} item(s) left to do by hand.")
    k.send("Open follow-up ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
        "summary": f"Offboarding follow-up: {email}", "description": "\n".join([head, *out["manual"]])}})
    k.slack("Report result", channel(k, "it"), head)
    log("Log result", "incomplete" if still else "completed")


if __name__ == "__main__":
    main(build_input, run, act)
