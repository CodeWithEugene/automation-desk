"""Draw one automation as a self-contained SVG: inputs, steps, outputs, bottlenecks."""
import re
from html import escape

KIND = {"trigger": "#7c3aed", "fetch": "#0369a1", "logic": "#0f766e", "decision": "#b45309", "ai": "#be185d", "human": "#b91c1c", "action": "#15803d", "store": "#475569"}
INK, SOFT, LINE = "#0f172a", "#475569", "#cbd5e1"
NARROW, WIDE = set("iljtfrI.,:;'|()[] "), set("mwMW@%")

def width(words, size):
    return sum(0.33 if c in NARROW else 0.9 if c in WIDE else 0.68 if c.isupper() else 0.565 for c in words) * size

def wrap(words, size, limit, lines):
    out, cur = [], ""
    for word in " ".join(str(words).split()).split(" "):
        while width(word, size) > limit:
            cut = len(word)
            while width(word[:cut], size) > limit: cut -= 1
            if cur: out.append(cur); cur = ""
            out.append(word[:cut]); word = word[cut:]
        trial = f"{cur} {word}".strip()
        if width(trial, size) <= limit: cur = trial
        else: out.append(cur); cur = word
    if cur: out.append(cur)
    if len(out) > lines:
        last = out[lines - 1]
        while width(last + "…", size) > limit: last = last[:-1]
        out = out[:lines - 1] + [last.rstrip(" ,.;:") + "…"]
    return out

def text(x, y, rows, size, fill=INK, weight=400, gap=1.35, anchor="start"):
    return "".join(f'<text x="{x}" y="{y + i * size * gap:.0f}" font-size="{size}" font-weight="{weight}" fill="{fill}" text-anchor="{anchor}">{escape(r)}</text>' for i, r in enumerate(rows))

def column(x, y, w, heading, items, colour):
    """Stack of input/output cards; returns the markup and the bottom edge."""
    s, y = text(x, y, [heading], 13, colour, 700), y + 14
    for name, sub in items:
        n, d = wrap(name, 14, w - 28, 2), wrap(sub, 12, w - 28, 2)
        h = 18 + len(n) * 19 + len(d) * 16
        s += f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="8" fill="#fff" stroke="{LINE}"/>'
        s += text(x + 14, y + 23, n, 14, INK, 600) + text(x + 14, y + 23 + len(n) * 19, d, 12, SOFT)
        y += h + 10
    return s, y

def render(spec, category):
    W, x_in, x_mid, x_out, w_side, w_mid = 1200, 32, 330, 908, 260, 540
    title = wrap(spec["title"], 26, 1130, 2)
    summary = wrap(spec["summary"], 15, 1130, 3)
    s = text(32, 40, [category.upper()], 12, SOFT, 700) + text(32, 74, title, 26, INK, 700)
    y = 74 + (len(title) - 1) * 35 + 30
    s += text(32, y, summary, 15, SOFT)
    top = y + len(summary) * 20 + 22

    left, y_left = column(x_in, top, w_side, "INPUTS", [(i["name"], i["source"]) for i in spec["inputs"]], KIND["fetch"])
    right, y_right = column(x_out, top, w_side, "OUTPUTS", [(o["name"], "to " + o["destination"]) for o in spec["outputs"]], KIND["action"])
    s += left + right + text(x_mid, top, ["FLOW"], 13, KIND["trigger"], 700)
    y, centres = top + 14, []
    for n, step in enumerate(spec["steps"], 1):
        c = KIND[step["kind"]]
        head, body = wrap(step["name"], 15, w_mid - 160, 1), wrap(step["detail"], 12.5, w_mid - 74, 3)
        h = 38 + len(body) * 17
        if n > 1: s += f'<path d="M{x_mid + w_mid / 2} {y - 20}v14" stroke="{SOFT}" stroke-width="2" marker-end="url(#a)"/>'
        s += f'<rect x="{x_mid}" y="{y}" width="{w_mid}" height="{h}" rx="10" fill="#fff" stroke="{c}" stroke-width="1.5"/><circle cx="{x_mid + 28}" cy="{y + 24}" r="13" fill="{c}"/>'
        s += text(x_mid + 28, y + 29, [str(n)], 13, "#fff", 700, anchor="middle") + text(x_mid + 54, y + 28, head, 15, INK, 700)
        s += text(x_mid + w_mid - 16, y + 27, [step["kind"]], 12, c, 700, anchor="end") + text(x_mid + 54, y + 48, body, 12.5, SOFT)
        centres.append(y + h / 2); y += h + 22
    s += f'<path d="M{x_in + w_side + 4} {centres[0]:.0f}h26" stroke="{SOFT}" stroke-width="2" marker-end="url(#a)"/><path d="M{x_mid + w_mid + 4} {centres[-1]:.0f}h26" stroke="{SOFT}" stroke-width="2" marker-end="url(#a)"/>'
    y = max(y, y_left, y_right) + 18

    s += text(32, y, ["BOTTLENECKS REMOVED"], 13, KIND["human"], 700); y += 14
    for b in spec["bottlenecks"]:
        before, after = wrap(b["before"], 13, 500, 3), wrap(b["after"], 13, 500, 3)
        h = 38 + max(len(before), len(after)) * 18
        for x, label, rows, c, bg in ((32, "Before", before, KIND["human"], "#fef2f2"), (618, "After", after, KIND["action"], "#f0fdf4")):
            s += f'<rect x="{x}" y="{y}" width="550" height="{h}" rx="8" fill="{bg}"/>' + text(x + 16, y + 21, [label], 12, c, 700) + text(x + 16, y + 40, rows, 13)
        s += f'<path d="M586 {y + h / 2:.0f}h22" stroke="{SOFT}" stroke-width="2" marker-end="url(#a)"/>'
        y += h + 10
    H = int(y + 18)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" role="img" aria-labelledby="t d" font-family="Helvetica, Arial, sans-serif">'
            f'<title id="t">{escape(spec["title"])}</title><desc id="d">{escape("Steps: " + " → ".join(x["name"] for x in spec["steps"]))}</desc>'
            f'<defs><marker id="a" viewBox="0 0 8 8" refX="6" refY="4" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0L8 4L0 8z" fill="{SOFT}"/></marker></defs>'
            f'<rect width="{W}" height="{H}" rx="14" fill="#f8fafc"/>{s}</svg>\n')

