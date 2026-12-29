#!/usr/bin/env python3
"""Generate README.md, flow.svg and n8n/workflow.json for every automation, plus the catalogue and Cargo.toml.

Usage: python3 automations/_shared/tools/build.py     Edit the sources in each folder, never the generated files.
"""
import json, re, subprocess, sys
from pathlib import Path
import yaml
from flow import render, render_graph
from n8n import expand, workflow, INTERNAL

SHARED = Path(__file__).resolve().parent.parent
ROOT = SHARED.parent.parent
CATS = yaml.safe_load((SHARED / "tools/categories.yaml").read_text())
EFFORT = {"S": "about a day", "M": "a few days", "L": "a week or more"}

flat = lambda s: re.sub(r"\s+", " ", str(s if s is not None else "")).strip()
cell = lambda s: flat(s).replace("|", "\\|")
table = lambda head, rows: "\n".join(["| " + " | ".join(head) + " |", "|" + " --- |" * len(head)] + ["| " + " | ".join(cell(c) for c in r) + " |" for r in rows])
bullets = lambda xs: "\n".join(f"- {flat(x)}" for x in xs)
dump = lambda o: json.dumps(o, indent=2, ensure_ascii=False)
folders = lambda: [d for c in CATS for d in sorted((ROOT / "automations" / c).glob("*/")) if (d / "spec.yaml").exists()]

def clip(text, lines):
    rows = text.split("\n")
    return text if len(rows) <= lines else "\n".join(rows[:lines]) + f"\n... {len(rows) - lines} more lines in cases.json"

def secrets(d):
    """Environment variables the live Python run reads: keys from the code, settings from the code and a recorded run."""
    src = (d / "python/main.py").read_text()
    names = {n for a in re.findall(r"""["']((?:bearer|header|basic):[\w:-]+)["']""", src) for n in a.split(":")[1:] if n.isupper()}
    for call, name in (("k.slack(", "SLACK_BOT_TOKEN"), ("k.approval(", "SLACK_BOT_TOKEN"), ("k.gmail(", "GOOGLE_ACCESS_TOKEN"), ("k.sheet_", "GOOGLE_ACCESS_TOKEN"), ("k.sql_", "DATABASE_URL"), ("k.claude(", "ANTHROPIC_API_KEY")):
        if call in src: names.add(name)
    names |= set(re.findall(r"""os\.environ(?:\.get\(|\[)\s*["'](\w+)""", src))
    r = subprocess.run([sys.executable, d / "python/main.py", "--dump"], capture_output=True, text=True, check=False)
    if r.returncode: raise RuntimeError(f"python/main.py: {r.stderr[-900:]}")
    read = set(json.loads(r.stdout).get("settings", [])) | set(re.findall(r"""k\.setting\(\s*["'](\w+)""", src))
    return sorted(names), sorted(read - names), "k.event(" in src, "k.claude(" in src

def readme(d, s, graph, sample, output):
    slug, cat = d.name, d.parent.name
    keys, settings, event, ai = secrets(d)
    feature = " --features claude" if ai else ""
    ev = " --event event.json" if event else ""
    nodes = [n for n in expand(graph["nodes"])]
    parts = [
        f"# {s['title']}", s["summary"], f"![Flow of {s['title']}: inputs, steps, outputs and the bottlenecks removed](flow.svg)",
        f"**Category:** [{CATS[cat]['title']}](../README.md) · **Trigger:** {s['trigger']['type']} · **Effort to adopt:** {EFFORT[s['effort']]} · **Tags:** {', '.join(s['tags'])}",
        table(["Version", "File", "Try it on recorded data"], [("n8n", "[`n8n/workflow.json`](n8n/workflow.json)", "Import it and press **Execute workflow**"), ("Python", "[`python/main.py`](python/main.py)", f"`python3 automations/{cat}/{slug}/python/main.py`"), ("Rust", "[`rust/main.rs`](rust/main.rs)", f"`cargo run --manifest-path automations/_shared/Cargo.toml --bin {slug}`")]),
        "All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.",
        "## The problem", flat(s["problem"]), "**Who it helps:** " + ", ".join(s["who"]) + ".",
        "## Bottlenecks it removes", table(["Before", "After"], [(b["before"], b["after"]) for b in s["bottlenecks"]]),
        "## How it works", f"**Trigger.** {flat(s['trigger']['detail'])}",
        "\n".join(f"{n}. **{x['name']}** ({x['kind']}). {flat(x['detail'])}" for n, x in enumerate(s["steps"], 1)),
        "### Decision rules", bullets(s["decision_rules"]),
        "## Inputs", table(["Field", "Type", "Source", "Required", "Notes"], [(f"`{i['name']}`", i["type"], i["source"], "yes" if i["required"] else "no", i.get("notes", "")) for i in s["inputs"]]),
        "## Outputs", table(["Field", "Type", "Goes to", "Notes"], [(f"`{o['name']}`", o["type"], o["destination"], o.get("notes", "")) for o in s["outputs"]]),
        "### Example", f"{sample['name']}.", "<details><summary>Input</summary>\n\n```json\n" + clip(dump(sample["input"]), 70) + "\n```\n\n</details>", "<details open><summary>Output</summary>\n\n```json\n" + clip(dump(output), 50) + "\n```\n\n</details>",
    ]
    if s.get("ai"): parts += ["## The AI step", flat(s["ai"]["role"]), "**Guardrail:** " + flat(s["ai"]["guardrail"])]
    parts += [
        "## Set it up", "\n".join(f"{n}. {flat(x)}" for n, x in enumerate(s["setup"], 1)),
        "### n8n", f"The workflow has {len(nodes)} nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.",
        "![Every node and branch of the n8n workflow](n8n/graph.svg)",
        "<details><summary>All nodes</summary>\n\n" + table(["Node", "Type", "Talks to a service"], [(n["name"], "code (logic.js)" if n["type"] == "logic" else n["type"], "no" if n["type"] in INTERNAL | {"logic", "scheduleTrigger", "wait"} else "yes") for n in nodes]) + "\n\n</details>",
        "### Python and Rust", "\n".join(filter(None, [f"Set {', '.join(f'`{k}`' for k in keys)} in the environment." if keys else "", f"Optional settings: {', '.join(f'`{k}`' for k in settings)}." if settings else "", "Pass the triggering event as a JSON file, or `-` for stdin." if event else ""])),
        f"```bash\npython3 automations/{cat}/{slug}/python/main.py --live{ev}\n```", f"```bash\ncargo run --release --manifest-path automations/_shared/Cargo.toml{feature} --bin {slug} -- --live{ev}\n```",
        "### Make, Zapier and others", "Run `python3 automations/_shared/tools/serve.py` and call `POST /run/" + slug + "` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.",
        table(["Step", "Make", "Zapier"], [(x["name"], x["make"], x["zapier"]) for x in s["steps"]]),
        "## When it goes wrong", table(["Failure", "Handling"], [(f["what"], f["handling"]) for f in s["failure_modes"]]),
        "**Running it twice.** " + flat(s["idempotency"]), "**Security and privacy.** " + flat(s["security"]), "**Limits.** " + flat(s["limits"]),
        "## Measure it", bullets(s["metrics"]), "## Sources", "\n".join(f"- [{x['title']}]({x['url']}). {flat(x['note']).rstrip('.')}." for x in s["sources"]),
    ]
    return "\n\n".join(p for p in parts if p) + "\n"

