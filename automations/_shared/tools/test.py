#!/usr/bin/env python3
"""Prove that the n8n, Python and Rust versions of an automation agree.

Usage: python3 automations/_shared/tools/test.py [slug or category ...] [--no-rust]
For every automation it replays the recorded run in all three versions and checks that they build the same input,
make the same decision for every case, and send the same requests, rows, messages and prompts in the recorded run
and in every scenario.
"""
import json, os, subprocess, sys, tempfile, urllib.parse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import yaml
import build, n8n, n8n_schema

SHARED = Path(__file__).resolve().parent.parent
ROOT = SHARED.parent.parent
KINDS = {"trigger", "fetch", "logic", "decision", "ai", "human", "action", "store"}
ROW = {"bottlenecks": {"before", "after"}, "inputs": {"name", "type", "source", "required"}, "outputs": {"name", "type", "destination"}, "steps": {"name", "kind", "detail", "make", "zapier"},
       "failure_modes": {"what", "handling"}, "sources": {"title", "url", "note"}}
TEXT = ["title", "summary", "problem", "effort", "idempotency", "security", "limits"]

def diff(want, got, at, subset=False):
    if isinstance(want, bool) or isinstance(got, bool) or want is None or got is None: return None if want is got else f"{at}: {want!r} != {got!r}"
    if isinstance(want, (int, float)) and isinstance(got, (int, float)): return None if abs(want - got) <= 1e-9 * max(1, abs(want)) else f"{at}: {want!r} != {got!r}"
    if isinstance(want, dict) and isinstance(got, dict):
        if not subset and set(want) != set(got): return f"{at}: different keys {sorted(set(want) ^ set(got))}"
        return next((d for k in want if (d := diff(want[k], got.get(k), f"{at}.{k}", subset))), None)
    if isinstance(want, list) and isinstance(got, list):
        if len(want) != len(got): return f"{at}: {len(want)} entries != {len(got)}"
        return next((d for i, (a, b) in enumerate(zip(want, got)) if (d := diff(a, b, f"{at}[{i}]", subset))), None)
    if want == got and type(want) is type(got): return None
    a, b = json.dumps(want, ensure_ascii=False), json.dumps(got, ensure_ascii=False)
    i = max(0, next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b))) - 60)
    return f"{at}: ...{a[i:i + 160]} != ...{b[i:i + 160]}"

def call(cmd, **kw):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, timeout=300, check=False, **kw)
    if r.returncode: raise RuntimeError(f"{Path(str(cmd[0])).name} failed: {(r.stderr or r.stdout).strip()[-1800:]}")
    return r.stdout

def empty_keys(o):
    """Keys without a value: an unquoted comma in {a: b, c} cuts the text and leaves the rest as a key."""
    if isinstance(o, dict): return [k for k, v in o.items() if v is None] + [k for v in o.values() for k in empty_keys(v)]
    return [k for v in o for k in empty_keys(v)] if isinstance(o, list) else []

def check_spec(d, s, cases):
    bad = [f"spec.yaml: missing {k}" for k in TEXT if not isinstance(s.get(k), str) or not s[k].strip()]
    for key, fields in ROW.items():
        rows = s.get(key) or []
        if not rows: bad.append(f"spec.yaml: missing {key}")
        bad += [f"spec.yaml: {key}[{i}] lacks {sorted(fields - set(r))}" for i, r in enumerate(rows) if fields - set(r)]
    for key, least in (("tags", 2), ("who", 1), ("setup", 2), ("metrics", 2), ("decision_rules", 3), ("bottlenecks", 2), ("failure_modes", 3), ("sources", 2), ("steps", 6)):
        if len(s.get(key) or []) < least: bad.append(f"spec.yaml: {key} needs at least {least}")
    if s.get("effort") not in ("S", "M", "L"): bad.append("spec.yaml: effort must be S, M or L")
    bad += [f"spec.yaml: unknown step kind {x.get('kind')}" for x in s.get("steps", []) if x.get("kind") not in KINDS]
    bad += [f"spec.yaml: {k!r} has no value; quote text that contains a comma" for k in empty_keys(s)]
    if len(cases) < 3: bad.append("cases.json: needs at least 3 cases")
    for f in [*d.rglob("*.py"), *d.rglob("*.rs"), *d.rglob("*.js"), d / "spec.yaml", d / "n8n/workflow.yaml"]:
        if len(f.read_text().splitlines()) > 500: bad.append(f"{f.name}: over 500 lines")
    return bad

