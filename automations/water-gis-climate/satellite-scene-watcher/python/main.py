"""New low-cloud Sentinel-2 scenes for small areas. See ../README.md."""
import math
import re
import sys
from datetime import datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

STAC = "https://planetarycomputer.microsoft.com/api/stac/v1"
STATISTICS = "https://planetarycomputer.microsoft.com/api/data/v1/item/statistics"
LOG_COLUMNS = ["loggedAt", "area", "pass", "sensedAt", "tiles", "status", "cloudPct", "coveragePct", "note"]
ITEM_ID = re.compile(r"(S2\w)_MSIL2A_(\d{8}T\d{6})_R\d{3}_T(\w{5})_(\d{8}T\d{6})", re.ASCII)
CLOUD = {3, 8, 9, 10}  # cloud shadow, medium cloud, high cloud, cirrus
UNSEEN = {0, 1}  # no data, defective
RELEASED = ("ready", "approved")


def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")
def default_channel(k): return k.setting("SLACK_CHANNEL", "#imagery")
def moment(text): return datetime.fromisoformat(text.replace("Z", "+00:00"))
def days_between(a, b): return (moment(a) - moment(b)).total_seconds() / 86400


# Collect

def check_area(a, seen):
    number = lambda v: isinstance(v, (int, float)) and not isinstance(v, bool)
    missing = [f for f in ("west", "south", "east", "north", "maxCloudPct", "minCoveragePct", "maxGapDays") if not number(a[f])]
    if missing: return f"{', '.join(missing)} must be a number"
    if not (a["west"] < a["east"] and a["south"] < a["north"] and a["east"] - a["west"] <= 1 and a["north"] - a["south"] <= 1):
        return "the box must run west to east and south to north, at most 1 degree wide and high"
    if not re.fullmatch(r"\d{4}-\d\d-\d\d", str(a["watchFrom"]), re.ASCII): return "watchFrom must be a date like 2026-09-01"
    return "the id is used twice" if a["id"] in seen else None


def new_tiles(area, found, last):
    """Tiles of every pass that is new or changed, plus what was logged before."""
    passes = {}
    for f in found["features"]:
        m = ITEM_ID.fullmatch(f["id"])
        if not m: continue
        craft, start, tile, made = m.groups()
        kept = passes.setdefault(f"{craft}_{start}", {})
        # The same tile appears again after reprocessing. Keep the version that was made last.
        if tile not in kept or kept[tile][0] < made:
            kept[tile] = (made, {"areaId": area["id"], "passId": f"{craft}_{start}", "itemId": f["id"], "sensedAt": f["properties"]["datetime"][:19] + "Z", "sceneCloudPct": f["properties"]["eo:cloud_cover"]})
    tiles, history = [], []
    for name, kept in passes.items():
        own = sorted((t for _, t in kept.values()), key=lambda t: t["itemId"])
        before = last.get((area["id"], name))
        if before and before["tiles"] == " ".join(t["itemId"] for t in own): continue
        tiles += own
        if before: history.append({"areaId": area["id"], "passId": name, "tiles": before["tiles"], "status": before["status"]})
    return tiles, history


def build_input(k):
    table, log = k.sheet_rows("Read watch areas", sheet(k), "Areas"), k.sheet_rows("Read pass log", sheet(k), "Passes")
    now, areas, problems = k.now(), [], []
    start = (moment(now) - timedelta(days=k.setting("LOOKBACK_DAYS", 12))).date().isoformat()
    for a in table:
        problem = check_area(a, {x["id"] for x in areas})
        if problem: problems.append({"id": str(a["id"]), "problem": problem}); continue
        areas.append({**{f: a[f] for f in ("id", "name", "west", "south", "east", "north", "maxCloudPct", "minCoveragePct", "maxGapDays", "watchFrom")}, "channel": a["channel"] or default_channel(k)})
    if not areas:
        why = "; ".join(f"{p['id']}: {p['problem']}" for p in problems) or "The Areas tab is empty."
        k.slack("Report empty area table", default_channel(k), f":warning: No satellite scenes are being watched. {why}")
        k.stop("No valid area")

    last = {(r["area"], r["pass"]): r for r in log if r["pass"]}  # the newest row wins
    tiles, history = [], []
    for i, a in enumerate(areas):
        found = k.fetch("Search scenes", "POST", f"{STAC}/search", item=i, body={
            "collections": ["sentinel-2-l2a"], "bbox": [a["west"], a["south"], a["east"], a["north"]], "datetime": f"{start}T00:00:00Z/{now[:19]}Z", "limit": 100, "sortby": [{"field": "datetime", "direction": "desc"}]})
        if any(l["rel"] == "next" for l in found.get("links", [])): problems.append({"id": a["id"], "problem": "the search found more than 100 tiles, so older ones were left out"})
        t, h = new_tiles(a, found, last)
        tiles += t; history += h
    by_id = {a["id"]: a for a in areas}
    for i, t in enumerate(tiles):
        a = by_id[t["areaId"]]
        ring = [[a["west"], a["south"]], [a["east"], a["south"]], [a["east"], a["north"]], [a["west"], a["north"]], [a["west"], a["south"]]]
        c = k.fetch("Count pixel classes", "POST", STATISTICS, item=i, query={"collection": "sentinel-2-l2a", "item": t["itemId"], "assets": "SCL", "asset_as_band": "true", "categorical": "true", "max_size": "1024"},
                    body={"type": "Feature", "properties": {}, "geometry": {"type": "Polygon", "coordinates": [ring]}})["properties"]["statistics"]["SCL"]
        counts, codes = c["histogram"]
        t.update(totalPixels=c["valid_pixels"] + c["masked_pixels"], classes=[{"code": code, "pixels": n} for code, n in zip(codes, counts, strict=True)])
    for a in areas:
        own = [r for r in log if r["area"] == a["id"]]
        a["lastUsable"] = max((r["sensedAt"] for r in own if r["status"] in RELEASED), default=None)
        a["lastReminder"] = max((r["loggedAt"] for r in own if r["status"] == "overdue"), default=None)
    return {"now": now, "areas": areas, "tiles": tiles, "history": history, "problems": problems, "settings": {
        "reviewMarginPct": k.setting("REVIEW_MARGIN_PCT", 15), "maxUnclassifiedPct": k.setting("MAX_UNCLASSIFIED_PCT", 30), "reviewSkipDays": k.setting("REVIEW_SKIP_DAYS", 5), "remindDays": k.setting("REMIND_DAYS", 7)}}


