'use strict';

const DAY = 86400000;
const SECTIONS = { talk: 'Talk about', question: 'Ask', watch: 'Watch out for' };
// Figures with thousands separators removed, so "48,000" matches "48000".
const figures = (text) => (text.replace(/(\d),(?=\d{3})/g, '$1').match(/\d+(?:\.\d+)?/g) ?? []);

module.exports = function run({ now, meeting, company, deals, tickets, emails, unknownAttendees, facts, ai, settings }) {
  const flags = [];
  let severe = false;
  for (const t of tickets) {
    if (t.priority === 'HIGH' || t.priority === 'URGENT') { severe = true; flags.push(`Open ${t.priority.toLowerCase()} priority ticket: ${t.subject}`); }
  }
  for (const d of deals) {
    if (d.closeDate && d.closeDate < now.slice(0, 10)) { severe = true; flags.push(`Deal "${d.name}" is past its close date (${d.closeDate})`); }
    if (d.amount !== null && d.amount >= settings.bigDealAmount) flags.push(`Large deal: "${d.name}" (${d.amount})`);
  }
  const latest = [...emails].sort((a, b) => Date.parse(b.at) - Date.parse(a.at))[0];
  if (!latest) flags.push(`No email with them in this mailbox in the last ${settings.emailDays} days`);
  else {
    const days = Math.floor((Date.parse(now) - Date.parse(latest.at)) / DAY);
    if (days > settings.quietDays) flags.push(`No email for ${days} days`);
    else if (latest.inbound) flags.push(`Their last email is unanswered: ${latest.subject}`);
  }
  if (unknownAttendees.length) flags.push(`Not in the CRM: ${unknownAttendees.join(', ')}`);

  // A suggestion survives only if every fact it cites exists and every figure in it is in those facts.
  const known = new Map(facts.map((f) => [f.id, f.text]));
  const points = [];
  let dropped = 0;
  for (const p of ai.points ?? []) {
    const cited = p.factIds.every((id) => known.has(id)) && p.factIds.length > 0;
    const sources = cited ? new Set(figures(p.factIds.map((id) => known.get(id)).join(' '))) : null;
    const ok = cited && SECTIONS[p.section] && p.text.trim() && figures(p.text).every((n) => sources.has(n))
      && points.filter((x) => x.section === p.section).length < 3;
    if (ok) points.push({ section: p.section, text: p.text.trim(), factIds: p.factIds });
    else dropped += 1;
  }

  const outcome = !company ? 'unknown' : !points.length ? 'plain' : severe ? 'atrisk' : 'ready';
  const lines = [`*${meeting.updated ? 'Updated brief' : 'Brief'}: ${meeting.title}* (${meeting.start})`,
    `Account: ${company ? company.name : `not in the CRM (${meeting.domain ?? meeting.externals.join(', ')})`}`];
  if (flags.length) lines.push('', 'Check first:', ...flags.map((f) => `• ${f}`));
  for (const [key, heading] of Object.entries(SECTIONS)) {
    const list = points.filter((p) => p.section === key);
    if (list.length) lines.push('', `${heading}:`, ...list.map((p) => `• ${p.text} [${p.factIds.join(', ')}]`));
  }
  if (!points.length) lines.push('', ai.error ? 'The summary step failed, so this is the raw record.' : 'No suggestion passed the source check, so this is the raw record.');
  lines.push('', 'Sources:', ...facts.map((f) => `${f.id}: ${f.text}`));
  if (dropped) lines.push('', `${dropped} suggestion(s) removed because the sources did not back them.`);
  return { outcome, route: ['ready', 'atrisk', 'plain', 'unknown'].indexOf(outcome), flags, points, dropped, message: lines.join('\n') };
};
