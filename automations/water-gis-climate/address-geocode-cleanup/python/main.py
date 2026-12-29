"""Clean up and geocode an address list. See ../README.md."""
import math
import sys
import time
from datetime import datetime
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

LOCATED = ["id", "key", "latitude", "longitude", "precision", "source", "agreed", "matchedAddress", "checkedAt"]
REVIEW = ["id", "key", "queuedAt", "reason", "street", "city", "postcode", "proposedLat", "proposedLon", "proposedAddress", "mapLink", "decision"]
RUNS = ["runAt", "lookedUp", "located", "review", "missing", "retry", "left"]
UNIT = ("flat", "unit", "apartment", "apt", "suite", "floor")
FOLD = {ord(c): to for chars, to in (("àáâãäå", "a"), ("çćč", "c"), ("đð", "d"), ("èéêëęě", "e"), ("ìíîïı", "i"), ("łľ", "l"), ("ñńň", "n"), ("òóôõöøő", "o"), ("ř", "r"), ("śšş", "s"), ("ťţ", "t"),
                                     ("ùúûüůű", "u"), ("ýÿ", "y"), ("źżž", "z"), ("ß", "ss"), ("æ", "ae"), ("œ", "oe"), ("'’", "")) for c in chars}
SHORT = {"rd": "road", "av": "avenue", "ave": "avenue", "ln": "lane", "dr": "drive", "blvd": "boulevard", "sq": "square", "ct": "court", "pl": "place", "hwy": "highway", "str": "strasse"}


# Collect

def text(v): return "" if v is None else (num(v) if isinstance(v, (int, float)) else str(v)).strip()


def key_of(a): return "|".join(" ".join(p for p in text(a[k]).lower().split(" ") if p) for k in ("street", "city", "postcode", "countryCode"))


def without_unit(street):
    """"Flat 3, 14 High Street" is looked up as "14 High Street"."""
    parts = [p.strip() for p in text(street).split(",") if p.strip()]
    return ", ".join(p for p in parts if p.split(" ")[0].lower() not in UNIT) or ", ".join(parts)


def plan_batch(addresses, results, reviews, limit):
    plan, planned = {"lookups": [], "confirmed": [], "reuse": [], "waiting": [], "left": 0}, set()
    for a in addresses:
        ident, key = text(a.get("id")), key_of(a)
        if not ident or not text(a["street"]) or any(text(r["id"]) == ident and r["key"] == key for r in results): continue
        review = next((r for r in reversed(reviews) if text(r["id"]) == ident and r["key"] == key), None)
        decision = text(review["decision"]).lower() if review else None
        if decision == "drop": continue
        if decision == "accept" and isinstance(review["proposedLat"], (int, float)):
            plan["confirmed"].append({"id": ident, "key": key, "lat": review["proposedLat"], "lon": review["proposedLon"], "label": text(review["proposedAddress"])}); continue
        if review and decision != "retry": plan["waiting"].append({"id": ident, "queuedAt": review["queuedAt"]}); continue
        known = next((r for r in results if r["key"] == key), None)
        if known:
            plan["reuse"].append({"id": ident, "key": key, "lat": known["latitude"], "lon": known["longitude"], "label": known["matchedAddress"], "precision": known["precision"], "fromId": text(known["id"])}); continue
        if key in planned: continue  # the same address twice: the second row copies the result the next night
        planned.add(key)
        source = review or a
        if len(plan["lookups"]) >= limit: plan["left"] += 1; continue
        plan["lookups"].append({"id": ident, "key": key, "owner": text(a["owner"]), "street": without_unit(source["street"]), "city": text(source["city"]), "postcode": text(source["postcode"]), "country": text(a["countryCode"]).lower()})
    return plan


def from_nominatim(p):
    a = p["address"]
    settlement = next((a[k] for k in ("town", "village", "hamlet", "city", "municipality") if k in a), "")
    return {"source": "Nominatim", "number": a.get("house_number", ""), "road": a.get("road", ""), "settlement": settlement, "postcode": a.get("postcode", ""), "country": a.get("country_code", ""), "label": p["display_name"]}


