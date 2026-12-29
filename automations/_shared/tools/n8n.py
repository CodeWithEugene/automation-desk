"""Build an importable n8n workflow from n8n/workflow.yaml.

Nodes that reach another service carry pinned data from fixtures.json, so the workflow runs in the editor
before any account is connected. n8n ignores pinned data in production runs.
"""
import json, re, uuid

VERSION = {"scheduleTrigger": 1.2, "webhook": 2, "manualTrigger": 1, "code": 2, "httpRequest": 4.2, "if": 2.2, "switch": 3.2, "set": 3.4, "merge": 3, "splitOut": 1, "noOp": 1,
           "wait": 1.1, "stopAndError": 1, "removeDuplicates": 2, "respondToWebhook": 1.1, "slack": 2.3, "slackTrigger": 1, "gmail": 2.1, "gmailTrigger": 1.2, "googleSheets": 4.5, "googleDrive": 3,
           "googleDriveTrigger": 1, "googleDocs": 2, "googleCalendar": 1.3, "googleCalendarTrigger": 1, "postgres": 2.5, "emailSend": 2.1, "emailReadImap": 2, "github": 1.1, "githubTrigger": 1, "gitlab": 1, "jira": 1,
           "jiraTrigger": 1.1, "linear": 1, "asana": 1, "trello": 1, "telegram": 1.2, "telegramTrigger": 1.1, "whatsApp": 1, "hubspot": 2.1, "hubspotTrigger": 1, "salesforce": 1, "stripeTrigger": 1, "shopify": 1, "shopifyTrigger": 1,
           "wooCommerce": 1, "wooCommerceTrigger": 1, "airtable": 2.1, "notion": 2.2, "notionTrigger": 1, "formTrigger": 2.2, "ssh": 1, "rssFeedRead": 1.1, "discord": 2, "microsoftTeams": 2, "twilio": 1, "mqttTrigger": 1, "awsS3": 2,
           "zendesk": 1, "zendeskTrigger": 1, "pagerDuty": 1}
INTERNAL = {"code", "if", "switch", "set", "merge", "splitOut", "noOp", "stopAndError", "removeDuplicates", "respondToWebhook", "manualTrigger"}
CLAUDE = "claude-opus-5-6"

PER_ITEM = re.compile(r"\$json|\$input|\$itemIndex|\.item\b|itemMatching|autoMapInputData|inputDataFieldName|binaryData")

WRITE = re.compile(r"=?\s*(INSERT|UPDATE|DELETE)\b", re.I)

def as_read(query):
    """After a write that touched no row, n8n sends on {success: true}. Read from the write instead, so that no row means no item."""
    start = "=" if query.startswith("=") else ""
    return f"{start}WITH done AS ({query.removeprefix('=').strip().rstrip(';')}) SELECT * FROM done"

