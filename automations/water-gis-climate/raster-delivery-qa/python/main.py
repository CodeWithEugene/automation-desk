"""Quality check of delivered rasters from gdalinfo reports. See ../README.md."""
import math
import re
import sys
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, rnd

RANK = {"critical": 0, "major": 1, "minor": 2}
FILL_VALUES = [-9999, -99999, -999999, -32768, -32767, 32767, 65535, 1e20]  # values that software commonly writes for "no data"
UNITS = {"m": "m", "metre": "m", "meter": "m", "metres": "m", "meters": "m", "ft": "ft", "foot": "ft", "feet": "ft"}
LIMITS = {"crsMarginDeg": 1, "maxDriftPixels": 0.1, "maxGridOffsetPixels": 0.01, "overviewPixels": 2048, "maxOverlapPct": 0.1, "maxReturns": 2}
REGISTER = ["project", "deliveryId", "revision", "product", "file", "sha256", "result", "notes", "checkedAt"]
READ_ORDER = """SELECT product, file_prefix, epsg, pixel_size::float8 AS pixel_size, origin_x::float8 AS origin_x, origin_y::float8 AS origin_y, nodata, data_type, bands, unit, min_value::float8 AS min_value, max_value::float8 AS max_value,
    min_valid_pct::float8 AS min_valid_pct, min_coverage_pct::float8 AS min_coverage_pct, aoi, resampling, compression, supplier_email FROM raster_products WHERE project = $1 ORDER BY product"""
READ_HISTORY = "SELECT revision, status, files FROM raster_deliveries WHERE project = $1 AND delivery_id = $2 ORDER BY revision"
SAVE_RESULT = """INSERT INTO raster_deliveries (project, delivery_id, revision, status, checked_at, files, findings) VALUES ($1, $2, $3::int, $4, $5::timestamptz, $6::jsonb, $7::jsonb)
    ON CONFLICT (project, delivery_id, revision) DO NOTHING RETURNING revision"""


# Collect

def check_request(d):
    """File names and IDs end up in messages, so only plain characters pass."""
    plain = lambda v: isinstance(v, str) and re.fullmatch(r"[A-Za-z0-9._/-]{1,200}", v) is not None
    problems = []
    if not plain(d.get("deliveryId")): problems.append("deliveryId is missing or has unusual characters")
    if not plain(d.get("project")): problems.append("project is missing or has unusual characters")
    if type(d.get("revision")) is not int or d["revision"] < 1: problems.append("revision must be a whole number from 1")
    files = d["files"] if isinstance(d.get("files"), list) else []
    if not files: problems.append("the delivery lists no files")
    for i, f in enumerate(files, 1):
        info = f.get("gdalinfo") or {}
        if not plain(f.get("name")): problems.append(f"file {i} has no name or unusual characters in it")
        elif not re.fullmatch(r"[0-9a-f]{64}", f.get("sha256") or ""): problems.append(f"{f['name']} has no SHA-256 checksum")
        elif not isinstance(info.get("size"), list) or not isinstance(info.get("bands"), list): problems.append(f"{f['name']} has no gdalinfo report")
    return problems[:10]


def nodata(v):
    """The order and GDAL both may write no-data as text, for example "NaN"."""
    if v is None or v == "": return None
    try: n = float(v)
    except ValueError: return "NaN"
    return n if math.isfinite(n) else "NaN"


def stat(v):
    n = nodata(v)
    return None if n == "NaN" else n