def build_one(d):
    load = lambda f: (d / f).read_text()
    s, graph, fixtures, cases = yaml.safe_load(load("spec.yaml")), yaml.safe_load(load("n8n/workflow.yaml")), json.loads(load("fixtures.json")), json.loads(load("cases.json"))
    out = subprocess.run(["node", "-e", "console.log(JSON.stringify(require(process.argv[1]+'/n8n/logic.js')(require(process.argv[1]+'/cases.json')[0].input)))", str(d)], capture_output=True, text=True, check=False)
    if out.returncode: raise RuntimeError(f"logic.js: {out.stderr[-900:]}")
    (d / "flow.svg").write_text(render(s, CATS[d.parent.name]["title"]))
    wf = workflow(s, d.name, graph, load("n8n/logic.js"), fixtures)
    (d / "n8n/workflow.json").write_text(dump(wf) + "\n")
    (d / "n8n/graph.svg").write_text(render_graph(s, wf))
    (d / "README.md").write_text(readme(d, s, graph, cases[0], json.loads(out.stdout)))
    services = sorted({n["type"] for n in graph["nodes"]} - INTERNAL - {"logic", "scheduleTrigger", "wait"})
    return {"slug": d.name, "category": d.parent.name, "title": s["title"], "summary": flat(s["summary"]), "trigger": s["trigger"]["type"], "effort": s["effort"], "tags": s["tags"], "n8nNodes": services, "path": f"automations/{d.parent.name}/{d.name}"}

def main():
    catalogue = [build_one(d) for d in folders()]
    (SHARED / "catalog.json").write_text(dump(catalogue) + "\n")
    toc, overview = [], []
    for cat, c in CATS.items():
        rows = [x for x in catalogue if x["category"] == cat]
        if not rows: continue
        (ROOT / "automations" / cat / "README.md").write_text(f"# {c['title']}\n\n{c['about']}\n\n" + table(["Automation", "What it does", "Trigger"], [(f"[{x['title']}]({x['slug']}/)", x["summary"], x["trigger"]) for x in rows]) + "\n")
        overview.append((f"[{c['title']}](automations/{cat}/)", len(rows), c["about"]))
        toc.append(f"<details>\n<summary><b>{c['title']}</b> ({len(rows)})</summary>\n\n" + table(["Automation", "What it does"], [(f"[{x['title']}]({x['path']}/)", x["summary"]) for x in rows]) + "\n\n</details>")
    bins = "".join(f'\n[[bin]]\nname = "{x["slug"]}"\npath = "../{x["category"]}/{x["slug"]}/rust/main.rs"\n' for x in catalogue)
    (SHARED / "Cargo.toml").write_text(f'# The [[bin]] list is generated by tools/build.py.\n[workspace]\nmembers = ["kit/rust"]\n\n[package]\nname = "automation-desk"\nversion = "0.1.0"\nedition = "2021"\nlicense = "Apache-2.0"\npublish = false\nautobins = false\n\n[features]\nclaude = ["adesk/claude"]\n\n[dependencies]\nadesk = {{ path = "kit/rust" }}\nserde = {{ version = "1", features = ["derive"] }}\nserde_json = "1"\n{bins}')
    top = ROOT / "README.md"
    if top.exists():
        t = top.read_text()
        for name, body in (("categories", table(["Category", "Automations", "Covers"], overview)), ("catalogue", "\n\n".join(toc))):
            t = re.sub(rf"(<!-- {name}:start -->).*(<!-- {name}:end -->)", lambda m, body=body: f"{m[1]}\n\n{body}\n\n{m[2]}", t, flags=re.S)
        top.write_text(re.sub(r"(<!-- count -->)\d*", lambda m: m[1] + str(len(catalogue)), t))
    print("built", len(catalogue))

if __name__ == "__main__": main()
