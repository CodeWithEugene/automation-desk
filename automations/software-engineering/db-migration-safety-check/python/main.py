"""Database migration safety check for pull requests. See ../README.md."""
import re
import sys
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main

GH = "bearer:GITHUB_TOKEN"
COLUMNS = ["at", "pr", "sha", "decision", "rules"]
TABLE_SQL = ("SELECT lower(CASE WHEN n.nspname = 'public' THEN c.relname ELSE n.nspname || '.' || c.relname END) AS name, c.reltuples::bigint AS rows "
             "FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'm') AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast') ORDER BY 1")
INDEX_SQL = ("SELECT lower(CASE WHEN schemaname = 'public' THEN indexname ELSE schemaname || '.' || indexname END) AS index, "
             "lower(CASE WHEN schemaname = 'public' THEN tablename ELSE schemaname || '.' || tablename END) AS table "
             "FROM pg_indexes WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1")
VOLATILE = ["random", "clock_timestamp", "gen_random_uuid", "uuid_generate_v4", "nextval", "timeofday"]
RULES = {
    "edited-migration": ("breaking", "a migration that already exists was changed or removed, so databases that ran it will differ", "add a new migration instead"),
    "concurrently-in-transaction": ("breaking", "CONCURRENTLY cannot run inside a transaction", "run it outside BEGIN and COMMIT"),
    "drop-table": ("breaking", "dropping a table destroys its data", "stop all reads and writes first and keep a backup"),
    "drop-column": ("breaking", "dropping a column destroys data and breaks running code that selects it", "remove the code first, drop in a later release"),
    "rename": ("breaking", "running code still uses the old name", "add the new name, move the code, then remove the old one"),
    "truncate": ("breaking", "TRUNCATE destroys every row", "delete in batches, or confirm the data is disposable"),
    "write-without-where": ("lock", "an UPDATE or DELETE without WHERE rewrites the whole table in one transaction", "work in batches with a WHERE clause"),
    "index-not-concurrent": ("lock", "building an index blocks writes until it finishes", "use CREATE INDEX CONCURRENTLY"),
    "drop-index-not-concurrent": ("lock", "dropping an index takes an exclusive lock", "use DROP INDEX CONCURRENTLY"),
    "required-column": ("breaking", "NOT NULL without a default fails when rows exist and breaks old inserts", "add it nullable, backfill, then enforce"),
    "volatile-default": ("lock", "a volatile default rewrites the table under an exclusive lock", "add the column without a default, then backfill in batches"),
    "type-change": ("lock", "changing a type usually rewrites the table and its indexes under an exclusive lock", "add a new column and backfill"),
    "set-not-null": ("lock", "SET NOT NULL scans the table under an exclusive lock", "add CHECK (col IS NOT NULL) NOT VALID, VALIDATE it, then SET NOT NULL"),
    "constraint-without-not-valid": ("lock", "adding the constraint scans the table while blocking writes", "add it NOT VALID, then VALIDATE CONSTRAINT"),
    "unique-without-index": ("lock", "the index is built while the table is locked", "CREATE UNIQUE INDEX CONCURRENTLY, then ADD CONSTRAINT USING INDEX"),
    "full-rewrite": ("lock", "VACUUM FULL, CLUSTER and plain REINDEX lock the table while rewriting it", "use REINDEX CONCURRENTLY or an online repack tool"),
}
# One token of SQL: a comment, a string, a dollar-quoted body, a quoted name, punctuation, space or a run of anything else.
TOKEN = re.compile(r"""(?P<comment>--[^\n]*\n?|/\*.*?(?:\*/|\Z))|(?P<string>'[^']*(?:'|\Z)|(?P<tag>\$[A-Za-z_]*\$).*?(?:(?P=tag)|\Z))|(?P<quoted>"[^"]*(?:"|\Z))"""
                   r"""|(?P<end>;)|(?P<punct>[(),])|(?P<space>\s+)|(?P<word>(?:(?!--|/\*|\$[A-Za-z_]*\$)[^'";(),\s])+)""", re.DOTALL)


