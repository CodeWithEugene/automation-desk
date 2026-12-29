"""Respond to a leaked secret: grade it, revoke or assign rotation, verify, escalate. See ../README.md."""
import re
import sys
import time
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

API = "https://api.github.com"
TEST_PATH = re.compile(r"(^|/)(tests?|fixtures?|examples?|testdata|docs)/", re.I)
DEADLINE = {"P1": 60, "P2": 240, "P3": 1440, "P4": 0}
CLAIM = ("INSERT INTO secret_incidents (alert_key, claimed_at) VALUES ($1, $2) ON CONFLICT (alert_key) DO UPDATE SET claimed_at = $2 "
         "WHERE secret_incidents.outcome IS NULL AND secret_incidents.claimed_at < $2::timestamptz - interval '15 minutes' RETURNING alert_key")
NOTIFIED = "UPDATE secret_incidents SET severity = $2, outcome = 'notified' WHERE alert_key = $1 RETURNING alert_key"
CONTAINED = "UPDATE secret_incidents SET severity = $2, outcome = 'contained' WHERE alert_key = $1 RETURNING alert_key"
ESCALATED = "UPDATE secret_incidents SET outcome = 'escalated' WHERE alert_key = $1 RETURNING alert_key"
GH = "bearer:GITHUB_TOKEN"


def security(k): return k.setting("SECURITY_CHANNEL", "#security")


def key_of(data): return f"{data['repo']}#{data['number']}:{data['action']}"


def alert_url(data): return f"{API}/repos/{data['repo']}/secret-scanning/alerts/{data['number']}"


# Collect