TYPE = {"if": "decision", "switch": "decision", "code": "logic", "set": "store", "merge": "store", "splitOut": "store", "stopAndError": "human"}

def render_graph(spec, wf):
    """Draw the real n8n workflow: every node, every branch, one frame per section stacked top to bottom."""
    real = [n for n in wf["nodes"] if not n["type"].endswith("stickyNote")]
    frames = [n for n in wf["nodes"] if n["name"].startswith("Section ") and n["type"].endswith("stickyNote")]
    starts = {t["node"] for c in wf["connections"].values() for out in c["main"] for t in out}
    SX, SY, W, H, pos, s, y0 = 0.86, 0.46, 168, 50, {}, "", 74
    full = max(900, *(f["parameters"]["width"] * SX + 60 for f in frames))
    for f in frames:
        fx, _, fw, fh = *f["position"], f["parameters"]["width"], f["parameters"]["height"]
        s += f'<rect x="24" y="{y0}" width="{full - 48:.0f}" height="{(fh - 90) * SY + 26:.0f}" rx="10" fill="#fff" stroke="{LINE}"/>' + text(40, y0 + 22, [f["parameters"]["content"].lstrip("# ")], 14, INK, 700)
        for n in real:
            x, y = n["position"]
            if fx <= x < fx + fw: pos[n["name"]] = (44 + (x - fx - 70) * SX, y0 + 52 + y * SY)
        y0 += (fh - 90) * SY + 46
    lines, arrive = "", {}
    for a, c in wf["connections"].items():
        for port, out in enumerate(c["main"]):
            for t in out:
                (x1, y1), (x2, y2) = pos[a], pos[t["node"]]
                x1 += W; y1 += H / 2; y2 += H / 2
                bend = max(18, abs(x2 - x1) / 2) if x2 > x1 else 18
                far = x2 <= x1
                d = f"M{x1:.0f} {y1:.0f}h10V{y2 - H / 2 - 19:.0f}H{x2 - 14:.0f}V{y2:.0f}h8" if far else f"M{x1:.0f} {y1:.0f}C{x1 + bend:.0f} {y1:.0f} {x2 - bend:.0f} {y2:.0f} {x2 - 6:.0f} {y2:.0f}"
                lines += f'<path d="{d}" fill="none" stroke="{"#94a3b8" if far else SOFT}" stroke-width="1.4"{" stroke-dasharray=" + chr(34) + "4 4" + chr(34) if far else ""} marker-end="url(#a)"/>'
                source = next(n for n in real if n["name"] == a)
                kind = source["type"].split(".")[-1]
                if kind in ("if", "switch"):
                    names = re.search(r"\[([^\]]*)\]\.indexOf", source["parameters"].get("output", "")) if kind == "switch" else None
                    names = source["notes"].split(" | ") if " | " in source.get("notes", "") else re.findall(r"'([^']*)'", names[1]) if names else ["true", "false"] if kind == "if" else []
                    arrive.setdefault(t["node"], []).append(f"{a} {'' if a.endswith('?') else '= '}{names[port] if port < len(names) else f'output {port}'}")
    for name, labels in arrive.items():
        x, y = pos[name]
        lines += text(x, y - 6, [" or ".join(labels)], 9.5, KIND["decision"], 700)
    for n in real:
        x, y = pos[n["name"]]; kind = n["type"].split(".")[-1]
        c = KIND["trigger"] if n["name"] not in starts else KIND[TYPE.get(kind, "fetch" if n["name"] in wf["pinData"] else "store")]
        rows = wrap(n["name"], 11.5, W - 22, 2)
        s += f'<rect x="{x:.0f}" y="{y:.0f}" width="{W}" height="{H}" rx="7" fill="#f8fafc" stroke="{c}" stroke-width="1.4"/><rect x="{x:.0f}" y="{y:.0f}" width="5" height="{H}" rx="2" fill="{c}"/>'
        s += text(x + 13, y + (15 if len(rows) == 2 else 20), rows, 11.5, INK, 600, 1.2) + text(x + 13, y + 43, [kind], 10, c)
    H2 = int(y0 + 6)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {full:.0f} {H2}" width="{full:.0f}" height="{H2}" role="img" aria-labelledby="t" font-family="Helvetica, Arial, sans-serif"><title id="t">{escape(spec["title"])}: all {len(real)} nodes of the n8n workflow</title>'
            f'<defs><marker id="a" viewBox="0 0 8 8" refX="6" refY="4" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0L8 4L0 8z" fill="{SOFT}"/></marker></defs>'
            f'<rect width="{full:.0f}" height="{H2}" rx="14" fill="#f1f5f9"/>{text(24, 42, [f"n8n workflow: {len(real)} nodes"], 20, INK, 700)}{s}{lines}</svg>\n')
