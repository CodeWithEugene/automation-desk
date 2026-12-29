"""Idle cloud resource finder for one Google Cloud project. See ../README.md."""
import math
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

COLUMNS = ["resource", "kind", "name", "status", "monthlyUsd", "at"]
COMPUTE = "https://compute.googleapis.com/compute/v1/projects/"
AUTH = "bearer:GOOGLE_ACCESS_TOKEN"
DEFAULTS = {"minIdleDays": 15, "graceDays": 7, "stoppedDays": 30, "declineDays": 90, "cpuPeakPct": 5, "cpuMinDays": 14, "maxPerRun": 20}


def project_id(k): return k.setting("PROJECT_ID", "YOUR_PROJECT_ID")
def sheet_id(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def last(url): return url.split("/")[-1]
def stamp(at): return datetime.fromisoformat(at.replace("Z", "+00:00")).timestamp()


# Collect

def scoped(reply, field):
    return [r for scope in reply.get("items", {}).values() for r in scope.get(field, [])]


def build_input(k):
    project, sheet, now = project_id(k), sheet_id(k), k.now()
    lists = {}
    for field, step in (("disks", "List disks"), ("addresses", "List addresses"), ("instances", "List instances")):
        lists[field] = k.fetch(step, "GET", f"{COMPUTE}{project}/aggregated/{field}", query={"returnPartialSuccess": "true"}, auth=AUTH)
    zone = k.setting("DNS_ZONE", "YOUR_DNS_ZONE")
    records = k.fetch("List DNS records", "GET", f"https://dns.googleapis.com/dns/v1/projects/{project}/managedZones/{zone}/rrsets", auth=AUTH, soft=True)
    start = datetime.fromtimestamp(stamp(now) - 15 * 86400, tz=timezone.utc).strftime("%Y-%m-%dT00:00:00Z")
    cpu = k.fetch("Read CPU peaks", "GET", f"https://monitoring.googleapis.com/v3/projects/{project}/timeSeries", auth=AUTH, query={
        "filter": 'metric.type="compute.googleapis.com/instance/cpu/utilization"', "interval.startTime": start, "interval.endTime": f"{now[:10]}T00:00:00Z",
        "aggregation.alignmentPeriod": "86400s", "aggregation.perSeriesAligner": "ALIGN_MAX"})
    prices = k.sheet_rows("Read price list", sheet, "Prices")
    ledger = k.sheet_rows("Read ledger", sheet, "Ledger")

    disks = [{"key": f"disk/{last(d['zone'])}/{d['name']}", "id": d["id"], "name": d["name"], "zone": last(d["zone"]), "sizeGb": int(d["sizeGb"]), "type": last(d["type"]),
              "status": d["status"], "users": len(d.get("users", [])), "createdAt": d["creationTimestamp"], "lastDetachAt": d.get("lastDetachTimestamp"),
              "description": d.get("description", ""), "labels": d.get("labels", {})} for d in scoped(lists["disks"], "disks")]
    addresses = []
    for a in scoped(lists["addresses"], "addresses"):
        region = last(a["region"]) if a.get("region") else "global"
        addresses.append({"key": f"address/{region}/{a['name']}", "id": a["id"], "name": a["name"], "region": region, "address": a["address"], "status": a["status"],
                          "addressType": a.get("addressType", "EXTERNAL"), "users": len(a.get("users", [])), "createdAt": a["creationTimestamp"], "labels": a.get("labels", {})})
    peaks = {s["resource"]["labels"]["instance_id"]: [p["value"]["doubleValue"] for p in s["points"]] for s in cpu.get("timeSeries", [])}
    vms = [{"key": f"vm/{last(v['zone'])}/{v['name']}", "id": v["id"], "name": v["name"], "zone": last(v["zone"]), "status": v["status"], "createdAt": v["creationTimestamp"],
            "lastStopAt": v.get("lastStopTimestamp"), "labels": v.get("labels", {}),
            "diskKeys": [f"disk/{last(v['zone'])}/{last(d['source'])}" for d in v.get("disks", []) if d.get("source")],
            "cpuPeaks": peaks.get(v["id"], [])} for v in scoped(lists["instances"], "instances")]

    incomplete = []
    for label, reply in (("disks", lists["disks"]), ("addresses", lists["addresses"]), ("instances", lists["instances"]), ("CPU", cpu)):
        if reply.get("unreachables"): incomplete.append(f"{label}: {len(reply['unreachables'])} location(s) unreachable")
        if reply.get("nextPageToken"): incomplete.append(f"{label}: more pages were not read")
    return {"now": now, "project": project, "disks": disks, "addresses": addresses, "vms": vms,
            "dns": [{"ip": ip, "name": r["name"]} for r in records.get("rrsets", []) if r["type"] in ("A", "AAAA") for ip in r.get("rrdatas", [])],
            "dnsKnown": "rrsets" in records and not records.get("nextPageToken"),
            "prices": {r["key"]: float(r["monthlyUsd"]) for r in prices if r.get("key") and r.get("monthlyUsd") not in (None, "")},
            "ledger": [{"resource": r["resource"], "status": r["status"], "at": r["at"]} for r in ledger if r.get("resource")],
            "incomplete": incomplete, "settings": {key: k.setting(re.sub(r"([A-Z])", r"_\1", key).upper(), value) for key, value in DEFAULTS.items()}}


# Decide

def money(n): return "cost not estimated" if n is None else f"USD {num(n)}/month"
def line(f): return f"- {f['kind']} {f['name']} ({f['place']}): {f['why']}, {money(f['monthlyUsd'])}, owner: {f['owner']}"


class Judge:
    def __init__(self, data):
        self.data, self.cfg, self.now = data, data["settings"], data["now"]
        self.findings, self.ready, self.waiting = [], [], 0

    def days(self, at): return math.floor((stamp(self.now) - stamp(at)) / 86400)

    def rows(self, key, status, since):
        return [r for r in self.data["ledger"] if r["resource"] == key and r["status"] == status and stamp(r["at"]) >= stamp(since)]

    def kept(self, r): return str(r["labels"].get("keep-until", "")) >= self.now[:10]

    def disk_cost(self, d):
        prices = self.data["prices"]
        return rnd(prices[d["type"]] * d["sizeGb"], 2) if d["type"] in prices else None

    def add(self, kind, r, place, why, cost):
        self.findings.append({"kind": kind, "key": r["key"], "name": r["name"], "place": place, "why": why, "monthlyUsd": cost, "owner": r["labels"].get("owner", "no owner label")})

    def judge(self, kind, r, place, since, why, cost, blocker):
        """Report first, offer removal only after the grace period. A blocker means never remove it here."""
        seen = self.rows(r["key"], "noticed", since)
        if blocker:
            if not seen: self.add(kind, r, place, f"{why}; {blocker}", cost)
            return
        if any(self.days(x["at"]) < self.cfg["declineDays"] for x in self.rows(r["key"], "declined", since)): return
        if not seen: self.add(kind, r, place, why, cost)
        elif self.days(min(x["at"] for x in seen)) >= self.cfg["graceDays"]:
            self.ready.append({"kind": kind, "key": r["key"], "id": r["id"], "name": r["name"], "place": place, "why": why, "monthlyUsd": cost,
                               "owner": r["labels"].get("owner", "no owner label"), "since": since,
                               "snapshot": f"idle-{r['id']}-{since[:10].replace('-', '')}" if kind == "disk" else None})
        else: self.waiting += 1

    def disks(self):
        for d in self.data["disks"]:
            since = d["lastDetachAt"] or d["createdAt"]
            if d["status"] != "READY" or d["users"] > 0 or self.kept(d) or self.days(since) < self.cfg["minIdleDays"]: continue
            managed = d["name"].startswith(("pvc-", "gke-")) or "kubernetes.io" in d["description"]
            self.judge("disk", d, d["zone"], since, f"unattached for {self.days(since)} days", self.disk_cost(d),
                       "made by Kubernetes, so the cluster owner must remove it" if managed else None)

    def addresses(self):
        for a in self.data["addresses"]:
            if a["status"] != "RESERVED" or a["addressType"] != "EXTERNAL" or a["users"] > 0 or self.kept(a) or self.days(a["createdAt"]) < self.cfg["minIdleDays"]: continue
            names = [r["name"] for r in self.data["dns"] if r["ip"] == a["address"]]
            blocker = f"DNS name {', '.join(names)} still points to it" if names else None if self.data["dnsKnown"] else "DNS could not be checked"
            self.judge("address", a, a["region"], a["createdAt"], f"reserved and unused, created {self.days(a['createdAt'])} days ago", self.data["prices"].get("address"), blocker)

    def vms(self):
        by_key = {d["key"]: d for d in self.data["disks"]}
        for v in self.data["vms"]:
            if self.kept(v) or any(self.days(x["at"]) < self.cfg["declineDays"] for x in self.rows(v["key"], "noticed", v["createdAt"])): continue
            peaks = v["cpuPeaks"]
            if v["status"] == "TERMINATED" and v["lastStopAt"] and self.days(v["lastStopAt"]) >= self.cfg["stoppedDays"]:
                costs = [self.disk_cost(by_key[key]) if key in by_key else None for key in v["diskKeys"]]
                self.add("vm", v, v["zone"], f"stopped for {self.days(v['lastStopAt'])} days; its disks still bill", rnd(sum(costs), 2) if costs and None not in costs else None)
            elif v["status"] == "RUNNING" and len(peaks) >= self.cfg["cpuMinDays"] and all(p * 100 < self.cfg["cpuPeakPct"] for p in peaks):
                self.add("vm", v, v["zone"], f"CPU peak {num(rnd(max(peaks) * 100, 1))}% over {len(peaks)} days", None)


def run(data):
    j = Judge(data)
    j.disks()
    j.addresses()
    j.vms()
    partial = bool(data["incomplete"])
    if partial: j.waiting += len(j.ready)
    ready = sorted(j.ready, key=lambda r: (-(-1 if r["monthlyUsd"] is None else r["monthlyUsd"]), r["key"]))
    remove = [] if partial else ready[:data["settings"]["maxPerRun"]]
    total = rnd(sum(f["monthlyUsd"] or 0 for f in j.findings), 2)
    message = [f"Idle resources in {data['project']}: {len(j.findings)} new, {len(remove)} ready to remove, {j.waiting} waiting. Known cost of the new ones: USD {num(total)}/month.",
               *map(line, j.findings)]
    if partial: message.append(f"Scan incomplete, so nothing will be removed: {'; '.join(data['incomplete'])}.")
    vms = [f for f in j.findings if f["kind"] == "vm"]
    return {"status": "partial" if partial else "ok", "report": bool(j.findings) or partial, "findings": j.findings, "remove": remove, "vms": vms,
            "waiting": j.waiting, "deferred": 0 if partial else len(ready) - len(remove), "message": "\n".join(message),
            "newRows": [{"resource": f["key"], "kind": f["kind"], "name": f["name"], "status": "noticed", "monthlyUsd": f["monthlyUsd"], "at": data["now"]} for f in j.findings],
            "vmText": "\n".join(map(line, vms)),
            "approvalText": "\n".join(["Remove these idle resources? Each disk is snapshotted first. A released IP address may not be available again.", *map(line, remove)])}


# Act

def row(r, status, at): return {"resource": r["key"], "kind": r["kind"], "name": r["name"], "status": status, "monthlyUsd": r["monthlyUsd"], "at": at}


def remove_disks(k, data, disks, channel):
    base, sheet = f"{COMPUTE}{data['project']}", sheet_id(k)
    free = []
    for i, d in enumerate(disks):
        now = k.fetch("Recheck disks", "GET", f"{base}/zones/{d['place']}/disks/{d['name']}", auth=AUTH, item=i, soft=True)
        if not now.get("users") and now.get("status") == "READY" and (now.get("lastDetachTimestamp") or now.get("creationTimestamp")) == d["since"]: free.append(d)
    for d in free:
        try:
            k.send("Snapshot disks", "POST", f"{base}/zones/{d['place']}/disks/{d['name']}/createSnapshot", {"name": d["snapshot"], "labels": {"created-by": "idle-finder"}}, auth=AUTH)
        except RuntimeError as e:  # it may exist from an earlier run; the read below decides
            print(f"Snapshot disks: {e}", file=sys.stderr)
    verified = []
    for i, d in enumerate(free):
        s = k.fetch("Read snapshots", "GET", f"{base}/global/snapshots/{d['snapshot']}", auth=AUTH, item=i, soft=True)
        verified.append((d, s.get("status") == "READY" and str(s.get("sourceDisk", "")).endswith(f"/zones/{d['place']}/disks/{d['name']}")))
    for d, ready in verified:
        if not ready:
            k.slack("Report kept disk", channel, f"Kept disk {d['name']} ({d['place']}): snapshot {d['snapshot']} is not ready, so nothing was deleted. The next run tries again.")
    for d, ready in verified:
        if not ready: continue
        k.send("Delete disk", "DELETE", f"{base}/zones/{d['place']}/disks/{d['name']}", auth=AUTH)
        k.sheet_append("Record removed disks", sheet, "Ledger", COLUMNS, [row(d, "removed", data["now"])])
        k.slack("Announce removal", channel, f"Deleted disk {d['name']} ({d['place']}). To restore it, create a disk from snapshot {d['snapshot']}.")


def release_addresses(k, data, addresses):
    base, free = f"{COMPUTE}{data['project']}", []
    for i, a in enumerate(addresses):
        now = k.fetch("Recheck addresses", "GET", f"{base}/regions/{a['place']}/addresses/{a['name']}", auth=AUTH, item=i, soft=True)
        if now.get("status") == "RESERVED" and not now.get("users"): free.append(a)
    for a in free:
        k.send("Release address", "DELETE", f"{base}/regions/{a['place']}/addresses/{a['name']}", auth=AUTH)
        k.sheet_append("Record released addresses", sheet_id(k), "Ledger", COLUMNS, [row(a, "removed", data["now"])])


def act(k, data, out):
    channel = k.setting("SLACK_CHANNEL", "#cloud-hygiene")
    if out["report"]:
        k.slack("Post findings", channel, out["message"])
        k.sheet_append("Record findings", sheet_id(k), "Ledger", COLUMNS, out["newRows"])
        if out["vms"]:
            k.send("Open rightsizing ticket", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
                "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
                "summary": f"Review idle VMs in {data['project']}", "description": out["vmText"]}})
    if not out["remove"]: return
    if not k.approval("Ask for approval", channel, out["approvalText"]):
        k.sheet_append("Record declined", sheet_id(k), "Ledger", COLUMNS, [row(r, "declined", data["now"]) for r in out["remove"]])
        return
    remove_disks(k, data, [r for r in out["remove"] if r["kind"] == "disk"], channel)
    release_addresses(k, data, [r for r in out["remove"] if r["kind"] == "address"])


if __name__ == "__main__":
    main(build_input, run, act)