# Collect

def api(k, repo): return f"{k.setting('GITHUB_API', 'https://api.github.com')}/repos/{repo}"
def status(k, step, repo, sha, state, description):
    k.send(step, "POST", f"{api(k, repo)}/statuses/{sha}", {"state": state, "context": "migration-safety", "description": description}, auth=GH)


def build_input(k):
    body = k.event("Pull request webhook")
    pr = body.get("pull_request") or {}
    if body.get("action") not in ("opened", "synchronize", "reopened", "ready_for_review") or pr.get("draft") or pr.get("state") == "closed": k.stop("Nothing to check for this event")
    repo, number, sha = body["repository"]["full_name"], pr["number"], pr["head"]["sha"]
    changed = k.fetch("List changed files", "GET", f"{api(k, repo)}/pulls/{number}/files", query={"per_page": "100"}, auth=GH)
    folder = k.setting("MIGRATIONS_PATH", "db/migrations/")
    wanted = [f for f in changed if str(f["filename"]).startswith(folder) and f["filename"].endswith(".sql")]
    if not wanted:
        status(k, "Pass pull requests without migrations", repo, sha, "success", "No migrations changed.")
        k.stop("No migrations changed")
    files = []
    for i, f in enumerate(wanted):
        answer = k.fetch("Fetch migration", "GET", f"{api(k, repo)}/contents/{quote(f['filename'])}", query={"ref": sha}, headers={"accept": "application/vnd.github.raw+json"}, auth=GH, item=i, soft=True)
        sql = answer.get("data") if isinstance(answer.get("data"), str) else None
        # A removed file has nothing to read. Any other unreadable file stops the run.
        if sql is None and f["status"] != "removed": raise RuntimeError(f"Could not read {f['filename']}")
        files.append({"path": f["filename"], "status": f["status"], "sql": sql})
    tables = k.sql_rows("Read table sizes", TABLE_SQL)
    indexes = k.sql_rows("Read index owners", INDEX_SQL)
    earlier = k.sheet_rows("Read earlier decisions", k.setting("SHEET_ID", "YOUR_SHEET_ID"), "Checks")
    return {"now": k.now(), "pr": {"repo": repo, "number": number, "sha": sha}, "settings": {"smallRows": k.setting("SMALL_ROWS", 10000)}, "files": files,
            "tables": tables, "indexes": indexes, "approved": any(r.get("sha") == sha and r.get("decision") == "approved" for r in earlier)}


# Decide

def statements(sql):
    """Statements as lower-case tokens. Comments vanish and string bodies become ' so that no text inside them is read as SQL."""
    out, tokens, word, line, start = [], [], "", 1, 1
    def push(token):
        nonlocal start
        if not tokens: start = line
        tokens.append(token)
    for m in TOKEN.finditer(sql):
        kind, text = m.lastgroup, m.group()
        if kind == "word": word += text
        elif kind == "quoted": word += text[1:].removesuffix('"')
        else:
            if word: push(word.lower()); word = ""
            if kind == "string": push("'")
            elif kind == "punct": push(text)
            elif kind == "end" and tokens: out.append({"line": start, "tokens": tokens}); tokens = []
        line += text.count("\n")
    if word: push(word.lower())
    if tokens: out.append({"line": start, "tokens": tokens})
    return out


def has(t, *seq): return any(t[i:i + len(seq)] == list(seq) for i in range(len(t)))
def table(name): return (name or "").removeprefix("public.")


def after(t, *skip):
    """The first name after the keywords, skipping IF [NOT] EXISTS and ONLY."""
    return table(next((w for w in t if w not in ("if", "not", "exists", "only", *skip)), None))


