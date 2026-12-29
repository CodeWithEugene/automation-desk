#!/usr/bin/env node
// Runs a generated workflow.json the way the n8n editor does with pinned data: real Code nodes, expressions and branches.
// Usage: node automations/_shared/tools/n8n-sim.js <automation folder>   Prints JSON: executed nodes, logic input and output, and problems.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const dir = process.argv[2];
const read = (f) => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8'));
const wf = read('n8n/workflow.json');
const now = read('cases.json')[0].input.now;
const scenarios = fs.existsSync(path.join(dir, 'n8n/scenarios.json')) ? read('n8n/scenarios.json') : [];
const LOGIC = '// Same code as n8n/logic.js';
const problems = new Set();
const freeze = (code) => (now ? code.replaceAll('new Date().toISOString()', JSON.stringify(now)) : code);

function simulate(pins, label) {
  const nodes = new Map(wf.nodes.map((n) => [n.name, { ...n }])) // copies: a scenario must not change the next one;
  const data = new Map(), runs = {}, waiting = new Map(), logic = [], messages = [], http = [], sheets = [], claude = [];
  const fail = (node, msg) => problems.add(`${label}: ${node}: ${msg}`);

  function scope(node, input, item) {
    const $ = (name) => {
      if (!nodes.has(name)) throw new Error(`refers to missing node "${name}"`);
      if (!data.has(name)) throw new Error(`refers to "${name}", which has not run`);
      const out = data.get(name);
      return { all: () => out, first: () => out[0], last: () => out.at(-1), get item() {
        const hit = item?.trail?.[name]; if (!hit) throw new Error(`cannot pair this item with "${name}"`); return hit; } };
    };
    return { $, $json: item?.json, $input: { all: () => input, first: () => input[0], last: () => input.at(-1), item }, $execution: { id: 'sim' }, $workflow: { id: 'sim', name: wf.name } };
  }
  const run = (body, s) => new Function(...Object.keys(s), body)(...Object.values(s));
  function resolve(v, s, where) {
    if (Array.isArray(v)) return v.map((x, i) => resolve(x, s, `${where}[${i}]`));
    if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, resolve(x, s, `${where}.${k}`)]));
    if (typeof v !== 'string') return v;
    if (!v.startsWith('=')) { if (v.includes('{{')) throw new Error(`${where}: has {{ }} but does not start with "="`); return v; }
    const text = v.slice(1), parts = [...text.matchAll(/\{\{([\s\S]*?)\}\}/g)];
    if ((text.match(/\{\{/g) || []).length !== parts.length) throw new Error(`${where}: unbalanced {{ }}`);
    const evaluate = (expr) => {
      let r; try { r = run(`return (${freeze(expr.trim())}\n)`, s); } catch (e) { throw new Error(`${where}: ${e.message} in {{${expr}}}`); }
      if (r === undefined || Number.isNaN(r)) throw new Error(`${where}: {{${expr}}} is ${r}`);
      return r;
    };
    if (parts.length === 1 && parts[0][0] === text.trim()) return evaluate(parts[0][1]);
    return text.replace(/\{\{([\s\S]*?)\}\}/g, (_, e) => { const r = evaluate(e); if (r && typeof r === 'object') throw new Error(`${where}: object inside text in {{${e}}}`); return String(r); });
  }
  const pair = (input, out) => out.map((o, i) => ({ json: o.json, trail: (input.length === out.length ? input[i] : input.length === 1 ? input[0] : null)?.trail ?? {} }));

  function exec(node, input) {
    if (node.executeOnce) input = input.slice(0, 1);
    const type = node.type.split('.').pop(), p = node.parameters;
    const each = (fn) => input.map((item) => fn(item, scope(node, input, item)));
    if (pins[node.name]) {
      if (input.length) each((item, s) => {
        const q = resolve(p, s, 'parameters');
        if (type === 'httpRequest') {
          const body = q.sendBody ? (q.specifyBody === 'json' ? (typeof q.jsonBody === 'string' ? JSON.parse(q.jsonBody) : q.jsonBody) : Object.fromEntries((q.bodyParameters?.parameters ?? []).map((x) => [x.name, x.value]))) : null;
          if (p.nodeCredentialType === 'anthropicApi') claude.push([node.name.replace(/ request$/, ''), body.system, body.messages[0].content, body.output_config.format.schema]);
          else {
            const query = q.sendQuery ? (q.specifyQuery === 'json' ? Object.entries(typeof q.jsonQuery === 'string' ? JSON.parse(q.jsonQuery) : q.jsonQuery) : (q.queryParameters?.parameters ?? []).map((x) => [x.name, x.value])) : [];
            http.push([node.name, q.method ?? 'GET', q.url, query.map(([k, v]) => [k, String(v)]), q.sendBody && !['json', undefined, 'form-urlencoded'].includes(q.contentType) ? 'not compared' : body]);
          }
        }
        if (type === 'googleSheets' && q.operation === 'append') {
          const row = q.columns?.mappingMode === 'autoMapInputData' ? item.json : q.columns?.value ?? {};
          sheets.push([node.name, Object.fromEntries(Object.entries(row).filter(([, v]) => v !== null && v !== '' && v !== undefined))]);
        }
        if (type === 'slack' && !['message', undefined].includes(q.resource)) return;
        if (type === 'slack' && (q.operation ?? 'post') === 'post') messages.push([node.name, '', q.text]);
        if (type === 'gmail' && (q.operation ?? 'send') === 'send' && (q.resource ?? 'message') === 'message') messages.push([node.name, `${q.sendTo} ${q.subject}`, q.message]);
      }); else resolve(p, scope(node, input), 'parameters');
      return [pair(input, pins[node.name])];
    }
    if (type === 'code') {
      const out = run(freeze(p.jsCode), scope(node, input));
      if (!Array.isArray(out) || out.some((o) => !o || typeof o.json !== 'object' || o.json === null || Array.isArray(o.json))) throw new Error('must return [{ json: {...} }]');
      const clean = JSON.parse(JSON.stringify(out));
      if (p.jsCode.startsWith(LOGIC)) logic.push({ input: input[0].json, output: clean[0].json });
      return [pair(input, clean)];
    }
    if (type === 'set') return [pair(input, each((_, s) => { const r = resolve(p.jsonOutput, s, 'jsonOutput'); return { json: typeof r === 'string' ? JSON.parse(r) : r }; }))];
    if (type === 'if') {
      const outs = [[], []];
      each((item, s) => { const r = resolve(p.conditions.conditions[0].leftValue, s, 'condition'); if (typeof r !== 'boolean') throw new Error(`condition gave ${JSON.stringify(r)}, not true or false`); outs[r ? 0 : 1].push(item); });
      return outs;
    }
    if (type === 'switch') {
      const outs = Array.from({ length: p.numberOutputs }, () => []);
      each((item, s) => { const r = resolve(p.output, s, 'output'); if (!outs[r]) throw new Error(`route ${r} does not exist`); outs[r].push(item); });
      return outs;
    }
    if (type === 'splitOut') return [input.flatMap((item) => {
      const list = p.fieldToSplitOut.split('.').reduce((o, k) => o?.[k], item.json);
      if (!Array.isArray(list)) throw new Error(`${p.fieldToSplitOut} is not a list`);
      return list.map((x) => ({ json: x && typeof x === 'object' && !Array.isArray(x) ? x : { [p.fieldToSplitOut]: x }, trail: item.trail }));
    })];
    if (type === 'stopAndError') { each((_, s) => resolve(p, s, 'parameters')); return [[]]; }
    each((_, s) => resolve(p, s, 'parameters'));
    return [input];
  }

  function visit(name, input, port = 0) {
    const node = nodes.get(name);
    if (node.type.endsWith('.merge')) {
      const w = waiting.get(name) ?? new Map(); waiting.set(name, w); w.set(port, input);
      if (w.size < node.parameters.numberInputs) return;
      waiting.delete(name); input = [...w].sort((a, b) => a[0] - b[0]).flatMap((x) => x[1]);
    }
    let outs;
    try { outs = exec(node, input); } catch (e) { return fail(name, e.message); }
    if (node.alwaysOutputData && !outs.flat().length) outs = [[{ json: {}, trail: {} }]];
    outs = outs.map((o) => o.map((i) => { const item = { json: i.json, trail: { ...i.trail } }; item.trail[name] = item; return item; }));
    data.set(name, outs.find((o) => o.length) ?? []);
    runs[name] = (runs[name] ?? 0) + Math.max(input.length, 1);
    (wf.connections[name]?.main ?? []).forEach((targets, i) => { if (outs[i]?.length) for (const t of targets) visit(t.node, outs[i], t.index); });
  }
  const targets = new Set(Object.values(wf.connections).flatMap((c) => c.main.flat().map((t) => t.node)));
  const starts = wf.nodes.filter((n) => !targets.has(n.name) && !n.type.endsWith('.stickyNote'));
  if (starts.length !== 1) fail('workflow', `needs exactly one trigger, found ${starts.map((s) => s.name).join(', ')}`);
  visit(starts[0].name, []);
  while (waiting.size) { const [name, w] = [...waiting][0]; nodes.get(name).parameters = { ...nodes.get(name).parameters, numberInputs: w.size }; const [port, input] = [...w][0]; visit(name, input, port); }
  return { runs, logic, messages, http, sheets, claude };
}