def describe(f):
    g = f["gdalinfo"]
    ring = ((g.get("wgs84Extent") or {}).get("coordinates") or [[]])[0][:4]
    meta, bands = g.get("metadata") or {}, []
    for b in g["bands"]:
        stats = b.get("metadata", {}).get("", {})  # exact, where minimum and maximum are rounded to 3 decimals
        bands.append({"type": b["type"], "nodata": nodata(b.get("noDataValue")), "min": stat(stats.get("STATISTICS_MINIMUM", b.get("minimum"))), "max": stat(stats.get("STATISTICS_MAXIMUM", b.get("maximum"))), "validPct": stat(stats.get("STATISTICS_VALID_PERCENT")), "unit": b.get("unit", ""), "scale": b.get("scale", 1), "offset": b.get("offset", 0)})
    return {"name": f["name"], "sha256": f["sha256"], "width": g["size"][0], "height": g["size"][1], "hasCrs": bool(g.get("coordinateSystem", {}).get("wkt")), "epsg": g.get("stac", {}).get("proj:epsg"), "geo": g.get("geoTransform"),
            "center": [add(c[n] for c in ring) / len(ring) for n in (0, 1)] if ring else None, "pixelIs": meta.get("", {}).get("AREA_OR_POINT", ""), "compression": meta.get("IMAGE_STRUCTURE", {}).get("COMPRESSION"),
            "overviews": bool(g["bands"] and g["bands"][0].get("overviews")), "bands": bands}


def build_input(k):
    now, channel, d = k.now(), k.setting("SLACK_CHANNEL", "#gis-deliveries"), k.event("Delivery arrives")
    if problems := check_request(d):
        k.slack("Report bad request", channel, ":warning: A raster delivery could not be read:\n" + "\n".join(f"- {p}" for p in problems))
        k.stop("The request could not be read")
    project, delivery, revision = d["project"], d["deliveryId"], d["revision"]
    order = k.sql_rows("Read the order", READ_ORDER, [project])
    earlier = k.sql_rows("Read earlier revisions", READ_HISTORY, [project, delivery])
    if same := next((r for r in earlier if r["revision"] == revision), None):
        k.slack("Say it was checked", channel, f"{project} delivery {delivery}, revision {revision} was checked before. Result: {same['status']}. Send changed files as a new revision.")
        k.stop("This revision was checked before")
    if not order:
        k.slack("Ask for an order", channel, f":warning: {project} delivery {delivery} arrived, but the project has no products in raster_products. Add them and send the delivery again.")
        k.stop("The project has no order")

    files = [describe(f) for f in d["files"]]
    crs = []
    for i, epsg in enumerate(sorted({p["epsg"] for p in order} | {f["epsg"] for f in files if f["epsg"]})):
        try: box = k.fetch("Fetch CRS definition", "GET", f"https://spatialreference.org/ref/epsg/{int(epsg)}/projjson.json", item=i).get("bbox")
        except RuntimeError: box = None  # an unknown code only loses the check of the area of use
        if box: crs.append({"epsg": epsg, "bbox": [box["west_longitude"], box["south_latitude"], box["east_longitude"], box["north_latitude"]]})
    returned = [r for r in earlier if r["status"] == "returned"]
    return {
        "now": now,  # the supplier address comes from the order, never from the request
        "delivery": {"id": delivery, "project": project, "revision": revision, "supplier": order[0]["supplier_email"], "files": files},
        "products": [{"product": p["product"], "filePrefix": p["file_prefix"], "epsg": p["epsg"], "pixelSize": p["pixel_size"], "originX": p["origin_x"], "originY": p["origin_y"], "nodata": nodata(p["nodata"]), "dataType": p["data_type"], "bands": p["bands"],
                      "unit": p["unit"] or "", "minValue": p["min_value"], "maxValue": p["max_value"], "minValidPct": p["min_valid_pct"], "minCoveragePct": p["min_coverage_pct"], "aoi": p["aoi"], "resampling": p["resampling"], "compression": p["compression"] or ""} for p in order],
        "crs": crs, "history": {"returns": len(returned), "faultyHashes": [f["sha256"] for r in returned for f in r["files"] if f["faulty"]]}, "settings": k.setting("LIMITS", LIMITS)}


# Decide

def add(values):
    """A plain loop, because Python's sum() corrects rounding errors that the other versions keep."""
    s = 0.0
    for v in values: s += v
    return s


def txt(n):
    """Write a number without an exponent, the way JavaScript and Rust do."""
    return str(int(n)) if n == int(n) else format(Decimal(repr(n)), "f")