RUST, SEARCH = {}, set()
def rust_libs():
    if not RUST:
        env = {**os.environ, "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_INCREMENTAL": "0"}
        out = call(["cargo", "build", "-q", "-p", "adesk", "--message-format=json"], cwd=SHARED, env=env)
        for m in map(json.loads, out.splitlines()):
            if m.get("reason") == "build-script-executed": SEARCH.update(m["linked_paths"])
            if m.get("reason") != "compiler-artifact": continue
            SEARCH.update(f"dependency={Path(f).parent}" for f in m["filenames"])
            if m["target"]["name"] in ("adesk", "serde", "serde_json"): RUST[m["target"]["name"]] = next(f for f in m["filenames"] if f.endswith(".rlib"))
    return RUST

def request(step, method, url, query, body):
    """One form for a request, whether the query was written in the URL or as parameters."""
    u = urllib.parse.urlsplit(url)
    pairs = urllib.parse.parse_qsl(u.query, keep_blank_values=True) + [tuple(q) for q in query]
    return [step, method, urllib.parse.unquote(f"{u.scheme}://{u.netloc}{u.path}"), sorted(map(list, pairs)), body]

def compare(sim, dumps, kinds, label):
    """Do all versions contact the same services with the same content?"""
    out, contacted, key = [], {}, lambda x: json.dumps(x, sort_keys=True)
    for name, count in sim["runs"].items():
        k = kinds[name]
        if k["external"] and k["type"] not in ("scheduleTrigger", "wait"): contacted[name.removesuffix(" request") if name.removesuffix(" request") in kinds else name] = count
    for lang, got in dumps.items():
        sent = {}
        for x in got["sent"]: sent[x["step"]] = sent.get(x["step"], 0) + 1
        touched = set(got["fetched"]) | set(sent)
        if touched != set(contacted): out.append(f"{lang} and n8n contact different steps: only n8n {sorted(set(contacted) - touched)}, only {lang} {sorted(touched - set(contacted))}")
        # A sheet append is one request with many rows in code and one item per row in n8n.
        for step, n in sent.items():
            if step in contacted and kinds[step]["type"] not in ("googleSheets", "postgres") and n != contacted[step]: out.append(f"{lang} sends {step} {n} time(s), n8n {contacted[step]}")
    py = dumps["Python"]
    is_http = lambda x: kinds.get(x["step"], {}).get("type") == "httpRequest"
    theirs = {
        "messages": [[x["step"], f"{x['url']} {x['body']['subject']}" if x["method"] == "GMAIL" else "", x["body"]["text"]] for x in py["sent"] if x["method"] == "GMAIL" or x["url"].endswith("/chat.postMessage")],
        "http": [request(x["step"], x["method"], x["url"], [], x["body"]) for x in [*py["calls"], *py["sent"]] if "url" in x and is_http(x)],
        "sheets": [[x["step"], r] for x in py["sent"] for r in x.get("rows", [])],
        "claude": [[x["step"], x["system"], x["prompt"], x["schema"]] for x in py["calls"] if "prompt" in x]}
    ours = {**{k: sim[k] for k in ("messages", "sheets", "claude")}, "http": [request(*x) for x in sim["http"]]}
    ours["sheets"] = [x for x in ours["sheets"] if any(x[0] == t[0] for t in theirs["sheets"])]
    for k in ours:
        a, b = sorted(ours[k], key=key), sorted(theirs[k], key=key)
        if k == "http":
            opaque = {x[0] for x in a if x[4] == "not compared"}
            a, b = ([[*x[:4], None] if x[0] in opaque else x for x in side] for side in (a, b))
        # 120 and 120.0 sort differently, so keep the order of the steps when sorting does not line up.
        if e := diff(a, b, k):
            if diff(sorted(ours[k], key=lambda x: x[0]), sorted(theirs[k], key=lambda x: x[0]), k): out.append(f"n8n against Python: {e}")
    if "Rust" in dumps:
        for k in ("sent", "calls"):
            if e := diff(py[k], dumps["Rust"][k], k): out.append(f"Python and Rust differ: {e}")
    return [f"{label}: {e}" for e in out]