# Decide

def place(item_id):
    """The item id without the time it was made: the same tile and moment, whatever the processing version."""
    return item_id.rpartition("_")[0]


def measure(tile):
    count = lambda test: sum(c["pixels"] for c in tile["classes"] if test(c["code"]))
    return {**tile, "seen": count(lambda c: c not in UNSEEN), "cloud": count(lambda c: c in CLOUD), "unclassified": count(lambda c: c == 7)}


def choose(tiles, min_coverage):
    """One tile is preferred. Neighbouring tiles overlap, so their summed coverage is an upper limit."""
    coverage = lambda t: t["seen"] / t["totalPixels"] * 100 if t["totalPixels"] > 0 else 0
    ordered = sorted(tiles, key=lambda t: (-coverage(t), t["cloud"], t["itemId"]))
    used = ordered[:1] if rnd(coverage(ordered[0]), 1) >= min_coverage else [t for t in ordered if t["seen"] > 0]
    seen = sum(t["seen"] for t in used)
    share = lambda key: rnd(sum(t[key] for t in used) / seen * 100, 1) if seen > 0 else None
    return {"used": used, "coveragePct": rnd(min(100, sum(map(coverage, used))), 1), "cloudPct": share("cloud"), "unclassifiedPct": share("unclassified")}


def judge(area, tiles, before, cfg):
    m = choose([measure(t) for t in tiles], area["minCoveragePct"])
    cloud, limit = m["cloudPct"], area["maxCloudPct"]
    status, note = "ready", ""
    if m["coveragePct"] < area["minCoveragePct"]: status, note = "partial", f"covers {num(m['coveragePct'])}% of the area, {num(area['minCoveragePct'])}% is needed"
    elif cloud > limit + cfg["reviewMarginPct"]: status, note = "cloudy", f"cloud or shadow over {num(cloud)}% of the area"
    elif cloud > limit: status, note = "review", f"cloud or shadow over {num(cloud)}% of the area, the limit is {num(limit)}%"
    elif m["unclassifiedPct"] > cfg["maxUnclassifiedPct"]: status, note = "review", f"{num(m['unclassifiedPct'])}% of the area is unclassified, which often hides thin cloud"

    replaces = False
    if before:
        old, was = before["tiles"].split(" "), before["status"]
        remade = any(o != t["itemId"] and place(o) == place(t["itemId"]) for t in m["used"] for o in old)
        if (was in RELEASED or (was == "declined" and status == "review")) and not remade:
            return {**m, "status": was, "settled": True, "replaces": False, "note": "a neighbouring tile arrived, nothing changes"}
        if was in RELEASED:
            replaces = True
            if status == "ready": note = "replaces an earlier version of the same pass"
            else: status, note = "review", f"a released pass was reprocessed and no longer passes: {note}"
    return {**m, "status": status, "settled": False, "replaces": replaces, "note": note}


