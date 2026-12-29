"""Cluster support tickets into known issues. See ../README.md."""
import re
import sys
from datetime import datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

STOP = set(("the and for that this with you your are was not but have has had from they them can cannot our out get got when what all any been just hello please "
            "thanks thank team help issue problem since today there their its will would could about after before into also still very some more").split())
AUTH = "basic:ZENDESK_USER:ZENDESK_API_TOKEN"
COLUMNS = ["kind", "ids", "size", "at"]
SETTINGS = {"windowHours": 6, "strongMatch": 0.5, "weakMatch": 0.3, "sameIssue": 0.4, "minRequesters": 4, "majorRequesters": 10, "surgePerHour": 5,
            "surgeQuietHours": 4, "askAgainHours": 24}


def ts(t): return datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp()


def zendesk(k): return k.setting("ZENDESK_URL", "https://example.zendesk.com")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def slim(t): return {"id": t["id"], "subject": t.get("subject") or "", "description": str(t.get("description") or "")[:2000]}


def build_input(k):
    cfg = {name: k.setting(re.sub(r"([A-Z])", r"_\1", name).upper(), value) for name, value in SETTINGS.items()}
    search = f"{zendesk(k)}/api/v2/search"
    problems = k.fetch("Read open problems", "GET", search, auth=AUTH, query={"query": "type:ticket ticket_type:problem status<solved"})
    now = k.now()
    since = (datetime.fromisoformat(now.replace("Z", "+00:00")) - timedelta(hours=cfg["windowHours"])).strftime("%Y-%m-%dT%H:%M:%SZ")
    recent = k.fetch("Read recent tickets", "GET", search, auth=AUTH, query={"query": f"type:ticket status<solved created>{since}", "sort_by": "created_at", "sort_order": "desc"})
    memory = k.sheet_rows("Read earlier questions", sheet(k), "Clusters")
    return {"now": now,
            "tickets": [{**slim(t), "requesterId": t["requester_id"], "createdAt": t["created_at"], "type": t.get("type"), "problemId": t.get("problem_id")} for t in recent["results"]],
            "problems": [slim(p) for p in problems["results"]],
            "memory": [{"kind": m["kind"], "ids": [int(i) for i in str(m["ids"]).split(" ")], "size": m["size"], "at": m["at"]} for m in memory if m.get("kind")],
            "settings": cfg}


# Decide

def tokens(t): return {w for w in re.split(r"[^a-z0-9]+", f"{t['subject']} {t['description']}".lower()) if len(w) >= 3 and w not in STOP}


def similarity(a, b):
    """Shared words as a share of the shorter text. Under 3 shared words is chance."""
    shared = len(a & b)
    return 0 if shared < 3 else shared / min(len(a), len(b))


def run(data):
    now, cfg, memory = data["now"], data["settings"], data["memory"]
    age = lambda t: (ts(now) - ts(t)) / 3600
    within = lambda kind, hours: [m for m in memory if m["kind"] == kind and age(m["at"]) < hours]
    ids_in = lambda rows: {i for m in rows for i in m["ids"]}
    loose = sorted((t for t in data["tickets"] if t["type"] not in ("problem", "incident") and not t["problemId"] and age(t["createdAt"]) <= cfg["windowHours"]),
                   key=lambda t: (t["createdAt"], t["id"]))
    known = [{"id": p["id"], "subject": p["subject"], "words": tokens(p)} for p in data["problems"]]

    strong, weak, unknown = [], [], []
    for t in loose:
        words = tokens(t)
        score, best = 0, None
        for p in known:
            s = similarity(words, p["words"])
            if s > score: score, best = s, p
        if best and score >= cfg["strongMatch"]: strong.append((t, best))
        elif best and score >= cfg["weakMatch"]: weak.append((t, best))
        else: unknown.append((t, words))

    asked = ids_in(within("link", cfg["askAgainHours"]))
    matched = lambda p: [t for t, m in strong if m["id"] == p["id"]]
    groups = [(p, [t for t in matched(p) if t["id"] not in asked]) for p in known]
    groups = sorted((g for g in groups if g[1]), key=lambda g: (-len(g[1]), g[0]["id"]))
    link = {"problemId": groups[0][0]["id"], "subject": groups[0][0]["subject"], "ids": [t["id"] for t in groups[0][1]]} if groups else None

    surged = ids_in(within("surge", cfg["surgeQuietHours"]))
    surges = []
    for p in known:
        fresh = [t for t in matched(p) if age(t["createdAt"]) <= 1]
        if len(fresh) >= cfg["surgePerHour"] and not any(t["id"] in surged for t in fresh):
            surges.append({"problemId": p["id"], "ids": [t["id"] for t in fresh], "text": f"{len(fresh)} new tickets in the last hour match known problem {p['id']} \"{p['subject']}\"."})

    suggested = ids_in(within("suggest", cfg["askAgainHours"]))
    maybe = [(t, p) for t, p in weak if t["id"] not in suggested]
    lines = "\n".join(f"- ticket {t['id']} \"{t['subject']}\" may belong to problem {p['id']}" for t, p in maybe)
    suggestions = {"ids": [t["id"] for t, _ in maybe], "text": f"Possible matches, check by hand:\n{lines}"} if maybe else None

    clusters = []  # (words of the first ticket, tickets), so a group cannot drift from one topic to another
    for t, words in unknown:
        home = next((c for c in clusters if similarity(words, c[0]) >= cfg["sameIssue"]), None)
        if home: home[1].append(t)
        else: clusters.append((words, [t]))
    declined = within("new", cfg["askAgainHours"])
    ready = []
    for _, members in clusters:
        people = len({t["requesterId"] for t in members})
        seen = any(any(t["id"] in m["ids"] for t in members) and len(members) < m["size"] * 1.5 for m in declined)
        if people >= cfg["minRequesters"] and not seen: ready.append((people, members))
    ready.sort(key=lambda c: (-c[0], c[1][0]["id"]))
    cluster = None
    if ready:
        people, members = ready[0]
        counts = {}
        for t in members:
            for w in tokens(t): counts[w] = counts.get(w, 0) + 1
        top = [w for w, _ in sorted(counts.items(), key=lambda x: (-x[1], x[0]))[:5]]
        examples = "\n".join(f"- {t['id']}: {t['subject']}" for t in members[:5])
        cluster = {"ids": [t["id"] for t in members], "size": len(members), "people": people, "major": people >= cfg["majorRequesters"],
                   "subject": f"{len(members)} reports: {members[0]['subject']}",
                   "body": f"{people} customers reported this since {members[0]['createdAt']}. Common words: {', '.join(top)}.\n{examples}"}
    return {"link": link, "surges": surges, "suggestions": suggestions, "cluster": cluster,
            "counts": {"looked": len(loose), "strong": len(strong), "weak": len(weak), "unknown": len(unknown)}}


