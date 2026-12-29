'use strict';

const RANK = { safe: 0, risky: 1, breaking: 2 };
const INTS = ['int2', 'int4', 'int8'];
const shape = (type) => {
  const m = /^([a-z0-9_]+)(?:\(([0-9]+)(?:,([0-9]+))?\))?$/.exec(type);
  return m ? { base: m[1], size: m[2] === undefined ? null : Number(m[2]), scale: m[3] === undefined ? 0 : Number(m[3]) } : { base: type, size: null, scale: 0 };
};

// True when every old value still fits, and still means the same, in the new type.
function widens(from, to) {
  const [a, b] = [shape(from), shape(to)];
  if (INTS.includes(a.base)) return (INTS.includes(b.base) && INTS.indexOf(b.base) > INTS.indexOf(a.base)) || (b.base === 'numeric' && b.size === null);
  if (a.base === 'float4') return b.base === 'float8';
  if (a.base === 'varchar' || a.base === 'bpchar') return b.base === 'text' || (b.base === 'varchar' && (b.size === null || (a.size !== null && b.size >= a.size)));
  if (a.base === 'numeric' && b.base === 'numeric') return b.size === null || (a.size !== null && b.scale >= a.scale && b.size - b.scale >= a.size - a.scale);
  return false;
}

function changesBetween(before, after) {
  const now = new Map(after.map((c) => [c.name, c]));
  const old = new Map(before.map((c) => [c.name, c]));
  const changes = [];
  const added = after.filter((c) => !old.has(c.name));
  for (const c of before) {
    const next = now.get(c.name);
    if (!next) {
      // Same type in the same place under a new name is most likely a rename.
      const i = added.findIndex((a) => a.type === c.type && a.position === c.position);
      if (i >= 0) changes.push({ kind: 'renamed', column: c.name, from: c.name, to: added.splice(i, 1)[0].name, severity: 'breaking' });
      else changes.push({ kind: 'removed', column: c.name, from: c.type, to: '', severity: 'breaking' });
      continue;
    }
    if (next.type !== c.type) changes.push({ kind: 'type', column: c.name, from: c.type, to: next.type, severity: widens(c.type, next.type) ? 'safe' : 'breaking' });
    if (next.nullable !== c.nullable) {
      changes.push({ kind: 'nullability', column: c.name, from: c.nullable ? 'nullable' : 'required', to: next.nullable ? 'nullable' : 'required', severity: 'risky' });
    }
  }
  for (const c of added) changes.push({ kind: 'added', column: c.name, from: '', to: c.type, severity: c.nullable || c.hasDefault ? 'safe' : 'risky' });
  return changes;
}

// A column nobody reads matters less. A table with no consumer list is not assumed to be unused.
function impact(table, change, consumers) {
  const listed = consumers.filter((c) => c.table === table);
  const users = listed.filter((c) => c.column === '*' || c.column === change.column);
  const severity = change.severity === 'breaking' && listed.length && !users.length ? 'risky' : change.severity;
  return { ...change, severity, consumers: users.map((u) => u.consumer), owners: users.map((u) => u.owner) };
}

const unique = (list) => [...new Set(list)].filter(Boolean).sort();
const line = (c) => {
  const what = c.kind === 'renamed' ? `${c.column} looks renamed to ${c.to}` : c.kind === 'removed' ? `${c.column} (${c.from}) was removed`
    : c.kind === 'added' ? `${c.column} (${c.to}) was added` : c.kind === 'type' ? `${c.column} changed from ${c.from} to ${c.to}`
      : c.kind === 'nullability' ? `${c.column} went from ${c.from} to ${c.to}` : 'the whole table is gone';
  return `[${c.severity}] ${what}${c.consumers.length ? `. Read by ${c.consumers.join(', ')}` : ''}`;
};

