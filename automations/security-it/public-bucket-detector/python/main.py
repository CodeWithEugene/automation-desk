"""Public Cloud Storage bucket detector. See ../README.md."""
import json
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

API = "https://storage.googleapis.com/storage/v1/b"
AUTH = "bearer:GOOGLE_ACCESS_TOKEN"
OPEN = ("SELECT coalesce(json_agg(json_build_object('bucket', bucket, 'severity', severity, 'lastAlerted', "
        "to_char(last_alerted AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'))), '[]'::json) AS open FROM bucket_findings")
SAVE = ('INSERT INTO bucket_findings (bucket, severity, first_seen, last_alerted) SELECT bucket, severity, $2::timestamptz, "lastAlerted"::timestamptz '
        'FROM jsonb_to_recordset($1::jsonb) AS x(bucket text, severity text, "lastAlerted" text) ON CONFLICT (bucket) DO UPDATE SET severity = excluded.severity, last_alerted = excluded.last_alerted RETURNING bucket')
FORGET = "DELETE FROM bucket_findings WHERE bucket IN (SELECT jsonb_array_elements_text($1::jsonb)) RETURNING bucket"
PUBLIC = ("allUsers", "allAuthenticatedUsers")
WRITE_ROLES = tuple("roles/storage." + r for r in ("admin", "objectAdmin", "objectCreator", "objectUser", "legacyBucketWriter", "legacyBucketOwner", "legacyObjectOwner"))
EXTENSIONS = (".sql", ".bak", ".dump", ".env", ".pem", ".key", ".p12", ".pfx", ".tfstate")
WORDS = ("backup", "credential", "secret", "passport", "payroll")
RANK = {"medium": 1, "high": 2, "critical": 3}


# Collect

def acl(entries): return [{"entity": a["entity"], "role": a["role"]} for a in entries or []]