def expand(nodes):
    """Turn the `claude` shorthand into a request node plus a node that checks and parses the answer."""
    out = []
    for i, n in enumerate(nodes):
        n = dict(n)
        if "after" not in n: n["after"] = [nodes[i - 1]["name"]] if i else []
        if isinstance(n["after"], str): n["after"] = [n["after"]]
        if n["type"] != "claude": out.append(n); continue
        fmt = re.sub(r"}(?=})", "} ", json.dumps({"type": "json_schema", "schema": n["schema"]}, ensure_ascii=False))  # }} would end the expression
        body = ("={{ JSON.stringify({ model: '" + CLAUDE + "', max_tokens: 16000, fallbacks: 'default', output_config: { effort: 'medium', format: " + fmt +
                " }, system: " + json.dumps(n["system"], ensure_ascii=False) + ", messages: [{ role: 'user', content: " + n["prompt"] + " }] }) }}")
        out.append({"name": n["name"] + " request", "type": "httpRequest", "after": n["after"], "claude": n["name"], "params": {
            "method": "POST", "url": "https://api.anthropic.com/v1/messages", "authentication": "predefinedCredentialType", "nodeCredentialType": "anthropicApi",
            "sendHeaders": True, "headerParameters": {"parameters": [{"name": "anthropic-version", "value": "2026-10-21"}, {"name": "anthropic-beta", "value": "server-side-fallback-2026-07-01"}]},
            "sendBody": True, "specifyBody": "json", "jsonBody": body, "options": {"timeout": 300000}}})
        out.append({"name": n["name"], "type": "code", "after": [n["name"] + " request"], "code":
            "// A refusal, a cut-off answer or an API failure becomes { error }, which the decision step sends to a person.\n"
            "return $input.all().map((item) => {\n  const reply = item.json;\n  if (reply.stop_reason !== 'end_turn') return { json: { error: `Claude stopped with ${reply.stop_reason ?? reply.error?.message ?? reply.error}` } };\n"
            "  // If a fallback model took over, ignore what the first one wrote.\n  const start = reply.content.findLastIndex((b) => b.type === 'fallback') + 1;\n"
            "  const text = reply.content.slice(start).filter((b) => b.type === 'text').map((b) => b.text).join('');\n  try { return { json: JSON.parse(text) }; } catch (e) { return { json: { error: `Claude did not return JSON: ${e.message}` } }; }\n});"})
    return out

def layout(src):
    """Place nodes in one frame per section, left to right. Inside a frame, columns follow the order of execution."""
    section, by_section, last = {}, {}, "Workflow"
    for n in src:
        last = n.get("section", last)
        section[n["name"]] = last
        by_section.setdefault(last, []).append(n)
    place, frames, x0 = {}, [], 0
    for title, members in by_section.items():
        col, used = {}, set()
        for n in members:
            inside = [a.partition(":")[0] for a in n["after"] if section.get(a.partition(":")[0]) == title]
            c = max((col[p] + 1 for p in inside), default=0)
            row = min((place[p][1] for p in inside), default=0)
            while (c, row) in used: row += 1
            col[n["name"]] = c; used.add((c, row)); place[n["name"]] = [c, row]
        width, height = max(c for c, _ in used) + 1, max(r for _, r in used) + 1
        for n in members: place[n["name"]] = [x0 + place[n["name"]][0] * 240, place[n["name"]][1] * 200]
        frames.append((title, x0 - 70, -100, width * 240 - 20, height * 200 + 90))
        x0 += width * 240 + 60
    return place, frames

def items(data): return [{"json": x} for x in (data if isinstance(data, list) else [data])]

def pin(node, fixtures):
    if node.get("claude"):
        return [{"json": {"model": CLAUDE, "stop_reason": "end_turn", "content": [{"type": "text", "text": json.dumps(x["json"], ensure_ascii=False)}]}} for x in items(fixtures[node["claude"]])]
    data = fixtures.get(node["name"], {"timestamp": "2026-01-05T06:00:00.000Z"} if node["type"] == "scheduleTrigger" else {"ok": True})
    if node["type"] == "webhook": return [{"json": {"headers": {}, "params": {}, "query": {}, "body": data}}]
    return items(data)