def test(d, rust=True):
    slug, problems = d.name, []
    try:
        build.build_one(d)
        spec, graph, cases = yaml.safe_load((d / "spec.yaml").read_text()), yaml.safe_load((d / "n8n/workflow.yaml").read_text()), json.loads((d / "cases.json").read_text())
        problems += check_spec(d, spec, cases)
        for node in json.loads((d / "n8n/workflow.json").read_text())["nodes"]:
            kind = node["type"].split(".")[-1]
            if kind != "stickyNote": problems += [f"n8n {node['name']}: {e}" for e in n8n_schema.check(kind, node["parameters"])]
        problems += [f"n8n {n['name']}: name the switch branches with labels" for n in graph["nodes"] if n["type"] == "switch" and not n.get("labels") and "indexOf" not in str(n.get("route"))]
        if any(n["type"] == "respondToWebhook" for n in graph["nodes"]) and not any(n["type"] == "webhook" and n["params"].get("responseMode") == "responseNode" for n in graph["nodes"]):
            problems.append("n8n: respondToWebhook needs responseMode: responseNode on the webhook")
        names = {n["name"] for n in n8n.expand(graph["nodes"])}
        if len(names) < 20: problems.append(f"n8n: {len(names)} nodes; an automation here has at least 20 that do real work")
        if len({n.get("section") for n in graph["nodes"]} - {None}) < 3: problems.append("n8n: group the nodes into at least 3 sections")
        problems += [f"fixtures.json: no node named {k}" for k in json.loads((d / "fixtures.json").read_text()) if k not in names]

        sim = json.loads(call(["node", SHARED / "tools/n8n-sim.js", d]))
        problems += [f"n8n {p}" for p in sim["problems"]]
        js = json.loads(call(["node", "-e", "const p=process.argv[1];const r=require(p+'/n8n/logic.js');console.log(JSON.stringify(require(p+'/cases.json').map(c=>{const b=JSON.stringify(c.input);const o=r(c.input);if(JSON.stringify(c.input)!==b)throw new Error('logic changes its input');return o})))", str(d)]))
        for c, out in zip(cases, js):
            if e := diff(c["expect"], out, "output", subset=True): problems.append(f"JavaScript, case {c['name']!r}: {e}")
        if len(sim["logic"]) != 1: problems.append(f"n8n: the logic node ran {len(sim['logic'])} times in the recorded run, expected once")
        elif e := diff(cases[0]["input"], sim["logic"][0]["input"], "input"): problems.append(f"n8n: recorded data does not produce cases[0].input: {e}")
        if any(n["type"] == "claude" for n in graph["nodes"]):
            asks = {n["name"] for n in graph["nodes"] if n["type"] == "claude"}
            if not any(isinstance(x["pins"].get(a), dict) and "error" in x["pins"][a] or isinstance(x["pins"].get(a), list) and any("error" in v for v in x["pins"][a]) for x in sim["scenarios"] for a in asks):
                problems.append('n8n/scenarios.json: add a scenario in which the Claude step answers {"error": "..."}; it must reach a person')

        with tempfile.TemporaryDirectory() as tmp:
            programs = {"Python": [sys.executable, d / "python/main.py"]}
            if rust:
                libs, exe = rust_libs(), Path(tmp) / "app"
                call(["rustc", "--edition", "2021", "-D", "warnings", "-C", "debuginfo=0", "-C", "strip=symbols", "--crate-name", "app", d / "rust/main.rs", "-o", exe, *[x for p in sorted(SEARCH) for x in ("-L", p)],
                      *[x for n, p in libs.items() for x in ("--extern", f"{n}={p}")]])
                programs["Rust"] = [exe]
            dumps = {lang: json.loads(call([*cmd, "--dump"])) for lang, cmd in programs.items()}
            for lang, got in dumps.items():
                if e := diff(cases[0]["input"], got["input"], "input"): problems.append(f"{lang}: recorded data does not produce cases[0].input: {e}")
                for c, x, y in zip(cases, js, got["cases"]):
                    if e := diff(x, y, "output"): problems.append(f"{lang} disagrees with JavaScript, case {c['name']!r}: {e}")
            if not dumps["Python"]["sent"]: problems.append("the recorded run sends nothing; make case 0 a run that acts")
            problems += compare(sim, dumps, sim["kinds"], "recorded run")
            fixtures = json.loads((d / "fixtures.json").read_text())
            for i, s in enumerate(sim["scenarios"]):
                f = Path(tmp) / f"{i}.json"
                f.write_text(json.dumps({**fixtures, **s["pins"]}))
                try: problems += compare(s, {lang: json.loads(call([*cmd, "--dump", "--fixtures", f])) for lang, cmd in programs.items()}, sim["kinds"], f"scenario {s['name']}")
                except (RuntimeError, KeyError, ValueError, TypeError) as e: problems.append(f"scenario {s['name']}: {e}")
    except Exception as e:  # pylint: disable=broad-exception-caught  # one broken folder must not hide the others
        problems.append(f"{type(e).__name__}: {e}")
    return slug, problems

def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    rust = "--no-rust" not in sys.argv
    dirs = [d for d in build.folders() if not args or d.name in args or d.parent.name in args]
    if not dirs: sys.exit("No automation matches")
    if rust: rust_libs()
    failed = 0
    with ThreadPoolExecutor(min(4, os.cpu_count() or 1)) as pool:
        for slug, problems in pool.map(lambda d: test(d, rust), dirs):
            if problems: failed += 1; print(f"FAIL {slug}"); print(*(f"  - {p}" for p in problems), sep="\n")
            elif len(dirs) < 30: print(f"ok   {slug}")
    print(f"{len(dirs) - failed} of {len(dirs)} automations agree in n8n, Python{' and Rust' if rust else ''}")
    sys.exit(bool(failed))

if __name__ == "__main__": main()