def from_photon(p):
    road = p.get("street", p.get("name", "") if p.get("type") == "street" else "")
    label = [f"{p.get('housenumber', '')} {road}".strip(), p.get("city"), p.get("postcode"), p.get("country")]
    return {"source": "Photon", "number": p.get("housenumber", ""), "road": road, "settlement": p.get("city", ""), "postcode": p.get("postcode", ""), "country": p.get("countrycode", "").lower(), "label": ", ".join(x for x in label if x)}


def features(answer, shape):
    if not isinstance(answer.get("features"), list): return None  # the service did not answer
    return [{"lat": f["geometry"]["coordinates"][1], "lon": f["geometry"]["coordinates"][0], **shape(f["properties"])} for f in answer["features"]]


def build_input(k):
    sheet, now = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.now()
    addresses = k.sheet_rows("Read addresses", sheet, "Addresses")
    results = [r for r in k.sheet_rows("Read earlier results", sheet, "Located") if r.get("key")]
    reviews = [r for r in k.sheet_rows("Read review decisions", sheet, "Review") if r.get("key")]
    plan = plan_batch(addresses, results, reviews, k.setting("BATCH_SIZE", 40))
    contact = {"user-agent": k.setting("CONTACT", "address-cleanup (admin@example.com)")}
    lookups = []
    for i, a in enumerate(plan["lookups"]):
        if k.live and i: time.sleep(15)  # the Nominatim policy allows regular scripts 4 requests a minute
        nominatim = k.fetch("Ask Nominatim", "GET", "https://nominatim.openstreetmap.org/search", item=i, soft=True, headers=contact, query={
            "street": a["street"], "city": a["city"], "postalcode": a["postcode"], "countrycodes": a["country"], "format": "geojson", "addressdetails": "1", "limit": "3"})
        photon = k.fetch("Ask Photon", "GET", "https://photon.komoot.io/api/", item=i, soft=True, query={"q": ", ".join(x for x in (a["street"], a["city"], a["postcode"]) if x), "limit": "3"})
        joined = a["postcode"].replace(" ", "")
        area = joined[:-3] if a["country"] == "gb" and len(joined) > 4 else a["postcode"]
        places = k.fetch("Ask for the postcode", "GET", f"https://api.zippopotam.us/{a['country']}/{quote(area or 'none', safe='')}", item=i, soft=True)
        points = [{"lat": float(p["latitude"]), "lon": float(p["longitude"])} for p in places.get("places", [])]
        lookups.append({**a, "nominatim": features(nominatim, from_nominatim), "photon": features(photon, from_photon),
                        "centroids": [p for p in points if abs(p["lat"]) <= 90 and abs(p["lon"]) <= 180]})  # some records have shifted columns
    return {**plan, "now": now, "lookups": lookups, "settings": {
        "minRoadScore": k.setting("MIN_ROAD_SCORE", 0.8), "maxPostcodeKm": k.setting("MAX_POSTCODE_KM", 25), "sameSpotKm": k.setting("SAME_SPOT_KM", 0.25), "longStreetKm": k.setting("LONG_STREET_KM", 2),
        "reviewDays": k.setting("REVIEW_DAYS", 7), "maxFailedShare": k.setting("MAX_FAILED_SHARE", 0.5)}}


# Decide

def plain(s):
    """Lower case, no accents, single spaces. Letters of other scripts stay as they are."""
    kept = "".join(c if (c.isascii() and c.isalnum()) or c > "\x7f" else " " for c in s.lower().translate(FOLD))
    return " ".join(t for t in kept.split(" ") if t)


def is_number(t):
    digits = t[:-1] if t[-1:].isascii() and t[-1:].isalpha() else t
    return digits.isascii() and digits.isdigit()


def parse(street):
    """"14 High St" and "High Street 14" both give number 14 and road "high street"."""
    tokens, number = plain(street).split(), None
    while len(tokens) > 1 and is_number(tokens[0]):  # "13-14 High St" keeps the first number
        first = tokens.pop(0)
        number = number or first
    if number is None and len(tokens) > 1 and is_number(tokens[-1]): number = tokens.pop()
    words = []
    for i, t in enumerate(tokens):
        if t == "st": words.append("street" if i == len(tokens) - 1 else "saint")
        elif len(t) > 3 and t.endswith("str"): words.append(t + "asse")  # German Hauptstr.
        else: words.append(SHORT.get(t, t))
    return number, " ".join(words)