# Act

def remember(k, step, kind, ids, at):
    k.sheet_append(step, sheet(k), "Clusters", COLUMNS, [{"kind": kind, "ids": " ".join(map(str, ids)), "size": len(ids), "at": at}])


def bulk(k, step, ids, problem):
    url = f"{zendesk(k)}/api/v2/tickets/update_many?ids={','.join(map(str, ids))}"
    return k.send(step, "PUT", url, {"ticket": {"type": "incident", "problem_id": problem, "additional_tags": ["known-issue"]}}, auth=AUTH)


def act(k, data, out):
    support, leads, oncall = k.setting("SUPPORT_CHANNEL", "#support"), k.setting("LEAD_CHANNEL", "#support-leads"), k.setting("ONCALL_CHANNEL", "#on-call")
    link, cluster, at = out["link"], out["cluster"], data["now"]
    for s in out["surges"]:
        k.slack("Page the on-call channel", oncall, f":rotating_light: {s['text']}")
        remember(k, "Remember surge", "surge", s["ids"], at)
    if out["suggestions"]:
        k.slack("List doubtful matches", support, out["suggestions"]["text"])
        remember(k, "Remember suggestions", "suggest", out["suggestions"]["ids"], at)
    if cluster and cluster["major"]: k.slack("Warn on-call now", oncall, f":rotating_light: Possible outage: {cluster['subject']}")
    # A live run stops at a question it has no answer for, so questions come after the alerts and are recorded once answered.
    if link:
        ok = k.approval("Ask to link them", leads, f"Link {len(link['ids'])} ticket(s) to problem {link['problemId']} \"{link['subject']}\"? "
                        f"Tickets: {', '.join(map(str, link['ids']))}. Solving the problem later solves them too.")
        remember(k, "Remember link question", "link", link["ids"], at)
        if ok:
            job = bulk(k, "Link to the problem", link["ids"], link["problemId"])["job_status"]["id"]
            status = k.fetch("Confirm the link job", "GET", f"{zendesk(k)}/api/v2/job_statuses/{job}", auth=AUTH)["job_status"]["status"]
            k.slack("Report the link", support, f"Linking {len(link['ids'])} ticket(s) to problem {link['problemId']}: job {status}.")
    if cluster:
        ok = k.approval("Ask to open a problem", leads, f"{cluster['subject']}\n{cluster['body']}\n\nOpen a problem ticket and link these?")
        remember(k, "Remember cluster question", "new", cluster["ids"], at)
        if not ok:
            k.slack("Note the refusal", leads, f"Not opened: {cluster['subject']}. This group is asked about again only if it grows by half.")
            return
        ticket = k.send("Create problem ticket", "POST", f"{zendesk(k)}/api/v2/tickets", {"ticket": {"subject": cluster["subject"], "type": "problem",
                        "priority": "urgent" if cluster["major"] else "high", "tags": ["known-issue"], "comment": {"public": False, "body": cluster["body"]}}}, auth=AUTH)["ticket"]["id"]
        bulk(k, "Link the cluster", cluster["ids"], ticket)
        k.slack("Tell the support team", support, f"Known issue opened as problem {ticket}: {cluster['subject']}. Link new reports to it.")


if __name__ == "__main__":
    main(build_input, run, act)