def huge(v): return isinstance(v, (int, float)) and abs(v) > 1e15
def show(v): return v if isinstance(v, str) else ("the lowest float value" if v < 0 else "the highest float value") if huge(v) else txt(rnd(v, 4))
def command_value(v): return "VALUE" if huge(v) else v if isinstance(v, str) else txt(v)
def near(a, b): return a == b if isinstance(a, str) or isinstance(b, str) else abs(a - b) <= 1e-6 * max(abs(a), abs(b))
def unit_of(u): return UNITS.get(u.lower(), u.lower())
def looks_empty(v): return abs(v) > 1e37 or any(near(f, v) for f in FILL_VALUES)
def off_grid(v, origin, pixel): return abs((v - origin) / pixel - math.floor((v - origin) / pixel + 0.5))


def bounds_of(f):
    """[west, south, east, north] in the CRS of the file."""
    g = f["geo"]
    x2, y2 = g[0] + g[1] * f["width"], g[3] + g[5] * f["height"]
    return [min(g[0], x2), min(g[3], y2), max(g[0], x2), max(g[3], y2)]


def check_place(file, p, crs, cfg, put, warp):
    """Whether the file can be compared with the project grid."""
    placed, geo = True, file["geo"]
    if not geo: placed = False; put("georeference", "critical", "has no georeference")
    elif geo[2] != 0 or geo[4] != 0: placed = False; put("rotated", "critical", "is rotated, so it does not fit a north-up grid", warp)
    if not file["hasCrs"]: placed = False; put("crs", "critical", "has no coordinate reference system", f"gdal_edit.py -a_srs EPSG:{p['epsg']} FILE, only if the coordinates are already in that system")
    elif file["epsg"] is None: put("crs-code", "major", f"has a coordinate reference system without an EPSG code, and the order asks for EPSG:{p['epsg']}", "State the EPSG code, or confirm the datum and projection")
    elif file["epsg"] != p["epsg"]: placed = False; put("crs", "critical", f"is in EPSG:{file['epsg']}, and the order asks for EPSG:{p['epsg']}", warp)
    area = next((c for c in crs if c["epsg"] == file["epsg"]), None)
    if area and file["center"]:
        (lon, lat), (w, s, e, n), t = file["center"], area["bbox"], cfg["crsMarginDeg"]
        in_lon = w - t <= lon <= e + t if w <= e else lon >= w - t or lon <= e + t
        if not in_lon or not s - t <= lat <= n + t:
            placed = False
            put("crs-place", "critical", f"lies at {txt(rnd(lat, 2))}, {txt(rnd(lon, 2))} (latitude, longitude), outside the area where EPSG:{file['epsg']} is used, so its label is probably wrong", "Find the true system of the coordinates, then set it with gdal_edit.py -a_srs")
    return placed