def run(data):
    now, cfg = data["now"], data["settings"]
    ready, review, overdue, rows = [], [], [], []
    for area in data["areas"]:
        bbox = [area[f] for f in ("west", "south", "east", "north")]
        groups = {}
        for t in data["tiles"]:
            if t["areaId"] == area["id"]: groups.setdefault(t["passId"], []).append(t)
        passes = []
        for name, own in groups.items():
            before = next((h for h in data["history"] if h["areaId"] == area["id"] and h["passId"] == name), None)
            passes.append({"passId": name, "sensedAt": own[0]["sensedAt"], "tiles": own, **judge(area, own, before, cfg)})
        passes.sort(key=lambda p: p["sensedAt"])

        usable = [p["sensedAt"] for p in passes if p["status"] == "ready"] + ([area["lastUsable"]] if area["lastUsable"] else [])
        for p in passes:
            if p["status"] == "review" and not p["replaces"]:
                # A clear image from nearly the same day makes the question pointless.
                near = max((u for u in usable if abs(days_between(u, p["sensedAt"])) <= cfg["reviewSkipDays"]), default=None)
                if near: p["status"], p["note"] = "skipped", f"{p['note']}; the clear pass of {near[:10]} is close enough"
            rows.append({"area": area["id"], "pass": p["passId"], "sensedAt": p["sensedAt"], "tiles": " ".join(t["itemId"] for t in p["tiles"]), "status": p["status"], "cloudPct": p["cloudPct"], "coveragePct": p["coveragePct"], "note": p["note"]})
            if p["settled"] or p["status"] not in ("ready", "review"): continue
            items = sorted(t["itemId"] for t in p["used"])
            scene = rnd(min(t["sceneCloudPct"] for t in p["used"]), 1)
            mosaic = f", as a mosaic of {len(items)} tiles" if len(items) > 1 else ""
            extra = f" It {p['note']}." if p["status"] == "ready" and p["note"] else ""
            text = f"{area['name']}: Sentinel-2 pass of {p['sensedAt'][:16].replace('T', ' ')} UTC has {num(p['cloudPct'])}% cloud over the area ({num(scene)}% over the whole scene) and covers {num(p['coveragePct'])}% of it{mosaic}.{extra}"
            (ready if p["status"] == "ready" else review).append({"channel": area["channel"], "note": p["note"], "text": text, "job": {
                "key": f"{area['id']}/{'+'.join(items)}", "area": area["id"], "bbox": bbox, "sensedAt": p["sensedAt"], "cloudPct": p["cloudPct"], "coveragePct": p["coveragePct"], "replaces": p["replaces"],
                "items": [f"{STAC}/collections/sentinel-2-l2a/items/{i}" for i in items]}})

        if any(p["status"] == "review" for p in passes): continue  # the answer may close the gap
        since = max(usable, default=f"{area['watchFrom']}T00:00:00Z")
        gap = math.floor(days_between(now, since))
        reminded = area["lastReminder"] and days_between(now, area["lastReminder"]) < cfg["remindDays"]
        if gap > area["maxGapDays"] and not reminded:
            overdue.append({"channel": area["channel"], "bbox": bbox, "since": since, "until": now[:19] + "Z", "gapDays": gap,
                            "text": f":hourglass: {area['name']} has had no usable optical image for {gap} days (limit {num(area['maxGapDays'])})."})
            rows.append({"area": area["id"], "pass": "", "sensedAt": "", "tiles": "", "status": "overdue", "cloudPct": None, "coveragePct": None, "note": f"no usable image for {gap} days"})
    listed = "\n".join(f"- {r['text']} Doubt: {r['note']}. {' '.join(r['job']['items'])}" for r in review)
    problems = "; ".join(f"{p['id']}: {p['problem']}" for p in data["problems"])
    return {"ready": ready, "review": review, "overdue": overdue, "rows": rows,
            "reviewText": f"{len(review)} satellite pass(es) need a look before use:\n{listed}\n\nUse all of them?" if review else "",
            "problemText": f":warning: Satellite watch: {problems}" if problems else ""}


# Act

def act(k, data, out):
    job_url = k.setting("PROCESSING_URL", "https://gis.example.com/jobs/sentinel2")
    # Asked first: a live run stops here until somebody decides, so nothing is sent twice.
    approved = bool(out["review"]) and k.approval("Ask analyst", default_channel(k), out["reviewText"])
    for p in out["ready"]:
        k.send("Start processing", "POST", job_url, p["job"], auth="bearer:PROCESSING_TOKEN")
        k.slack("Tell area owner", p["channel"], p["text"])
    for i, a in enumerate(out["overdue"]):
        radar = k.fetch("Find radar passes", "POST", f"{STAC}/search", item=i, body={
            "collections": ["sentinel-1-grd"], "bbox": a["bbox"], "datetime": f"{a['since']}/{a['until']}", "limit": 1, "sortby": [{"field": "datetime", "direction": "desc"}]})["features"]
        offer = f"The newest radar pass is {radar[0]['id']}, from {radar[0]['properties']['datetime'][:10]}." if radar else "No radar pass was found for this period either."
        k.slack("Warn about gap", a["channel"], f"{a['text']} {offer}")
    if out["problemText"]: k.slack("Report input problems", default_channel(k), out["problemText"])
    if approved:
        for p in out["review"]:
            k.send("Start approved passes", "POST", job_url, p["job"], auth="bearer:PROCESSING_TOKEN")
            k.slack("Announce approved pass", p["channel"], f"{p['text']} An analyst approved it.")
    answer = "approved" if approved else "declined"
    k.sheet_append("Append pass log", sheet(k), "Passes", LOG_COLUMNS, [{"loggedAt": data["now"], **r, "status": answer if r["status"] == "review" else r["status"]} for r in out["rows"]])


if __name__ == "__main__":
    main(build_input, run, act)