def similarity(a, b):
    """1 means equal. One wrong letter in a road of ten letters gives 0.9."""
    if not a or not b: return 0
    row = list(range(len(b) + 1))
    for i, c in enumerate(a):
        step = [i + 1]
        for j, d in enumerate(b): step.append(min(step[j] + 1, row[j + 1] + 1, row[j] + (c != d)))
        row = step
    return 1 - row[-1] / max(len(a), len(b))


def km(a, b):
    rad = math.pi / 180
    h = math.sin((b["lat"] - a["lat"]) * rad / 2) ** 2 + math.cos(a["lat"] * rad) * math.cos(b["lat"] * rad) * math.sin((b["lon"] - a["lon"]) * rad / 2) ** 2
    return 12742 * math.asin(math.sqrt(h))


def compact(p): return p.upper().replace(" ", "")


def district(p, country):
    """The part of a postcode that names a district: the outward code in Britain, the first three characters elsewhere."""
    c = compact(p)
    return (c[:-3] if len(c) > 4 else c) if country == "gb" else c[:3]


def judge(a, c, wanted, cfg):
    number, road = wanted
    same_postcode, conflicts = a["postcode"] != "" and compact(a["postcode"]) == compact(c["postcode"]), []
    if c["country"] != a["country"]: conflicts.append(f"the match is in country {c['country'].upper() or 'unknown'}")
    if not same_postcode and a["postcode"] and c["postcode"] and district(a["postcode"], a["country"]) != district(c["postcode"], a["country"]):
        conflicts.append(f"the match has postcode {c['postcode']}, not {a['postcode']}")
    if not same_postcode and plain(c["settlement"]) != plain(a["city"]): conflicts.append(f"the match is in {c['settlement'] or 'an unnamed place'}, not {a['city']}")
    if a["centroids"]:
        away = min(km(p, c) for p in a["centroids"])
        if away > cfg["maxPostcodeKm"]: conflicts.append(f"the match is {num(rnd(away, 1))} km from its postcode district")
    return {**c, "roadScore": similarity(road, parse(c["road"])[1]), "hit": number is not None and number in plain(c["number"]).split(), "samePostcode": same_postcode, "conflicts": conflicts}


def triage(a, cfg):
    """(route, reason, best match, precision, do both services agree)"""
    wanted = parse(a["street"])
    found = [c for c in (judge(a, c, wanted, cfg) for c in (a["nominatim"] or []) + (a["photon"] or [])) if c["roadScore"] >= cfg["minRoadScore"]]
    if not found:
        if a["nominatim"] is None or a["photon"] is None: return "retry", "a lookup service did not answer", None, None, False
        return "missing", "neither service knows this street here", None, None, False
    best = min(found, key=lambda c: (len(c["conflicts"]), not c["hit"], -c["roadScore"]))
    rivals = [c for c in found if not c["conflicts"] and c["hit"] == best["hit"] and c["roadScore"] == best["roadScore"]]
    agreed = any(c["source"] != best["source"] and km(c, best) <= cfg["sameSpotKm"] for c in rivals)
    spread, reasons = max((km(c, best) for c in rivals), default=0), list(best["conflicts"])
    # A misspelt road is safe only if the house number and the full postcode both fit.
    if best["roadScore"] < 1 and not (best["hit"] and best["samePostcode"]): reasons.append(f"the street is spelled \"{best['road']}\" on the map")
    if not best["conflicts"] and spread > (cfg["sameSpotKm"] if best["hit"] else cfg["longStreetKm"]): reasons.append(f"{len(rivals)} places {num(rnd(spread, 1))} km apart fit equally well")
    return "review" if reasons else "located", "; ".join(reasons), best, "building" if best["hit"] else "street", agreed


def map_link(lat, lon): return f"https://www.openstreetmap.org/?mlat={num(lat)}&mlon={num(lon)}#map=18/{num(lat)}/{num(lon)}"