def check_band(b, band, p, put):
    fill = command_value(p["nodata"])
    if b["type"] != p["dataType"]: put("data-type", "major", f"stores {band} as {b['type']}, and the order asks for {p['dataType']}", f"gdal_translate -ot {p['dataType']} INPUT OUTPUT, from the original data if precision was lost")
    if b["nodata"] is None: put("nodata", "major", f"declares no no-data value in {band}, and the order asks for {show(p['nodata'])}", f"gdal_edit.py -a_nodata {fill} FILE, after checking which value marks the gaps")
    elif not near(b["nodata"], p["nodata"]): put("nodata", "major", f"declares {show(b['nodata'])} as no-data in {band}, and the order asks for {show(p['nodata'])}", f"gdalwarp -dstnodata {fill} INPUT OUTPUT")
    if b["unit"] and p["unit"] and unit_of(b["unit"]) != unit_of(p["unit"]): put("unit", "critical", f"gives {band} in {b['unit']}, and the order asks for {p['unit']}", "Convert the values, then set the unit with gdal_edit.py -units")
    if b["min"] is None or b["max"] is None: return put("statistics", "major", f"has no statistics for {band}, so its values were not checked", "Send the output of gdalinfo -json -stats")
    # Statistics are of the stored numbers. The order gives real values, so scale and offset come in between.
    (low, low_raw), (high, high_raw) = sorted(((raw * b["scale"] + b["offset"], raw) for raw in (b["min"], b["max"])), key=lambda v: v[0])
    bad = low_raw if low < p["minValue"] else high_raw if high > p["maxValue"] else None
    if bad is not None and looks_empty(bad): put("nodata-leak", "critical", f"uses {show(bad)} as a real value in {band}, which looks like undeclared no-data", "Declare that value with gdal_edit.py -a_nodata, then convert it with gdalwarp -dstnodata")
    elif bad is not None: put("range", "critical", f"has values from {show(low)} to {show(high)} in {band}, outside {txt(p['minValue'])} to {txt(p['maxValue'])}", "Check units, scale factors and outliers")
    elif low == high: put("flat", "major", f"has the single value {show(low)} in all of {band}")
    if b["validPct"] is not None and b["validPct"] < p["minValidPct"]: put("gaps", "major", f"has data in {show(b['validPct'])}% of {band}, and the order asks for {txt(p['minValidPct'])}%")


def check_file(file, p, crs, cfg):
    """A file in the wrong place or CRS gets no grid checks, because those would only repeat the same fault."""
    found, size, geo = [], p["pixelSize"], file["geo"]
    put = lambda code, severity, text, fix="": found.append({"product": p["product"], "file": file["name"], "code": code, "severity": severity, "text": text, "fix": fix})
    # -tap snaps to multiples of the pixel size, so it only fits a grid that runs through zero.
    snap = "-tap" if max(off_grid(p["originX"], 0, size), off_grid(p["originY"], 0, size)) < 1e-6 else "-te XMIN YMIN XMAX YMAX"
    warp = f"gdalwarp -t_srs EPSG:{p['epsg']} -tr {txt(size)} {txt(size)} {snap} -r {p['resampling']} INPUT OUTPUT"
    on_grid = f"Export again on the project grid, or resample with {warp}"
    placed = check_place(file, p, crs, cfg, put, warp)
    if placed:
        dx, dy = abs(geo[1]), abs(geo[5])
        if max(abs(dx - size) * file["width"], abs(dy - size) * file["height"]) / size > cfg["maxDriftPixels"]: put("pixel-size", "major", f"has pixels of {txt(dx)} by {txt(dy)}, and the order asks for {txt(size)}", on_grid)
        else:
            east, north = off_grid(geo[0], p["originX"], size), off_grid(geo[3], p["originY"], size)
            if max(east, north) > cfg["maxGridOffsetPixels"]: put("grid", "major", f"is off the project grid by {txt(rnd(east, 2))} pixels east-west and {txt(rnd(north, 2))} north-south", on_grid)
        if geo[5] > 0: put("flipped", "major", "is stored from south to north, which many tools misread", "gdalwarp INPUT OUTPUT writes it north-up")
    if file["pixelIs"] == "Point": put("point", "minor", "is marked PixelIsPoint, so check that nothing shifted it by half a pixel", "gdal_edit.py -mo AREA_OR_POINT=Area FILE, if the values describe areas")
    if len(file["bands"]) != p["bands"]: put("bands", "major", f"has {len(file['bands'])} band(s), and the order asks for {p['bands']}")
    for i, b in enumerate(file["bands"], 1): check_band(b, f"band {i}", p, put)
    if p["compression"] and file["compression"] != p["compression"]: put("compression", "minor", f"uses {file['compression'] or 'no'} compression, and the order asks for {p['compression']}", f"gdal_translate -co COMPRESS={p['compression']} INPUT OUTPUT")
    if max(file["width"], file["height"]) > cfg["overviewPixels"] and not file["overviews"]: put("overviews", "minor", "has no overviews, so it opens slowly", "gdaladdo FILE")
    return found, placed


