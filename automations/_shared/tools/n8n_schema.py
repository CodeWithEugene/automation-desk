#!/usr/bin/env python3
"""Check n8n node parameters against n8n's own published node definitions, or look them up.

Look up:  python3 automations/_shared/tools/n8n_schema.py slack resource=message operation=sendAndWait
The definitions are downloaded once from the n8n-nodes-base package into .cache/ and are not part of this repository.
"""
import json, sys, urllib.request
from functools import lru_cache
from pathlib import Path
from n8n import VERSION

RELEASE = "2.50.19"
CACHE = Path(__file__).resolve().parent.parent / ".cache" / f"nodes-{RELEASE}.json"

@lru_cache
def definitions():
    if not CACHE.exists():
        CACHE.parent.mkdir(exist_ok=True)
        with urllib.request.urlopen(f"https://cdn.jsdelivr.net/npm/n8n-nodes-base@{RELEASE}/dist/types/nodes.json", timeout=120) as r: raw = json.load(r)
        slim = {}
        def prop(p):
            o = {k: p[k] for k in ("name", "type", "required", "default", "displayOptions", "description") if p.get(k) not in (None, "")}
            if p.get("typeOptions", {}).get("loadOptionsMethod"): o["dynamic"] = True
            opts = p.get("options")
            if isinstance(opts, list):
                if p["type"] in ("options", "multiOptions"): o["values"] = [x.get("value") for x in opts]
                else: o["options"] = [prop(x) if "type" in x else {"name": x.get("name"), "type": "group", "values": [prop(v) for v in x.get("values", [])]} for x in opts]
            return o
        for n in raw:
            short = n["name"].split(".")[-1]
            if short in VERSION: slim.setdefault(short, []).append({"versions": n["version"] if isinstance(n["version"], list) else [n["version"]], "properties": [prop(p) for p in n["properties"]]})
        CACHE.write_text(json.dumps(slim, separators=(",", ":")))
    return json.loads(CACHE.read_text())

def props(kind):
    v = VERSION[kind]
    for d in definitions().get(kind, []):
        if v in d["versions"]: return d["properties"]
    raise ValueError(f"{kind} has no version {v} in n8n {RELEASE}")

def compare(op, actual, x):
    if op == "eq": return actual == x
    if op == "not": return actual != x
    if op == "gte": return actual >= x
    if op == "lte": return actual <= x
    if op == "gt": return actual > x
    if op == "lt": return actual < x
    if op == "exists": return actual not in (None, "")
    if op == "between": return x["from"] <= actual <= x["to"]
    if op == "includes": return x in actual
    if op == "startsWith": return str(actual).startswith(x)
    if op == "endsWith": return str(actual).endswith(x)
    return True  # regex

def matches(rule, actual):
    for want in rule:
        if isinstance(want, dict) and "_cnd" in want:
            (op, x), = want["_cnd"].items()
            try: ok = compare(op, actual, x)
            except TypeError: ok = False
            if ok: return True
        elif want == actual or (isinstance(actual, list) and want in actual): return True
    return False

def visible(p, local, root, siblings, rootprops, version):
    def value(key):
        if key == "@version": return version
        if key.startswith("/"): return effective(key[1:], root, rootprops, root, rootprops, version)
        return effective(key, local, siblings, root, rootprops, version)
    d = p.get("displayOptions", {})
    return all(matches(r, value(k)) for k, r in d.get("show", {}).items() if not k.startswith("@tool") and k != "@feature") and not any(matches(r, value(k)) for k, r in d.get("hide", {}).items() if not k.startswith("@tool"))

def effective(key, local, siblings, root, rootprops, version):
    if key in local:
        v = local[key]; return v.get("value") if isinstance(v, dict) and v.get("__rl") else v
    for p in siblings:
        if p["name"] == key and (not p.get("displayOptions") or visible(p, local, root, siblings, rootprops, version)): return p.get("default")
    return None

def check(kind, params):
    errors, rootprops, version = [], props(kind), VERSION[kind]
    def walk(local, siblings, where):
        for key, value in local.items():
            named = [p for p in siblings if p["name"] == key]
            fit = [p for p in named if visible(p, local, params, siblings, rootprops, version)]
            if not named: errors.append(f"{where}{key}: unknown parameter"); continue
            if not fit: errors.append(f"{where}{key}: not used with the chosen options"); continue
            p = fit[0]; literal = not (isinstance(value, str) and value.startswith("="))
            if p["type"] == "options" and literal and not p.get("dynamic") and p.get("values") and not any(value in q.get("values", [value]) for q in fit): errors.append(f"{where}{key}: {value!r} is not one of {[v for q in fit for v in q.get('values', [])][:40]}")
            if p["type"] == "resourceLocator" and not (isinstance(value, dict) and value.get("__rl")): errors.append(f"{where}{key}: needs {{__rl: true, mode, value}}")
            if p["type"] == "collection" and isinstance(value, dict): walk(value, p.get("options", []), f"{where}{key}.")
            if p["type"] == "fixedCollection" and isinstance(value, dict):
                groups = {g["name"]: g for g in p.get("options", [])}
                for g, rows in value.items():
                    if g not in groups: errors.append(f"{where}{key}.{g}: unknown group, use {list(groups)}"); continue
                    for row in rows if isinstance(rows, list) else [rows]: walk(row, groups[g]["values"], f"{where}{key}.{g}.")
        for p in siblings:
            if p.get("required") and p["type"] not in ("notice", "credentials") and visible(p, local, params, siblings, rootprops, version):
                v = effective(p["name"], local, siblings, params, rootprops, version)
                if v in (None, "", [], {}) : errors.append(f"{where}{p['name']}: required")
    walk(params, rootprops, "")
    return sorted(set(errors))

def show(p, pad):
    extra = f" one of {p['values']}" if p.get("values") else ""
    print(f"{pad}{p['name']}: {p.get('type')}{' REQUIRED' if p.get('required') else ''}{extra} default={json.dumps(p.get('default'))[:60]}")
    for o in p.get("options", []):
        if o.get("type") == "group":
            print(f"{pad}  {o['name']}: group")
            for v in o["values"]: show(v, pad + "    ")
        elif p["type"] == "collection": show(o, pad + "  ")

def main():
    kind, chosen = sys.argv[1], dict(a.split("=", 1) for a in sys.argv[2:])
    ps = props(kind)
    print(f"{kind} v{VERSION[kind]}")
    for p in ps:
        if p.get("type") != "notice" and visible(p, chosen, chosen, ps, ps, VERSION[kind]): show(p, "  ")

if __name__ == "__main__": main()