def workflow(spec, slug, graph, logic, fixtures):
    nodes, names, links, pins = [], {}, {}, {}
    src = expand(graph["nodes"])
    place, frames = layout(src)
    uid = lambda name: str(uuid.uuid5(uuid.NAMESPACE_URL, f"automation-desk/{slug}/{name}"))
    for n in src:
        kind, params = n["type"], dict(n.get("params", {}))
        if n["name"] in names: raise ValueError(f"duplicate node name {n['name']}")
        names[n["name"]] = n
        if kind == "logic":
            kind = "code"
            params = {"jsCode": f"// Same code as n8n/logic.js. Its tests are in cases.json.\nconst module = {{ exports: {{}} }};\n{logic.strip()}\n\nreturn $input.all().map((item) => ({{ json: module.exports(item.json) }}));"}
        elif "code" in n: params = {"jsCode": n["code"].rstrip()}
        elif "json" in n: params = {"mode": "raw", "jsonOutput": json.dumps(n["json"], indent=2, ensure_ascii=False), "options": {}}
        elif "when" in n:
            params = {"conditions": {"options": {"caseSensitive": True, "leftValue": "", "typeValidation": "strict", "version": 2}, "conditions": [{"id": uid(n["name"] + "/when"), "leftValue": "={{ " + n["when"] + " }}", "rightValue": "", "operator": {"type": "boolean", "operation": "true", "singleValue": True}}], "combinator": "and"}, "options": {}}
        elif "route" in n: params = {"mode": "expression", "numberOutputs": n["outputs"], "output": "={{ " + n["route"] + " }}"}
        if kind == "postgres" and WRITE.match(params.get("query", "")): params = {**params, "query": as_read(params["query"])}
        parents = []
        for i, a in enumerate(n["after"]):
            parent, _, port = a.partition(":")
            if parent not in names: raise ValueError(f"{n['name']}: unknown or later node {parent}")
            port = {"": 0, "true": 0, "false": 1}.get(port, port)
            outs = links.setdefault(parent, {"main": []})["main"]
            while len(outs) <= int(port): outs.append([])
            outs[int(port)].append({"node": n["name"], "type": "main", "index": i if kind == "merge" else 0})
            parents.append(parent)
        if kind == "merge": params.setdefault("numberInputs", len(parents))
        node = {"id": uid(n["name"]), "name": n["name"], "type": f"n8n-nodes-base.{kind}", "typeVersion": VERSION[kind], "position": place[n["name"]], "parameters": params}
        if kind in ("webhook", "formTrigger", "wait"): node["webhookId"] = uid(n["name"] + "/hook")
        if n.get("claude") or n.get("onError") == "continue": node["onError"] = "continueRegularOutput"
        if kind == "httpRequest" and (n.get("claude") or n.get("retry") or params.get("method", "GET") == "GET"): node.update(retryOnFail=True, maxTries=3, waitBetweenTries=2000)
        if n.get("always"): node["alwaysOutputData"] = True
        if kind not in INTERNAL | {"wait"} and parents and not PER_ITEM.search(json.dumps(params)): node["executeOnce"] = True  # else n8n repeats the same call for every item it receives
        if n.get("labels"):
            if kind != "switch" or len(n["labels"]) != n["outputs"]: raise ValueError(f"{n['name']}: labels needs one name per switch output")
            node.update(notes=" | ".join(n["labels"]), notesInFlow=True)
        if n.get("note"): node.update(notes=n["note"], notesInFlow=True)
        if kind not in INTERNAL: pins[n["name"]] = pin(n, fixtures)
        nodes.append(node)
    guide = f"## {spec['title']}\n{spec['summary']}\n\n**Try it:** press Execute workflow. Pinned sample data stands in for every outside service.\n\n**Go live**\n" + "\n".join(f"{i}. {s}" for i, s in enumerate(spec["setup"], 1)) + "\n\nThen unpin the nodes and activate the workflow. Set an error workflow in Settings."
    nodes.insert(0, {"id": uid("guide"), "name": "Read me first", "type": "n8n-nodes-base.stickyNote", "typeVersion": 1, "position": [-520, -40], "parameters": {"content": guide, "width": 460, "height": 220 + 46 * len(spec["setup"]) + len(spec["summary"]) // 2}})
    for i, (title, x, y, w, h) in enumerate(frames):
        nodes.insert(1 + i, {"id": uid("section/" + title), "name": f"Section {i + 1}", "type": "n8n-nodes-base.stickyNote", "typeVersion": 1, "position": [x, y], "parameters": {"content": f"## {title}", "width": w, "height": h, "color": i % 6 + 2}})
    return {"name": spec["title"], "nodes": nodes, "connections": links, "active": False, "settings": {"executionOrder": "v1"}, "pinData": pins, "tags": []}