def build_input(k):
    body = k.event("Secret scanning webhook") or {}
    repo = str((body.get("repository") or {}).get("full_name") or "")
    number = (body.get("alert") or {}).get("number")
    action = str(body.get("action") or "")
    now = k.now()
    if not (action in ("created", "reopened", "publicly_leaked", "validated") and re.fullmatch(r"[A-Za-z0-9._-]+/[A-Za-z0-9._-]+", repo)
            and repo.split("/")[0] == k.setting("GITHUB_ORG", "example-org") and isinstance(number, int) and number > 0):
        k.stop("Not an alert this automation handles")
    ids = {"repo": repo, "number": number, "action": action}
    if not k.sql_write("Claim the alert", CLAIM, [key_of(ids), now]): k.stop("Another delivery is handling this alert")

    alert = k.fetch("Read the alert", "GET", alert_url(ids), query={"hide_secret": "true"}, auth=GH)
    locations = k.fetch("Read the locations", "GET", alert_url(ids) + "/locations", query={"per_page": "100"}, auth=GH)
    repository = k.fetch("Read the repository", "GET", f"{API}/repos/{repo}", auth=GH)
    playbooks = k.sheet_rows("Read playbooks", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Playbooks")
    shas = ((l.get("details") or {}).get("commit_sha") or "" for l in locations if l.get("type") == "commit")
    sha = next((s for s in shas if re.fullmatch(r"[0-9a-f]{40}", s)), None)
    commit = k.fetch("Read the commit", "GET", f"{API}/repos/{repo}/commits/{sha}", auth=GH) if sha else {}
    return {"now": now, **ids, "alert": {
        "secretType": alert["secret_type"], "validity": alert.get("validity") or "unknown", "publiclyLeaked": alert.get("publicly_leaked") is True,
        "bypassedBy": (alert.get("push_protection_bypassed_by") or {}).get("login"), "state": alert["state"], "createdAt": alert["created_at"], "url": alert["html_url"]},
        "visibility": repository["visibility"],
        "locations": [{"type": l["type"], "path": (l.get("details") or {}).get("path")} for l in locations if l.get("type")],
        "author": (commit.get("author") or {}).get("login"), "committedAt": ((commit.get("commit") or {}).get("author") or {}).get("date"),
        "playbooks": playbooks, "settings": {"securityChannel": security(k), "securityOwner": k.setting("SECURITY_OWNER", "security-team")}}


# Decide

def playbook_for(rows, kind):
    """The longest matching prefix wins. "*" is the fallback."""
    hits = [r for r in rows if r["secretType"] != "*" and kind.startswith(r["secretType"])]
    if hits: return max(hits, key=lambda r: len(r["secretType"]))
    return next((r for r in rows if r["secretType"] == "*"), None)


def stamp(text): return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


def run(data):
    alert, cfg, visibility = data["alert"], data["settings"], data["visibility"]
    book = playbook_for(data["playbooks"], alert["secretType"])
    critical = bool(book) and book.get("critical") == "yes"
    public = visibility == "public" or alert["publiclyLeaked"]
    test_only = bool(data["locations"]) and all(l["path"] and TEST_PATH.search(l["path"]) for l in data["locations"])
    since = data["committedAt"] or alert["createdAt"]
    hours = max(0, int((stamp(data["now"]) - stamp(since)) // 3600))
    reasons = [f"Validity reported by GitHub: {alert['validity']}", "Publicly exposed" if public else f"Repository is {visibility}"]
    if critical: reasons.append(f"{book['provider']} keys are marked critical")
    if alert["bypassedBy"]: reasons.append(f"Push protection was bypassed by {alert['bypassedBy']}")
    if not book: reasons.append("No playbook row matches this secret type")

    if alert["validity"] == "inactive": severity, route = "P4", "close"
    elif test_only and alert["validity"] != "active" and not public:
        severity, route = "P3", "review"
        reasons.append("Every location is a test, example or docs path")
    else:
        if alert["validity"] == "active": severity = "P1" if public or critical else "P2"
        elif public: severity = "P1" if critical else "P2"
        else: severity = "P2" if critical else "P3"
        route = "revoke" if book and book.get("revoker") == "github" else "rotate"

    book = book or {}
    owner = book.get("owner") or cfg["securityOwner"]
    steps = book.get("steps") or "Find who owns this credential, issue a new one, replace it everywhere, then disable the old one at the provider."
    who = f" by {data['author']}" if data["author"] else ""
    summary = f"{severity} leaked {alert['secretType']} in {data['repo']} (alert #{data['number']})"
    message = "\n".join([f"{summary}. Exposed for {hours} hour(s){who}.", *(f"- {r}" for r in reasons), f"Owner: {owner}", f"Do now: {steps}", alert["url"]])
    return {"severity": severity, "route": route, "deadlineMinutes": DEADLINE[severity], "owner": owner, "ownerChannel": book.get("channel") or cfg["securityChannel"],
            "exposureHours": hours, "reasons": reasons, "steps": steps, "summary": summary, "message": message}


# Act

def resolve(k, data):
    k.send("Resolve the alert", "PATCH", alert_url(data), auth=GH, body={
        "state": "resolved", "resolution": "revoked", "resolution_comment": "GitHub reports the credential inactive. Closed by the response workflow."})


def contained(k, data, out):
    k.sql_write("Record contained", CONTAINED, [key_of(data), out["severity"]])
    k.slack("Report containment", security(k), f":white_check_mark: Contained: {out['summary']}. Check the provider logs for use during the {out['exposureHours']} exposed hour(s).")


def revoke(k, data, out):
    if not k.approval("Ask to revoke", security(k), f"{out['summary']}\n\nRevoke it now? Whatever uses it stops working."): return
    secret = k.fetch("Fetch the secret value", "GET", alert_url(data), auth=GH)["secret"]
    # The revocation endpoint refuses authenticated calls, so no auth here.
    k.send("Revoke at GitHub", "POST", f"{API}/credentials/revoke", body={"credentials": [secret]})


def act(k, data, out):
    k.slack("Tell the owner", out["ownerChannel"], out["message"])
    if out["route"] == "close":
        resolve(k, data)
        return contained(k, data, out)
    if out["route"] == "revoke": revoke(k, data, out)
    k.send("Open incident", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": out["summary"], "description": out["message"]}})
    k.sql_write("Mark notified", NOTIFIED, [key_of(data), out["severity"]])
    if k.live: time.sleep(out["deadlineMinutes"] * 60)
    again = k.fetch("Check the alert again", "GET", alert_url(data) + "?hide_secret=true&recheck=1", auth=GH)
    if again.get("validity") == "inactive" or again.get("state") == "resolved":
        if again.get("state") == "open": resolve(k, data)
        return contained(k, data, out)
    k.slack("Escalate", security(k), f":rotating_light: Deadline passed: {out['summary']}. Not confirmed revoked after {out['deadlineMinutes']} minutes. Owner: {out['owner']}.")
    return k.sql_write("Record escalation", ESCALATED, [key_of(data)])


if __name__ == "__main__":
    main(build_input, run, act)