module.exports = function run({ now, live, baseline, drift, consumers, settings }) {
  const result = { status: 'unchanged', reason: '', autoAccept: [], findings: [], reminders: [], resolved: [], blocking: [], safeNotes: [], summary: '' };
  const current = new Map(live.map((t) => [t.table, t.columns]));
  const known = baseline.filter((t) => t.columns.length);
  const missing = known.filter((t) => !current.has(t.table));
  // A lost permission or a wrong database looks exactly like a mass drop.
  if (!live.length || (missing.length >= 2 && (missing.length / known.length) * 100 > settings.maxMissingPct)) {
    const reason = live.length ? `${missing.length} of ${known.length} known tables are not visible` : 'no columns are visible at all';
    return { ...result, status: 'blind', reason, summary: `Schema check skipped: ${reason}. Check the connection and its privileges. The baseline was left alone.` };
  }
  if (!known.length) {
    return { ...result, status: 'first-run', autoAccept: live, summary: `First schema check: saved ${live.length} table(s) as the baseline.` };
  }

  const seen = new Set(known.map((t) => t.table));
  for (const t of live.filter((x) => !seen.has(x.table))) {
    result.autoAccept.push(t);
    result.safeNotes.push(`New table ${t.table} with ${t.columns.length} column(s)`);
  }

  const open = new Map(drift.map((d) => [d.fingerprint, d]));
  const present = new Set(), changed = new Set();
  for (const { table, columns } of known) {
    const after = current.get(table);
    const raw = after ? changesBetween(columns, after) : [{ kind: 'dropped', column: '*', from: '', to: '', severity: 'breaking' }];
    if (!raw.length) continue;
    changed.add(table);
    const changes = after ? raw.map((c) => impact(table, c, consumers))
      : raw.map((c) => { const users = consumers.filter((x) => x.table === table); return { ...c, consumers: unique(users.map((u) => u.consumer)), owners: users.map((u) => u.owner) }; });
    const worst = changes.reduce((w, c) => (RANK[c.severity] > RANK[w] ? c.severity : w), 'safe');
    if (worst === 'safe') {
      result.autoAccept.push({ table, columns: after });
      result.safeNotes.push(...changes.map((c) => `${table}: ${line(c)}`));
      continue;
    }
    const fingerprint = `${table}|${changes.map((c) => `${c.kind}:${c.column}:${c.from}>${c.to}`).sort().join(';')}`;
    present.add(fingerprint);
    const record = open.get(fingerprint);
    if (record) {
      const hours = (Date.parse(now) - Date.parse(record.lastNotifiedAt)) / 3600000;
      if (record.status === 'open' && hours >= settings.remindHours) {
        result.reminders.push({ table, fingerprint, issueNumber: record.issueNumber, text: `Still open: ${table} (${worst}), issue #${record.issueNumber}. Nobody has accepted or reverted it.` });
      }
      continue;
    }
    const owners = unique(changes.flatMap((c) => c.owners));
    const body = [...changes.map((c) => `- ${line(c)}`), '', `Owners to tell: ${owners.join(', ') || 'none listed'}`, `Seen at ${now}.`].join('\n');
    result.findings.push({ table, fingerprint, severity: worst, title: `Schema drift (${worst}): ${table}`, body, owners: owners.join(', ') });
    result.blocking.push({ table, fingerprint, columns: after ?? [] });
  }

  for (const d of drift.filter((x) => !present.has(x.fingerprint))) {
    const why = changed.has(d.table) ? 'replaced by a newer change' : 'the table matches the baseline again';
    result.resolved.push({ table: d.table, fingerprint: d.fingerprint, issueNumber: d.issueNumber, text: `Closed by the schema check: ${why}.` });
  }

  if (result.findings.length || result.reminders.length || result.resolved.length || result.autoAccept.length) result.status = 'drift';
  result.summary = `Schema check: ${result.findings.length} new finding(s), ${result.reminders.length} reminder(s), ${result.resolved.length} resolved, ${result.autoAccept.length} table(s) accepted automatically.`;
  return result;
};