def run(data):
    now, cfg, lookups = data["now"], data["settings"], data["lookups"]
    located = lambda ident, key, x, precision, source, agreed, owner="": {"route": "located", "owner": owner, "row": dict(zip(LOCATED, (ident, key, x["lat"], x["lon"], precision, source, agreed, x["label"], now)))}
    results = [located(c["id"], c["key"], c, "confirmed", "person", "yes") for c in data["confirmed"]]
    results += [located(r["id"], r["key"], r, r["precision"], f"same address as {r['fromId']}", "yes") for r in data["reuse"]]
    for a in lookups:
        route, reason, best, precision, agreed = triage(a, cfg)
        if route == "located": results.append(located(a["id"], a["key"], best, precision, best["source"], "yes" if agreed else "no", a["owner"])); continue
        proposal = (best["lat"], best["lon"], best["label"], map_link(best["lat"], best["lon"])) if best else (None, None, "", "")
        results.append({"route": route, "owner": a["owner"], "row": dict(zip(REVIEW, (a["id"], a["key"], now, reason, a["street"], a["city"], a["postcode"], *proposal, "")))})
    of = lambda route: [r for r in results if r["route"] == route]
    review, missing, retry = of("review"), of("missing"), of("retry")

    owners = []
    for owner in sorted({m["owner"] for m in missing if m["owner"]}):
        mine = [m["row"] for m in missing if m["owner"] == owner]
        owners.append({"owner": owner, "subject": f"{len(mine)} address(es) cannot be found on the map", "text": "\n".join([
            "Please check these addresses with the customer and correct them in the Addresses tab. A corrected row is looked up again the next night.", "",
            *(f"- {r['id']}: {', '.join(x for x in (r['street'], r['city'], r['postcode']) if x)}" for r in mine)])})
    late = [(w["id"], days) for w in data["waiting"] if (days := (datetime.fromisoformat(now) - datetime.fromisoformat(w["queuedAt"])).days) >= cfg["reviewDays"]]
    outage = len(lookups) > 0 and len(retry) / len(lookups) > cfg["maxFailedShare"]
    count = {"located": len(of("located")), "review": len(review), "missing": len(missing), "retry": len(retry)}
    lines = [f"- {r['row']['id']}: {r['row']['street']}, {r['row']['city']}. {r['row']['reason']}. {r['row']['mapLink']}" for r in review]
    return {
        "results": results, "owners": owners, "outage": outage, **count,
        "reviewText": "\n".join([f"{len(review)} address(es) need a look. Open the map link in the Review tab, then set decision to accept, retry or drop.", *lines[:10], *([f"and {len(lines) - 10} more"] if len(lines) > 10 else [])]) if review else "",
        "lateText": "\n".join([f"{len(late)} address(es) have waited {num(cfg['reviewDays'])} days or more for a decision:", *(f"- {ident}: {days} days" for ident, days in late)]) if late else "",
        "outageText": f"{len(retry)} of {len(lookups)} address lookups got no answer. Nothing is lost: they are tried again the next night." if outage else "",
        "run": {"runAt": now, "lookedUp": len(lookups), **count, "left": data["left"]},
    }


# Act

def act(k, _data, out):
    sheet, channel = k.setting("SHEET_ID", "YOUR_SHEET_ID"), k.setting("REVIEW_CHANNEL", "#address-review")
    rows = lambda *routes: [r["row"] for r in out["results"] if r["route"] in routes]
    k.sheet_append("Save location", sheet, "Located", LOCATED, rows("located"))
    k.sheet_append("Queue for review", sheet, "Review", REVIEW, rows("review", "missing"))
    if out["reviewText"]: k.slack("Ask the reviewers", channel, out["reviewText"])
    for o in out["owners"]: k.gmail("Ask the record owner", o["owner"], o["subject"], o["text"])
    if out["lateText"]: k.gmail("Email the data manager", k.setting("DATA_MANAGER", "data-manager@example.com"), "Address reviews are waiting", out["lateText"])
    if out["outage"]: k.slack("Report the outage", channel, f":warning: {out['outageText']}")
    k.sheet_append("Log the run", sheet, "Runs", RUNS, [out["run"]])


if __name__ == "__main__":
    main(build_input, run, act)
