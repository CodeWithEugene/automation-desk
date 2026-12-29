#!/usr/bin/env python3
"""Run every generated workflow on a real n8n and compare the result with the tests.

run [SLUG ...]              do everything below in Docker, on this machine, for all or the named automations
prepare OUT_DIR             write importable copies in which each pinned node returns its recorded data
check OUT_DIR SNAPSHOT_DIR  read the results of `n8n executeBatch --snapshot` and compare them

The CLI ignores pinned data, so a pinned node becomes a Code node with the same name that returns it.
Node parameters of the pinned nodes are therefore not exercised here; tools/test.py checks those.
"""
import json, subprocess, sys, tempfile
from pathlib import Path
import build

SHARED = Path(__file__).resolve().parent.parent
ROOT = SHARED.parent.parent
START = "Start (test)"
IMAGE = "docker.n8n.io/n8nio/n8n:2.50.19"


def prepare(out, only=()):
    out.mkdir(parents=True, exist_ok=True)
    (out / "workflows").mkdir(exist_ok=True)
    ids = {}
    for i, d in enumerate([d for d in build.folders() if not only or d.name in only], 1):
        wf = json.loads((d / "n8n/workflow.json").read_text())
        now = json.loads((d / "cases.json").read_text())[0]["input"]["now"]
        targets = {t["node"] for c in wf["connections"].values() for port in c["main"] for t in port}
        first = next(n["name"] for n in wf["nodes"] if n["name"] not in targets and not n["type"].endswith("stickyNote"))
        nodes = [{"id": "start", "name": START, "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1, "position": [-400, 0], "parameters": {}}]
        for n in wf["nodes"]:
            if n["type"].endswith("stickyNote"): continue
            n.pop("credentials", None); n.pop("webhookId", None)
            if n["name"] in wf["pinData"]:
                n.update(type="n8n-nodes-base.code", typeVersion=2, parameters={"jsCode": f"return {json.dumps(wf['pinData'][n['name']])};"})
            elif n["type"].endswith(".respondToWebhook"): n.update(type="n8n-nodes-base.noOp", typeVersion=1, parameters={})  # it needs a real webhook call
            elif "jsCode" in n["parameters"]:
                n["parameters"]["jsCode"] = n["parameters"]["jsCode"].replace("new Date().toISOString()", json.dumps(now))
            nodes.append(n)
        wf.update(id=f"adesk{i:04}", nodes=nodes, pinData={}, active=False)
        wf["connections"][START] = {"main": [[{"node": first, "type": "main", "index": 0}]]}
        (out / "workflows" / f"{wf['id']}.json").write_text(json.dumps(wf))
        ids[wf["id"]] = str(d.relative_to(ROOT))
    (out / "ids.json").write_text(json.dumps(ids))
    (out / "ids.txt").write_text(",".join(ids))
    print("prepared", len(ids))


def run_data(result):
    """The snapshot layout differs between n8n releases; find the node results wherever they are."""
    if isinstance(result, dict):
        if isinstance(result.get("runData"), dict): return result["runData"]
        return next((r for v in result.values() if (r := run_data(v)) is not None), None)


def check(out, snapshots):
    failed, ids = 0, json.loads((out / "ids.json").read_text())
    for wid, path in ids.items():
        d, problems = ROOT / path, []
        file = snapshots / f"{wid}-snapshot.json"
        runs = run_data(json.loads(file.read_text())) if file.exists() else None
        if runs is None: problems.append("n8n returned no result")
        else:
            problems += [f"{name}: {(r.get('error') or {}).get('message')}" for name, rs in runs.items() for r in rs if r.get("error")]
            sim = json.loads(subprocess.run(["node", SHARED / "tools/n8n-sim.js", d], capture_output=True, text=True, check=True).stdout)
            want, got = set(sim["runs"]), set(runs) - {START}
            if want != got: problems.append(f"expected but not run {sorted(want - got)}, run but not expected {sorted(got - want)}")
            wf = json.loads((d / "n8n/workflow.json").read_text())
            logic = next(n["name"] for n in wf["nodes"] if "Same code as n8n/logic.js" in n["parameters"].get("jsCode", ""))
            js = subprocess.run(["node", "-e", "const p=process.argv[1];console.log(JSON.stringify(require(p+'/n8n/logic.js')(require(p+'/cases.json')[0].input)))", str(d)], capture_output=True, text=True, check=True)
            real = [i["json"] for r in runs.get(logic, []) for port in r["data"]["main"] for i in port or []]
            if real != [json.loads(js.stdout)]: problems.append(f"{logic}: n8n gives a different decision")
        if problems: failed += 1; print(f"FAIL {d.name}"); print(*(f"  - {p}" for p in problems), sep="\n")
    print(f"{len(ids) - failed} of {len(ids)} workflows run correctly on real n8n")
    sys.exit(bool(failed))


def run(only):
    # Docker Desktop shares the home folder, not every temporary folder.
    (SHARED / ".cache").mkdir(exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="n8n-", dir=(SHARED / ".cache").resolve()))
    out.chmod(0o777)
    prepare(out, only)
    (out / "snapshots").mkdir()
    (out / "snapshots").chmod(0o777)
    steps = 'n8n import:workflow --separate --input=/real/workflows && n8n executeBatch --ids="$(cat /real/ids.txt)" --snapshot=/real/snapshots --output=/real/result.json --concurrency=4 --shortOutput'
    subprocess.run(["docker", "run", "--rm", "-v", f"{out}:/real", "-e", "N8N_DIAGNOSTICS_ENABLED=false", "--entrypoint", "sh", IMAGE, "-c", steps], stdout=subprocess.DEVNULL, check=False)
    check(out, out / "snapshots")


if __name__ == "__main__":
    if sys.argv[1:2] == ["run"]: run(sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == "prepare": prepare(Path(sys.argv[2]))
    elif len(sys.argv) == 4 and sys.argv[1] == "check": check(Path(sys.argv[2]), Path(sys.argv[3]))
    else: sys.exit(__doc__)