def actions(t):
    """ALTER TABLE takes several actions separated by commas outside parentheses."""
    parts, depth = [[]], 0
    for w in t:
        depth += (w == "(") - (w == ")")
        if w == "," and depth == 0: parts.append([])
        else: parts[-1].append(w)
    return parts


def alter_rules(a):
    """Rules broken by one action of ALTER TABLE."""
    first, second = (a + ["", ""])[:2]
    if first == "rename": return ["rename"]
    found = []
    if first == "add" and second in ("constraint", "foreign", "check", "unique", "primary"):
        if ("references" in a or "check" in a) and not has(a, "not", "valid"): found.append("constraint-without-not-valid")
        if ("unique" in a or "primary" in a) and not has(a, "using", "index"): found.append("unique-without-index")
    elif first == "add":
        if has(a, "not", "null") and "default" not in a and "generated" not in a: found.append("required-column")
        value = a[a.index("default") + 1:] if "default" in a else []
        if any(w in VOLATILE for w in value) or any(w in ("serial", "bigserial") for w in a): found.append("volatile-default")
        if "unique" in a or "primary" in a: found.append("unique-without-index")
    elif first == "drop" and second not in ("constraint", "default", "not"): found.append("drop-column")
    elif first == "alter":
        if has(a, "set", "not", "null"): found.append("set-not-null")
        elif "type" in a: found.append("type-change")
    return found


def inspect(t, in_transaction, indexes):
    """Rules that apply to one statement, as (rule, table name or None)."""
    found = []
    first = t[0]
    head = f"{first} {t[1] if len(t) > 1 else ''}"
    if "concurrently" in t and in_transaction: found.append(("concurrently-in-transaction", None))
    if head == "create index" or (head == "create unique" and t[2:3] == ["index"]):
        if "concurrently" not in t: found.append(("index-not-concurrent", after(t[t.index("on") + 1 if "on" in t else 0:])))
    elif head == "drop index":
        if "concurrently" not in t: found.append(("drop-index-not-concurrent", indexes.get(after(t[2:]), after(t[2:]))))
    elif head == "drop table": found.append(("drop-table", after(t[2:])))
    elif first == "truncate": found.append(("truncate", after(t[1:], "table")))
    elif (first == "update" or head == "delete from") and "where" not in t: found.append(("write-without-where", after(t[1 if first == "update" else 2:])))
    elif (first == "vacuum" and "full" in t) or first == "cluster" or (first == "reindex" and "concurrently" not in t):
        found.append(("full-rewrite", table(t[-1]) if len(t) > 1 else None))
    elif head == "alter table":
        i = 2
        while i < len(t) and t[i] in ("if", "exists", "only"): i += 1
        name = table(t[i] if i < len(t) else None)
        found += [(rule, name) for action in actions(t[i + 1:]) for rule in alter_rules(action)]
    return found


def lint(file, rows, created, indexes, small):
    findings = []
    size_of = lambda name: rows[name] if name in rows and rows[name] >= 0 else None

    def report(rule, name, line):
        kind, why, fix = RULES[rule]
        # A table made in this pull request has no rows and no readers yet.
        if name and name in created: return
        size = size_of(name) if name else None
        # Locks on a small table are over in moments. Lost data and broken code do not depend on size.
        level = "warning" if kind == "lock" and size is not None and size < small else "blocking"
        findings.append({"file": file["path"], "line": line, "rule": rule, "table": name, "rows": size, "level": level, "why": why, "fix": fix})

    if file["status"] != "added": report("edited-migration", None, 1)
    in_transaction, timeout = False, False
    for s in file["list"]:
        t, line = s["tokens"], s["line"]
        if t[0] == "begin" or has(t, "start", "transaction"): in_transaction = True
        if t[0] == "commit": in_transaction = False
        if t[0] == "set" and any(w == "lock_timeout" or w.startswith("lock_timeout=") for w in t): timeout = True
        found = inspect(t, in_transaction, indexes)
        for rule, name in found: report(rule, name, line)
        locked = None
        if t[:2] == ["alter", "table"]: locked = found[0][1] if found and found[0][1] is not None else table(t[2] if len(t) > 2 else None)
        size = size_of(locked) if locked else None
        if locked and not timeout and locked not in created and not (size is not None and size < small):
            findings.append({"file": file["path"], "line": line, "rule": "no-lock-timeout", "table": locked, "rows": size, "level": "warning",
                             "why": "waiting for the lock makes every later query on the table queue behind it", "fix": "start with SET lock_timeout = '5s'"})
    return findings


