"""CSV import validator with row quarantine. See ../README.md."""
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

REJECT_COLUMNS = ["fileId", "fileName", "line", "column", "value", "problem"]
FIND = "SELECT status, file_name FROM csv_imports WHERE dataset = $1 AND md5 = $2 AND status = 'loaded' LIMIT 1"
SIZES = "SELECT total_rows::int AS total_rows FROM csv_imports WHERE dataset = $1 AND status = 'loaded' ORDER BY created_at DESC LIMIT 5"
KEYS = "SELECT record_key FROM imported_records WHERE dataset = $1 AND strpos(lower($2), split_part(record_key, '|', 1)) > 0"
LOAD = ("INSERT INTO imported_records (dataset, record_key, data, file_id) SELECT $1, r->>'key', r->'data', $2 "
        "FROM jsonb_array_elements($3::jsonb) AS r ON CONFLICT (dataset, record_key) DO NOTHING RETURNING record_key")
RECORD = ("INSERT INTO csv_imports (file_id, dataset, md5, file_name, status, total_rows, loaded_rows, reasons, created_at) "
          "VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING file_id")


def drive(k, file_id): return k.setting("DRIVE_API", "https://www.googleapis.com/drive/v3") + "/files/" + file_id


def build_input(k):
    event, now = k.event("Upload webhook"), k.now()
    dataset, uploader, file_id = str(event["dataset"]), str(event["uploader"]), str(event["fileId"])
    if not re.fullmatch(r"[A-Za-z0-9_-]{5,100}", file_id): raise ValueError("fileId is not a Drive file ID")
    info = k.fetch("Get file details", "GET", drive(k, file_id), query={"fields": "id,name,md5Checksum,size"}, auth="bearer:GOOGLE_ACCESS_TOKEN")
    file = {"id": file_id, "name": info["name"], "md5": info["md5Checksum"], "dataset": dataset, "uploader": uploader}
    to = uploader
    if int(info["size"]) > k.setting("MAX_BYTES", 5000000):
        k.gmail("Refuse large file", to, f"Not imported: {file['name']}", "The file is larger than the import limit. Split it into smaller files and upload them again.")
        k.stop("The file is too large")
    if k.sql_rows("Find earlier import", FIND, [dataset, file["md5"]]):
        k.sql_write("Record duplicate", RECORD, [file_id, dataset, file["md5"], file["name"], "duplicate", 0, 0, "Same content was already loaded", now])
        k.gmail("Tell uploader duplicate", to, f"Already imported: {file['name']}", f"A file with exactly this content was already loaded into {dataset}. Nothing was changed.")
        k.stop("This content was already loaded")
    contract = k.sheet_rows("Read contract", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Contracts")
    sizes = k.sql_rows("Read recent sizes", SIZES, [dataset])
    text = k.fetch("Download file", "GET", drive(k, file_id), query={"alt": "media"}, auth="bearer:GOOGLE_ACCESS_TOKEN")["data"]
    keys = k.sql_rows("Find existing keys", KEYS, [dataset, text])
    yes = lambda v: str(v).strip().lower() == "yes"
    number = lambda v: None if v in ("", None) else float(v)
    split = lambda v: [s.strip() for s in str(v).split("|") if s.strip()]
    return {"now": now, "file": file, "text": text,
            "contract": [{"column": c["column"], "aliases": split(c["aliases"]), "type": c["type"], "required": yes(c["required"]), "unique": yes(c["unique"]),
                          "allowed": split(c["allowed"]), "min": number(c["min"]), "max": number(c["max"])} for c in contract if c["dataset"] == dataset],
            "existingKeys": [r["record_key"] for r in keys if r.get("record_key")],
            "previousRows": [r["total_rows"] for r in sizes if r.get("total_rows") is not None],
            "settings": {"maxRows": k.setting("MAX_ROWS", 50000), "maxBadPct": k.setting("MAX_BAD_PCT", 10), "rejectBadPct": k.setting("REJECT_BAD_PCT", 40), "sizeDropPct": k.setting("SIZE_DROP_PCT", 50)}}


# Decide

def normalise(s): return re.sub(r"[^a-z0-9]+", "_", str(s).lower()).strip("_")


def delimiter_of(text):
    """Comma, semicolon or tab: whichever appears most often outside quotes in the header line."""
    counts, quoted = {",": 0, ";": 0, "\t": 0}, False
    for c in text:
        if c == '"': quoted = not quoted
        elif not quoted and c in "\r\n": break
        elif not quoted and c in counts: counts[c] += 1
    return max(counts, key=counts.get)


def parse(text, delimiter):
    """RFC 4180: quoted fields may hold delimiters, line breaks and doubled quotes."""
    records, record, field, quoted, i = [], [], "", False, 0
    while i < len(text):
        c, following = text[i], text[i + 1:i + 2]
        if quoted:
            if c != '"': field += c
            elif following == '"': field += '"'; i += 1
            else: quoted = False
        elif c == '"' and not field: quoted = True
        elif c == delimiter: record.append(field); field = ""
        elif c in "\r\n":
            if c == "\r" and following == "\n": i += 1
            records.append(record + [field]); record, field = [], ""
        else: field += c
        i += 1
    if field or record: records.append(record + [field])
    return records, quoted


def real_date(v):
    m = re.fullmatch(r"([0-9]{4})-([0-9]{2})-([0-9]{2})", v)
    if not m: return False
    y, month, day = map(int, m.groups())
    leap = (y % 4 == 0 and y % 100 != 0) or y % 400 == 0
    return 1 <= month <= 12 and 1 <= day <= [31, 29 if leap else 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1]


def check(column, raw, delimiter):
    """(value, None) or (None, problem)."""
    v, kind = raw.strip(), column["type"]
    if not v: return None, "is required" if column["required"] else None
    if kind in ("integer", "decimal"):
        text = re.sub(r"^(-?[0-9]+),([0-9]+)\Z", r"\1.\2", v) if kind == "decimal" and delimiter == ";" else v
        shape = r"-?[0-9]{1,15}" if kind == "integer" else r"-?[0-9]{1,12}(\.[0-9]{1,6})?"
        if not re.fullmatch(shape, text): return None, "is not a whole number" if kind == "integer" else "is not a plain number"
        n = float(text)
        if column["min"] is not None and n < column["min"]: return None, f"is below the minimum {num(column['min'])}"
        if column["max"] is not None and n > column["max"]: return None, f"is above the maximum {num(column['max'])}"
        return int(n) if n == int(n) else n, None
    if kind == "date": return (v, None) if real_date(v) else (None, "is not a real date written YYYY-MM-DD")
    if kind == "phone": return (v, None) if re.fullmatch(r"\+?[0-9 ()-]{7,20}", v) else (None, "is not a phone number")
    if column["allowed"]:
        hit = next((a for a in column["allowed"] if a.lower() == v.lower()), None)
        return (hit, None) if hit is not None else (None, f"is not one of {', '.join(column['allowed'])}")
    if v[0] in "=+-@": return None, "starts like a spreadsheet formula"
    if kind == "email": return (v.lower(), None) if re.fullmatch(r"[^@ ]+@[^@ ]+\.[^@ ]+", v) else (None, "is not an email address")
    return v, None


def map_header(header, contract):
    mapping, errors, ignored, used = [], [], [], set()
    for i, name in enumerate(header):
        key = normalise(name)
        column = next((c for c in contract if any(normalise(a) == key for a in [c["column"], *c["aliases"]])), None)
        if not column:
            if key: ignored.append(name.strip())
            continue
        if column["column"] in used: errors.append(f"two headers map to {column['column']}")
        used.add(column["column"])
        mapping.append((i, column))
    errors += [f"required column {c['column']} is missing" for c in contract if (c["required"] or c["unique"]) and c["column"] not in used]
    return mapping, errors, ignored


def median(values):
    s, half = sorted(values), len(values) // 2
    return s[half] if len(s) % 2 else (s[half - 1] + s[half]) / 2


def check_rows(body, header, mapping, contract, delimiter, file_id):
    keys, rejected, parsed = [c["column"] for c in contract if c["unique"]], [], []
    as_text = lambda v: num(v) if isinstance(v, (int, float)) else "null" if v is None else str(v)
    for line, fields in body:
        if len(fields) != len(header):
            rejected.append({"line": line, "column": "", "value": "", "problem": f"has {len(fields)} fields, the header has {len(header)}"})
            continue
        data, problems = {}, []
        for i, column in mapping:
            value, problem = check(column, fields[i], delimiter)
            if problem: problems.append({"line": line, "column": column["column"], "value": fields[i][:80], "problem": problem})
            else: data[column["column"]] = value
        if problems: rejected += problems
        else: parsed.append((line, data, "|".join(as_text(data[key]).lower() for key in keys) if keys else f"{file_id}:{line}"))
    return parsed, rejected


def run(data):
    file, contract, cfg = data["file"], data["contract"], data["settings"]
    clean = data["text"].removeprefix("\ufeff")
    delimiter = delimiter_of(clean)
    errors = ["the file is not valid UTF-8"] if "\ufffd" in clean else []
    records, unterminated = parse(clean, delimiter)
    if unterminated: errors.append("a quoted field is never closed")
    if not contract: errors.append(f"there is no contract for dataset {file['dataset']}")
    header = records[0] if records else []
    mapping, header_errors, ignored = map_header(header, contract)
    if contract: errors += header_errors
    body = [(i + 2, f) for i, f in enumerate(records[1:]) if any(x.strip() for x in f)]
    if not body: errors.append("the file has no data rows")
    if len(body) > cfg["maxRows"]: errors.append(f"the file has {len(body)} rows, the limit is {cfg['maxRows']}")
    parsed, rejected = ([], []) if errors else check_rows(body, header, mapping, contract, delimiter, file["id"])

    groups, rows = {}, []
    for row in parsed: groups.setdefault(row[2], []).append(row)
    known = {k.lower() for k in data["existingKeys"]}
    for key, copies in groups.items():
        same = all(c[1] == copies[0][1] for c in copies)
        for i, (line, values, _) in enumerate(copies):
            problem = "is already in the table" if key in known else "repeats a key with different values" if not same else f"repeats line {copies[0][0]}" if i else None
            if problem: rejected.append({"line": line, "column": "key", "value": key[:80], "problem": problem})
            else: rows.append({"key": key, "data": values})
    rejected.sort(key=lambda r: r["line"])

    total = len(body)
    bad = total if errors else len({r["line"] for r in rejected})
    pct = rnd(bad / total * 100, 1) if total else 0
    reasons = list(errors)
    if errors: status = "reject"
    elif not rows: status = "reject"; reasons.append("no row passed the checks")
    elif pct > cfg["rejectBadPct"]: status = "reject"; reasons.append(f"{num(pct)}% of rows failed, above {num(cfg['rejectBadPct'])}%")
    else:
        if pct > cfg["maxBadPct"]: reasons.append(f"{num(pct)}% of rows failed, above {num(cfg['maxBadPct'])}%")
        if len(data["previousRows"]) >= 3:
            usual = median(data["previousRows"])
            if total < usual * (1 - cfg["sizeDropPct"] / 100): reasons.append(f"{total} rows against a usual {num(usual)}: the export may be cut off")
        status = "approve" if reasons else "partial" if bad else "clean"
    accepted = [] if status == "reject" else rows
    lines = [f"Line {r['line']}{' ' + r['column'] if r['column'] else ''}: {r['problem']}{' (' + r['value'] + ')' if r['value'] else ''}" for r in rejected[:20]]
    if len(rejected) > 20: lines.append(f"and {len(rejected) - 20} more, listed in the Rejected sheet")
    return {"status": status, "route": status if status in ("reject", "approve") else "load", "totalRows": total, "badRows": bad, "badPct": pct, "reasons": reasons, "rows": accepted,
            "rejected": [{"fileId": file["id"], "fileName": file["name"], **r} for r in rejected], "ignoredColumns": ignored,
            "message": f"{file['name']} ({file['dataset']}): {total} row(s), {len(accepted)} ready to load, {bad} held back.",
            "report": "\n".join([*[f"- {r}" for r in reasons], *lines])}


# Act

def act(k, data, out):
    file, channel = data["file"], k.setting("SLACK_CHANNEL", "#data-imports")

    def record(step, status, loaded, reasons):
        k.sql_write(step, RECORD, [file["id"], file["dataset"], file["md5"], file["name"], status, out["totalRows"], loaded, reasons, data["now"]])

    def quarantine():
        k.sheet_append("Append rejected rows", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Rejected", REJECT_COLUMNS, out["rejected"])

    if out["route"] == "reject":
        record("Record rejection", "rejected", 0, "; ".join(out["reasons"]))
        quarantine()
        k.gmail("Email rejection", file["uploader"], f"Not imported: {file['name']}", f"{out['message']}\nNothing was loaded.\n\n{out['report']}")
        return
    if out["route"] == "approve" and not k.approval("Ask data owner", channel, f"{out['message']}\n\n{out['report']}\n\nLoad the good rows?"):
        record("Record refusal", "refused", 0, "; ".join(out["reasons"]))
        k.gmail("Email refusal", file["uploader"], f"Not imported: {file['name']}", f"{out['message']}\nThe data owner declined the load.\n\n{out['report']}")
        return
    loaded = k.sql_write("Load rows", LOAD, [file["dataset"], file["id"], out["rows"]])
    count = len([r for r in loaded if r.get("record_key") is not None])
    quarantine()
    record("Record import", "loaded", count, "; ".join(out["reasons"]))
    if count != len(out["rows"]):
        k.slack("Alert count mismatch", channel, f":warning: {file['name']}: {len(out['rows'])} rows were sent to {file['dataset']} but {count} were inserted. Another load may have added the same keys.")
    k.slack("Post summary", channel, f"{out['message']} Inserted {count}.")
    held = f"\n\nRows held back. Fix them and upload only those rows:\n{out['report']}" if out["rejected"] else ""
    k.gmail("Email import report", file["uploader"], f"Imported: {file['name']}", f"{out['message']}\nInserted {count} row(s) into {file['dataset']}.{held}")


if __name__ == "__main__":
    main(build_input, run, act)