def covered_area(rects):
    """Exact area covered by a set of rectangles: cut the plane at every edge and test each cell."""
    xs, ys = (sorted({r[i] for r in rects for i in pair}) for pair in ((0, 2), (1, 3)))
    area = 0.0
    for x1, x2 in zip(xs, xs[1:]):
        column = [r for r in rects if r[0] <= x1 and r[2] >= x2]
        for y1, y2 in zip(ys, ys[1:]):
            if any(r[1] <= y1 and r[3] >= y2 for r in column): area += (x2 - x1) * (y2 - y1)
    return area


def check_coverage(p, bounds, cfg):
    size, aoi = lambda r: (r[2] - r[0]) * (r[3] - r[1]), p["aoi"]
    inside = [[max(b[0], aoi[0]), max(b[1], aoi[1]), min(b[2], aoi[2]), min(b[3], aoi[3])] for b in bounds]
    inside = [r for r in inside if r[2] > r[0] and r[3] > r[1]]
    covered = covered_area(inside)
    share, overlap = rnd(covered / size(aoi) * 100, 2), rnd((add(map(size, inside)) - covered) / size(aoi) * 100, 2)
    found, base = [], {"product": p["product"], "file": ""}
    if share < p["minCoveragePct"]: found.append({**base, "code": "coverage", "severity": "critical", "text": f"covers {txt(share)}% of the project area, and the order asks for {txt(p['minCoveragePct'])}%", "fix": "Send the missing tiles, or agree a smaller area"})
    if overlap > cfg["maxOverlapPct"]: found.append({**base, "code": "overlap", "severity": "major", "text": f"has tiles that overlap on {txt(overlap)}% of the project area", "fix": "Cut the tiles to the tile scheme"})
    return found, share


def group_findings(findings):
    """One line per kind of fault, so that 400 tiles with the same mistake do not make 400 lines."""
    groups = {}
    for f in findings: groups.setdefault((f["product"], f["code"]), {**f, "files": []})["files"].append(f["file"])
    out = []
    for g in sorted(groups.values(), key=lambda g: RANK[g["severity"]]):
        names = [n for n in dict.fromkeys(g["files"]) if n]
        who = (names[0] if len(names) == 1 else f"{len(names)} files of {g['product']} ({', '.join(names[:3])}{' and more' if len(names) > 3 else ''}), for example {names[0]}") if names else g["product"]
        fix = f" Fix: {g['fix']}." if g["fix"] else ""
        out.append({"product": g["product"], "code": g["code"], "severity": g["severity"], "files": len(names), "line": f"[{g['severity']}] {who} {g['text']}.{fix}"})
    return out