def build_input(k):
    projects = k.setting("PROJECTS", ["example-prod", "example-data"])
    exceptions = k.sheet_rows("Read exceptions", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Exceptions")
    opened = k.sql_rows("Read open findings", OPEN)
    now = k.now()
    buckets, failed = [], []
    for i, project in enumerate(projects):
        page = k.fetch("List buckets", "GET", API, query={"project": project, "projection": "full", "maxResults": "1000"}, auth=AUTH, item=i, soft=True)
        if "error" in page: failed.append(project)
        for b in page.get("items") or []:
            cfg = b.get("iamConfiguration") or {}
            buckets.append({"name": b["name"], "project": project, "owner": (b.get("labels") or {}).get("owner", ""), "pap": cfg.get("publicAccessPrevention", "inherited"),
                            "uniform": (cfg.get("uniformBucketLevelAccess") or {}).get("enabled") is True, "website": bool(b.get("website")), "acl": acl(b.get("acl")), "defaultAcl": acl(b.get("defaultObjectAcl"))})
    if not buckets: k.stop("No buckets listed")
    for i, b in enumerate(buckets):
        iam = k.fetch("Read IAM policy", "GET", f"{API}/{b['name']}/iam", auth=AUTH, item=i, soft=True)
        names = k.fetch("Sample object names", "GET", f"{API}/{b['name']}/o?maxResults=200&fields=items(name)", auth=AUTH, item=i, soft=True)
        anon = k.fetch("Try it anonymously", "GET", f"{API}/{b['name']}/o?maxResults=1&fields=items(name)", item=i, soft=True)
        b["iam"] = None if "error" in iam else [{"role": x["role"], "members": x.get("members") or []} for x in iam.get("bindings") or []]
        b["objects"] = None if "error" in names else [o["name"] for o in names.get("items") or []]
        b["anonymous"] = "error" not in anon
    return {"now": now, "failedProjects": failed, "buckets": buckets,
            "exceptions": [{f: str(e.get(f) or "") for f in ("bucket", "expires", "reason")} for e in exceptions if e.get("bucket")],
            "open": (opened[0]["open"] or []) if opened else []}


# Decide

def sensitive(name):
    n = name.lower()
    n = n.removesuffix(".gz") if n.endswith(".gz") else n.removesuffix(".zip")
    return n.endswith(EXTENSIONS) or any(w in n for w in WORDS)


def grants(bucket):
    """Who outside the organisation can do what. IAM always counts; ACLs only without uniform access."""
    out = [{"who": m, "via": b["role"], "write": b["role"] in WRITE_ROLES} for b in bucket["iam"] for m in b["members"] if m in PUBLIC]
    if not bucket["uniform"]:
        out += [{"who": a["entity"], "via": f"bucket ACL {a['role']}", "write": a["role"] != "READER"} for a in bucket["acl"] if a["entity"] in PUBLIC]
        out += [{"who": a["entity"], "via": f"default object ACL {a['role']}", "write": False} for a in bucket["defaultAcl"] if a["entity"] in PUBLIC]
    return out


def seconds(value): return datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp()


def describe(b, title, found, files, severity, exception):
    lines = [title, "Grants: " + "; ".join(f"{g['who']} via {g['via']}" for g in found),
             f"Sensitive names: {', '.join(files[:5])}" if files else "No sensitive names in the first 200 objects",
             "Object names could not be read" if b["objects"] is None else "",
             "Confirmed: listing works without a credential" if b["anonymous"] else "Anonymous listing was refused; single objects may still be readable",
             "The bucket is set up as a website" if b["website"] else "",
             f"The exception expired on {exception['expires']}: {exception['reason']}" if severity == "medium" else ""]
    return "\n".join(x for x in lines if x)


def run(data):
    now, buckets, failed = data["now"], data["buckets"], data["failedProjects"]
    actions, state, closed, unread = [], [], [], []
    allowed = latent = quiet = 0

    def resolve(name, title):
        closed.append(name)
        actions.append({"action": "resolved", "bucket": name, "title": title, "detail": "", "question": ""})

    for b in buckets:
        name = b["name"]
        if b["iam"] is None:
            unread.append(name)
            continue
        found = grants(b)
        before = next((o for o in data["open"] if o["bucket"] == name), None)
        exception = next((e for e in data["exceptions"] if e["bucket"] == name), None)
        exposed = bool(found) and b["pap"] != "enforced"
        if found and not exposed: latent += 1
        files = [o for o in b["objects"] or [] if sensitive(o)]
        severity = None
        if exposed:
            if any(g["write"] for g in found) or files: severity = "critical"
            elif exception and exception["expires"] >= now[:10]: allowed += 1
            else: severity = "medium" if exception else "high"
        if not severity:
            if before: resolve(name, f"{name} is no longer an open finding")
            continue
        worse = not before or RANK[severity] > RANK[before["severity"]]
        due = worse or seconds(now) - seconds(before["lastAlerted"]) >= 86400
        state.append({"bucket": name, "severity": severity, "lastAlerted": now if due else before["lastAlerted"]})
        if not due:
            quiet += 1
            continue
        title = f"{severity.upper()}: gs://{name} is public ({b['project']}, owner {b['owner'] or 'unlabelled'})"
        detail = describe(b, title, found, files, severity, exception)
        action = "lock" if severity == "critical" else "ticket" if worse else "remind"
        actions.append({"action": action, "bucket": name, "title": title, "detail": detail,
                        "question": f"{detail}\n\nEnforce public access prevention on this bucket now?" if action == "lock" else ""})
    if not failed:
        names = {b["name"] for b in buckets}
        for o in data["open"]:
            if o["bucket"] not in names: resolve(o["bucket"], f"{o['bucket']} no longer exists; finding closed")
    count = lambda a: sum(x["action"] == a for x in actions)
    lines = []
    if actions or unread or failed:
        lines = [f"Bucket check of {len(buckets)}: {count('lock')} critical, {count('ticket')} new, {count('remind')} reminders, {count('resolved')} closed, "
                 f"{allowed} allowed by exception, {latent} blocked by prevention, {quiet} already reported."]
    if unread: lines.append(f":warning: IAM policy unreadable, not judged: {', '.join(unread)}")
    if failed: lines.append(f":warning: Projects not listed: {', '.join(failed)}")
    return {"actions": actions, "state": state, "closed": closed, "summary": "\n".join(lines)}


# Act

def act(k, data, out):
    channel = k.setting("CHANNEL", "#cloud-security")
    compact = lambda v: json.dumps(v, separators=(",", ":"), ensure_ascii=False)
    if out["summary"]: k.slack("Post summary", channel, out["summary"])
    for a in out["actions"]:
        bucket = a["bucket"]
        if a["action"] == "lock":
            if k.approval("Ask to block public access", channel, a["question"]):
                done = k.send("Enforce public access prevention", "PATCH", f"{API}/{bucket}", {"iamConfiguration": {"publicAccessPrevention": "enforced"}}, auth=AUTH)
                ok = (done.get("iamConfiguration") or {}).get("publicAccessPrevention") == "enforced"
                k.slack("Confirm blocked", channel, f"Public access is now prevented on {bucket}. Review who downloaded from it." if ok else f":warning: {bucket} did not report enforced. Check it by hand.")
            else:
                k.slack("Warn still exposed", channel, f":rotating_light: {bucket} is still public. Nobody approved the block.")
        elif a["action"] == "ticket":
            k.send("Open exposure ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
                "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": a["title"], "description": a["detail"]}})
            k.slack("Tell channel about ticket", channel, f"Ticket opened: {a['title']}")
        elif a["action"] == "remind": k.slack("Remind owner", channel, f"Still open: {a['title']}")
        else: k.slack("Report closed finding", channel, a["title"])
    k.sql_write("Save open findings", SAVE, [compact(out["state"]), data["now"]])
    k.sql_write("Forget closed findings", FORGET, [compact(out["closed"])])


if __name__ == "__main__":
    main(build_input, run, act)
