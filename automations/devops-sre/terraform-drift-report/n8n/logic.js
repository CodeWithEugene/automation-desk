'use strict';

const SENSITIVE = ['aws_iam_', 'aws_security_group', 'aws_vpc_security_group', 'aws_kms_', 'aws_s3_bucket_policy', 'aws_s3_bucket_public_access_block'];
const RANK = { low: 0, medium: 1, high: 2, critical: 3 };
const clean = (t) => String(t).replaceAll('`', "'");
const fnv = (s) => [...Buffer.from(s, 'utf8')].reduce((h, b) => Math.imul(h ^ b, 0x01000193) >>> 0, 0x811c9dc5).toString(16).padStart(8, '0');
const matches = (pattern, address) => (pattern.endsWith('*') ? address.startsWith(pattern.slice(0, -1)) : pattern === address);
const days = (from, to) => (Date.parse(to) - Date.parse(from)) / 86400000;

function severity(item, stateful) {
  if (item.opened) return 'critical';
  const deletes = item.actions.includes('delete');
  if (item.kind === 'drift' && deletes && stateful.includes(item.type)) return 'critical';
  if (deletes || SENSITIVE.some((p) => item.type.startsWith(p))) return 'high';
  return item.kind === 'drift' ? 'medium' : 'low';
}

module.exports = function run({ now, workspace, errored, items, destructive, exceptions, state, analysis, settings }) {
  const out = { status: 'clean', action: 'none', page: false, offerRevert: false, findings: [], accepted: [], noise: [], fingerprint: '', title: `Terraform drift: ${workspace}`, body: '', message: '' };
  // A failed plan says nothing about drift, so nothing is closed or changed.
  if (errored) return { ...out, status: 'failed', message: `:warning: The drift plan for ${workspace} failed, so drift is unknown.` };

  const today = now.slice(0, 10);
  for (const item of items) {
    const level = severity(item, settings.stateful);
    const covering = exceptions.filter((e) => (e.workspace === '*' || e.workspace === workspace) && matches(e.address, item.address));
    const live = covering.filter((e) => e.expires >= today);
    const covered = (name) => live.some((e) => e.attribute === '*' || e.attribute === name);
    const names = item.attributes.map((a) => a.name);
    // An exception never silences something opened to the world or a deleted data store.
    if (level !== 'critical' && live.length && (names.length ? names.every(covered) : covered('*'))) { out.accepted.push(item.address); continue; }
    if (level !== 'critical' && names.length && names.every((n) => settings.noise.includes(n))) { out.noise.push(item.address); continue; }
    const expired = covering.filter((e) => e.expires < today).map((e) => e.expires).sort().at(-1);
    out.findings.push({ address: item.address, severity: level, kind: item.kind, actions: item.actions, attributes: item.attributes, note: expired && !live.length ? `The accepted exception expired on ${expired}.` : '' });
  }
  out.findings.sort((a, b) => RANK[b.severity] - RANK[a.severity] || (a.address < b.address ? -1 : 1));
  const open = Boolean(state) && state.status === 'open';

  if (!out.findings.length) {
    if (!open) return out;
    return { ...out, action: 'close', message: `:white_check_mark: ${workspace} no longer drifts. Issue #${state.issueNumber} is closed.` };
  }
  out.status = 'drift';
  const lines = out.findings.map((f) => `${f.address}|${f.actions.join(',')}|${f.attributes.map((a) => `${a.name}=${a.after}`).join(';')}`).sort();
  out.fingerprint = fnv(lines.join('\n'));
  const changed = !open || state.fingerprint !== out.fingerprint;
  if (!open) out.action = 'create';
  else if (changed || days(state.remindedAt || state.openedAt, now) >= settings.remindDays) out.action = 'update';
  else return out;

  // Claude's notes are kept only for resources that are really in the list.
  const valid = analysis && !analysis.error && Array.isArray(analysis.risks) && analysis.risks.every((r) => out.findings.some((f) => f.address === r.address));
  const why = (address) => (valid ? analysis.risks.find((r) => r.address === address)?.why : undefined);
  const sections = out.findings.map((f) => [
    `### ${f.severity.toUpperCase()}: \`${clean(f.address)}\``,
    f.kind === 'drift' ? `Changed outside Terraform (${f.actions.join(', ')}).` : `In the code but not applied (${f.actions.join(', ')}).`,
    ...f.attributes.map((a) => `- \`${clean(a.name)}\`: \`${clean(a.before)}\` → \`${clean(a.after)}\``),
    ...(why(f.address) ? [`Risk: \`${clean(why(f.address))}\``] : []),
    ...(f.note ? [f.note] : []),
  ].join('\n'));
  const summary = valid ? `Summary (Claude): \`${clean(analysis.summary)}\`` : 'No checked summary. Read the changes below.';
  out.body = [changed ? summary : `Still drifting after ${Math.floor(days(state.openedAt, now))} days.`, ...sections, `Accepted: ${out.accepted.length}. Noise ignored: ${out.noise.length}.`].join('\n\n');

  const top = out.findings[0];
  out.message = `${top.severity === 'critical' ? ':rotating_light:' : ':warning:'} ${workspace}: ${out.findings.length} drifted or unapplied resource(s), highest ${top.severity} (${top.address}).`;
  out.page = changed && top.severity === 'critical';
  // Applying is offered only when it can do nothing but undo risky drift.
  out.offerRevert = changed && !destructive && !out.accepted.length && items.every((i) => i.kind === 'drift') && RANK[top.severity] >= RANK.high;
  return out;
};