const base = simulate(wf.pinData, 'recorded run');
const reached = new Set(Object.keys(base.runs));
const more = [];
for (const s of scenarios) {
  const pins = { ...wf.pinData }, known = problems.size;
  for (const [name, value] of Object.entries(s.pins)) {
    const target = pins[name] ? name : `${name} request`;
    if (!pins[target]) { problems.add(`scenario ${s.name}: no pinned node "${name}"`); continue; }
    const list = (Array.isArray(value) ? value : [value]).map((json) => ({ json }));
    pins[target] = target !== name ? list.map((i) => ({ json: { stop_reason: 'end_turn', content: [{ type: 'text', text: JSON.stringify(i.json) }] } }))
      : wf.nodes.find((n) => n.name === name).type.endsWith('.webhook') ? [{ json: { headers: {}, params: {}, query: {}, body: value } }] : list;
  }
  const r = simulate(pins, `scenario ${s.name}`);
  Object.keys(r.runs).forEach((n) => reached.add(n));
  if (problems.size === known) more.push({ name: s.name, pins: s.pins, ...r });
}
const missed = wf.nodes.filter((n) => !n.type.endsWith('.stickyNote') && !reached.has(n.name)).map((n) => n.name);
if (missed.length) problems.add(`never executed in any scenario: ${missed.join(', ')}`);
const kinds = Object.fromEntries(wf.nodes.map((n) => [n.name, { type: n.type.split('.').pop(), external: n.name in wf.pinData }]));
console.log(JSON.stringify({ ...base, kinds, scenarios: more, problems: [...problems] }));