def run(data):
    delivery, products, history, cfg = data["delivery"], data["products"], data["history"], data["settings"]
    findings, files, coverage = [], [], []
    bounds, counts = {p["product"]: [] for p in products}, {p["product"]: 0 for p in products}
    for i, file in enumerate(delivery["files"]):
        # The longest matching prefix wins, so that dem_hillshade_ is not taken for dem_.
        p = max((x for x in products if file["name"].split("/")[-1].startswith(x["filePrefix"])), key=lambda x: len(x["filePrefix"]), default=None)
        product, own = p["product"] if p else "other", []
        put = lambda code, severity, text, own=own, product=product, file=file: own.append({"product": product, "file": file["name"], "code": code, "severity": severity, "text": text, "fix": ""})
        if not p: put("not-ordered", "minor", "matches no ordered product")
        else:
            counts[product] += 1
            found, placed = check_file(file, p, data["crs"], cfg)
            own += found
            if placed: bounds[product].append(bounds_of(file))
        twin = next(j for j, o in enumerate(delivery["files"]) if o["sha256"] == file["sha256"])
        if twin != i: put("duplicate", "major", f"is a byte copy of {delivery['files'][twin]['name']}")
        serious = any(f["severity"] != "minor" for f in own)
        if serious and file["sha256"] in history["faultyHashes"]: put("unchanged", "major", "is the same file that was returned before")
        findings += own
        files.append({"name": file["name"], "product": product, "sha256": file["sha256"], "faulty": serious,
                      "result": "critical" if any(f["severity"] == "critical" for f in own) else "major" if serious else "minor" if own else "ok", "codes": ", ".join(f["code"] for f in own)})

    for p in products:
        name, share = p["product"], None
        if not counts[name]: findings.append({"product": name, "file": "", "code": "missing", "severity": "critical", "text": "was ordered, but no file for it arrived", "fix": f"Name its files {p['filePrefix']}*"})
        elif len(bounds[name]) == counts[name]:  # misplaced files would only show up as false gaps
            found, share = check_coverage(p, bounds[name], cfg)
            findings += found
        coverage.append({"product": name, "coveragePct": share})

    groups = group_findings(findings)
    worst = groups[0]["severity"] if groups else "minor"
    label = f"{delivery['project']} delivery {delivery['id']}, revision {delivery['revision']}"
    covers = "".join(f" {c['product']} covers {txt(c['coveragePct'])}%." for c in coverage if c["coveragePct"] is not None)
    return {"status": {"critical": "returned", "major": "review", "minor": "accepted"}[worst], "label": label, "files": files, "coverage": coverage, "groups": groups, "escalate": history["returns"] >= cfg["maxReturns"],
            "summary": f"{label}: {sum(not f['faulty'] for f in files)} of {len(files)} files have no serious finding.{covers}", "letter": "\n".join(f"{i}. {g['line']}" for i, g in enumerate(groups, 1))}


# Act

def open_task(k, step, summary, text):
    k.send(step, "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")}, "summary": summary, "description": text}})


def accept(k, data, out, channel, supplier):
    d, status = data["delivery"], "accepted with faults" if out["status"] == "review" else "accepted"
    subject = f"{out['label']}: {status}"
    text = "\n".join([out["summary"], "", *(["Notes:", out["letter"]] if out["letter"] else ["No findings."])])
    k.gmail("Tell supplier it is accepted", supplier, subject, text)
    k.slack("Post acceptance", channel, f":white_check_mark: *{subject}*\n{text}")
    open_task(k, "Open publishing task", f"Publish {out['label']}", text)
    k.sheet_append("Add to raster register", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Register", REGISTER, [{"project": d["project"], "deliveryId": d["id"], "revision": d["revision"], "product": f["product"],
                   "file": f["name"], "sha256": f["sha256"], "result": f["result"], "notes": f["codes"], "checkedAt": data["now"]} for f in out["files"]])
    return status


def send_back(k, data, out, channel, supplier):
    subject = f"{out['label']}: please correct and send again"
    text = "\n".join([out["summary"], "", "Please correct:", out["letter"], "", f"Send the corrected files as revision {data['delivery']['revision'] + 1}. In the commands, INPUT, OUTPUT and FILE stand for your file names."])
    k.gmail("Send findings to supplier", supplier, subject, text)
    open_task(k, "Open rework task", subject, text)
    k.slack("Post return", channel, f":x: *{subject}*\n{text}")
    if out["escalate"]: k.gmail("Email project manager", k.setting("MANAGER_EMAIL", "project-manager@example.com"), f"Repeated failure: {out['label']}", f"This delivery has now been returned {data['history']['returns'] + 1} times.\n\n{text}")
    return "returned"


def act(k, data, out):
    channel, d = k.setting("SLACK_CHANNEL", "#gis-deliveries"), data["delivery"]
    ok = out["status"] == "accepted" or out["status"] == "review" and k.approval(
        "Ask GIS lead", channel, f"{out['summary']}\n\n{out['letter']}\n\nAccept it with these faults? If not, it goes back to the supplier.")
    status = (accept if ok else send_back)(k, data, out, channel, d["supplier"])
    k.sql_write("Save result", SAVE_RESULT, [d["project"], d["id"], d["revision"], status, data["now"], out["files"], out["groups"]])  # last, so a failed run can be repeated


if __name__ == "__main__":
    main(build_input, run, act)
