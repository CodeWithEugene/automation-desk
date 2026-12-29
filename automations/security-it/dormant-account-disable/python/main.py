"""Warn, then disable, Entra ID accounts that have stopped signing in. See ../README.md."""
import sys
from datetime import datetime, timedelta
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

AUTH = "bearer:GRAPH_ACCESS_TOKEN"
GRAPH = "https://graph.microsoft.com/v1.0"
COLUMNS = ["userId", "userPrincipalName", "stage", "at"]
SELECT = "id,userPrincipalName,mail,accountEnabled,userType,onPremisesSyncEnabled,createdDateTime,signInActivity"


def parse(t): return datetime.fromisoformat(t.replace("Z", "+00:00"))


def days(start, end): return (parse(end) - parse(start)).days


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


def channel(k): return k.setting("SLACK_CHANNEL", "#it-security")


# Collect

def whole(k, step, path, query):
    page = k.fetch(step, "GET", GRAPH + path, query=query, auth=AUTH)
    if not isinstance(page.get("value"), list) or page.get("@odata.nextLink"):
        raise SystemExit(f"{step}: missing or incomplete, add paging before trusting it")
    return page["value"]


def account(u):
    seen = u.get("signInActivity") or {}
    return {"id": u["id"], "upn": u["userPrincipalName"], "mail": u.get("mail") or "", "enabled": u.get("accountEnabled") is True,
            "guest": u.get("userType") == "Guest", "synced": u.get("onPremisesSyncEnabled") is True, "created": u["createdDateTime"],
            "lastSuccess": seen.get("lastSuccessfulSignInDateTime") or "", "lastInteractive": seen.get("lastSignInDateTime") or "",
            "lastNonInteractive": seen.get("lastNonInteractiveSignInDateTime") or ""}


def build_input(k):
    now = k.now()
    names = {"memberDays": ("MEMBER_DAYS", 90), "guestDays": ("GUEST_DAYS", 60), "newAccountDays": ("NEW_ACCOUNT_DAYS", 30), "graceDays": ("GRACE_DAYS", 14),
             "deleteReviewDays": ("DELETE_REVIEW_DAYS", 90), "restoreGraceDays": ("RESTORE_GRACE_DAYS", 60), "maxDisablePct": ("MAX_DISABLE_PCT", 5),
             "maxDisableFloor": ("MAX_DISABLE_FLOOR", 5), "minSignInCoverage": ("MIN_SIGNIN_COVERAGE", 50), "servicePrefixes": ("SERVICE_PREFIXES", ["svc-", "sa-"])}
    cfg = {name: k.setting(env, default) for name, (env, default) in names.items()}
    users = whole(k, "List users", "/users", {"$select": SELECT, "$top": "500"})
    members = lambda step, env, default: [m["id"] for m in whole(k, step, f"/groups/{quote(k.setting(env, default), safe='')}/members", {"$select": "id", "$top": "999"})]
    exempt = members("List exempt members", "EXEMPT_GROUP_ID", "GROUP_ID_EXEMPT")
    privileged = members("List privileged members", "PRIVILEGED_GROUP_ID", "GROUP_ID_PRIVILEGED")
    history = [h for h in k.sheet_rows("Read history", sheet(k), "History") if h.get("userId")]
    exemptions = [e for e in k.sheet_rows("Read exemptions", sheet(k), "Exemptions") if e.get("userPrincipalName")]
    return {"now": now, "users": [account(u) for u in users], "exemptIds": exempt, "privilegedIds": privileged,
            "exemptions": [{n: e.get(n) for n in ("userPrincipalName", "until")} for e in exemptions],
            "log": [{n: h.get(n) for n in ("userId", "stage", "at")} for h in history], "settings": cfg}


# Decide

def last_seen(u):
    """A successful sign-in if Graph has one, else any recorded attempt, else the day the account was made."""
    attempts = sorted(t for t in (u["lastNonInteractive"], u["lastInteractive"]) if t)
    return u["lastSuccess"] or (attempts[-1] if attempts else u["created"])


def sort_accounts(data, latest, out, notes):
    now, cfg = data["now"], data["settings"]

    def record(u, stage): out["records"].append({"userId": u["id"], "userPrincipalName": u["upn"], "stage": stage, "at": now})

    for u in sorted(data["users"], key=lambda x: x["upn"]):
        last = latest.get(u["id"])
        stage, upn = last["stage"] if last else None, u["upn"]
        if not u["enabled"]:
            if stage == "disabled" and days(last["at"], now) >= cfg["deleteReviewDays"]:
                record(u, "flagged")
                notes.append(f"Review for deletion: {upn}, disabled {days(last['at'], now)} days ago.")
            continue
        if stage in ("disabled", "flagged"):
            record(u, "restored")
            notes.append(f"Re-enabled by someone: {upn}. Left alone for {cfg['restoreGraceDays']} days.")
            continue
        if stage == "restored" and days(last["at"], now) < cfg["restoreGraceDays"]: continue
        if (u["id"] in data["exemptIds"]
                or any(str(e["userPrincipalName"]).lower() == upn.lower() and e["until"] >= now[:10] for e in data["exemptions"])
                or any(upn.lower().startswith(p) for p in cfg["servicePrefixes"])):
            continue
        idle = days(last_seen(u), now)
        if idle < (cfg["guestDays"] if u["guest"] else cfg["memberDays"]):
            if stage == "warned": record(u, "active")
            continue
        if u["id"] in data["privilegedIds"]: notes.append(f"Privileged and idle {idle} days, not touched: {upn}.")
        elif u["synced"]: notes.append(f"Idle {idle} days but synced from on-premises, disable it there: {upn}.")
        elif stage != "warned":
            disable_on = (parse(now) + timedelta(days=cfg["graceDays"])).strftime("%Y-%m-%d")
            out["warn"].append({"id": u["id"], "userPrincipalName": upn, "mail": u["mail"] or upn, "idle": idle,
                                "text": f"The account {upn} has not been used for {idle} days. Sign in before {disable_on} to keep it. "
                                        "After that it is disabled, not deleted, and IT can turn it back on."})
        elif days(last["at"], now) >= cfg["graceDays"]: out["disable"].append({"id": u["id"], "userPrincipalName": upn, "idle": idle})