def run(data):
    pr, files = data["pr"], data["files"]
    rows = {t["name"]: t["rows"] for t in data["tables"]}
    indexes = {i["index"]: i["table"] for i in data["indexes"]}
    parsed = [{**f, "list": [] if f["sql"] is None else statements(f["sql"])} for f in files]
    created = {after(s["tokens"][s["tokens"].index("table") + 1:]) for f in parsed for s in f["list"] if has(s["tokens"], "create", "table")}
    findings = [x for f in parsed for x in lint(f, rows, created, indexes, data["settings"]["smallRows"])]
    blocking = sum(1 for f in findings if f["level"] == "blocking")
    warnings = len(findings) - blocking
    verdict = ("approved" if data["approved"] else "blocked") if blocking else "warn" if warnings else "clean"
    if verdict == "approved": description = f"Approved by a database reviewer despite {blocking} blocking finding(s)."
    elif blocking: description = f"{blocking} blocking and {warnings} other finding(s). A database reviewer must approve."
    elif warnings: description = f"{warnings} warning(s), nothing blocking."
    else: description = f"{len(files)} migration(s), no risky statements found."
    size = lambda f: "" if f["table"] is None else f" on `{f['table']}` ({'size unknown' if f['rows'] is None else 'about ' + str(f['rows']) + ' rows'})"
    listed = "\n".join(f"- {'**Blocking**' if f['level'] == 'blocking' else 'Warning'} `{f['file']}` line {f['line']}, {f['rule']}{size(f)}: {f['why']}. Instead: {f['fix']}." for f in findings)
    return {"repo": pr["repo"], "number": pr["number"], "sha": pr["sha"], "verdict": verdict, "state": "failure" if verdict == "blocked" else "success",
            "description": description, "findings": findings, "blocking": blocking, "warnings": warnings,
            "comment": f"**Migration check:** {description}\n{listed}" if findings else ""}


# Act

def act(k, data, out):
    repo, sha, sheet = out["repo"], out["sha"], k.setting("SHEET_ID", "YOUR_SHEET_ID")
    comments = f"{api(k, repo)}/issues/{out['number']}/comments"
    row = {"at": data["now"], "pr": f"{repo}#{out['number']}", "sha": sha}
    status(k, "Set commit status", repo, sha, out["state"], out["description"])
    if out["comment"]: k.send("Comment findings", "POST", comments, {"body": out["comment"]}, auth=GH)
    k.sheet_append("Log check", sheet, "Checks", COLUMNS, [{**row, "decision": out["verdict"], "rules": ", ".join(f["rule"] for f in out["findings"])}])
    if out["verdict"] != "blocked": return
    question = f"{repo}#{out['number']}\n{out['comment']}\n\nAllow this migration to merge?"
    if k.approval("Ask a database reviewer", k.setting("DBA_CHANNEL", "#database"), question):
        status(k, "Mark approved", repo, sha, "success", "Approved by a database reviewer.")
        k.sheet_append("Remember the approval", sheet, "Checks", COLUMNS, [{**row, "decision": "approved"}])
    else:
        k.send("Tell the author", "POST", comments, {"body": "The database review did not approve this migration. Please change it as described above and push again."}, auth=GH)


if __name__ == "__main__":
    main(build_input, run, act)