def run(data):
    now, cfg = data["now"], data["settings"]
    out = {"stop": "", "warn": [], "disable": [], "records": [], "report": "", "approvalText": "", "summary": ""}
    enabled = [u for u in data["users"] if u["enabled"]]
    settled = [u for u in enabled if days(u["created"], now) >= cfg["newAccountDays"]]
    covered = sum(bool(u["lastSuccess"] or u["lastInteractive"] or u["lastNonInteractive"]) for u in settled)
    # Missing sign-in data looks exactly like everybody being dormant.
    if not settled or covered * 100 < len(settled) * cfg["minSignInCoverage"]:
        stop = (f"Sign-in data covers {covered} of {len(settled)} accounts, under {cfg['minSignInCoverage']}%. Nothing was changed. "
                "Check the licence and the AuditLog.Read.All permission.")
        return {**out, "stop": stop, "summary": stop}

    latest = {h["userId"]: h for h in sorted(data["log"], key=lambda h: h["at"])}
    notes = []
    sort_accounts(data, latest, out, notes)

    # A large batch is more likely a data fault than a sudden wave of dormancy.
    count = len(out["disable"])
    if count > cfg["maxDisableFloor"] and count * 100 > len(enabled) * cfg["maxDisablePct"]:
        notes.append(f"Held: {count} of {len(enabled)} enabled accounts would be disabled, over {cfg['maxDisablePct']}%. None were. "
                     "Check the data, then raise the limit for one run if it is right.")
        out["disable"] = []
    if out["disable"]:
        head = f"Disable {len(out['disable'])} account(s) warned at least {cfg['graceDays']} days ago and still unused?"
        out["approvalText"] = "\n".join([head, *[f"- {d['userPrincipalName']} (idle {d['idle']} days)" for d in out["disable"]]])
    out["report"] = "\n".join(notes)
    out["summary"] = f"{len(enabled)} enabled account(s): {len(out['warn'])} to warn, {len(out['disable'])} to disable, {len(notes)} note(s)."
    return out


# Act

def warn(k, out, now):
    sender = quote(k.setting("SENDER_MAILBOX", "it-helpdesk@example.com"), safe="@")
    for i, w in enumerate(out["warn"]):
        manager = k.fetch("Look up their manager", "GET", f"{GRAPH}/users/{quote(w['id'], safe='')}/manager", query={"$select": "mail"}, auth=AUTH, item=i, soft=True)
        cc = [{"emailAddress": {"address": manager["mail"]}}] if manager.get("mail") else []
        k.send("Send the warning", "POST", f"{GRAPH}/users/{sender}/sendMail", auth=AUTH, body={"message": {
            "subject": "Your account will be disabled unless you sign in", "body": {"contentType": "Text", "content": w["text"]},
            "toRecipients": [{"emailAddress": {"address": w["mail"]}}], "ccRecipients": cc}, "saveToSentItems": True})
        k.sheet_append("Record warning", sheet(k), "History", COLUMNS, [{"userId": w["id"], "userPrincipalName": w["userPrincipalName"], "stage": "warned", "at": now}])


def disable(k, out, now):
    if not k.approval("Ask to disable", channel(k), out["approvalText"]):
        k.slack("Note the refusal", channel(k), "Disable request declined. The accounts stay enabled and will be asked about again next week.")
        return
    for d in out["disable"]:
        user = f"{GRAPH}/users/{quote(d['id'], safe='')}"
        k.send("Disable the account", "PATCH", user, {"accountEnabled": False}, auth=AUTH)
        k.send("End their sessions", "POST", f"{user}/revokeSignInSessions", auth=AUTH)
        k.sheet_append("Record disable", sheet(k), "History", COLUMNS, [{"userId": d["id"], "userPrincipalName": d["userPrincipalName"], "stage": "disabled", "at": now}])


def act(k, data, out):
    if out["stop"]:
        k.slack("Say why nothing happened", channel(k), out["stop"])
        return
    warn(k, out, data["now"])
    # State changes and the report do not wait for the approval.
    if out["records"]: k.sheet_append("Record state", sheet(k), "History", COLUMNS, out["records"])
    if out["report"]: k.slack("Report to IT", channel(k), out["summary"] + "\n" + out["report"])
    if out["disable"]: disable(k, out, data["now"])


if __name__ == "__main__":
    main(build_input, run, act)
