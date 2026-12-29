'use strict';

const DAY = 86400000;
const STAGES = ['subscriber', 'lead', 'marketingqualifiedlead', 'salesqualifiedlead', 'opportunity', 'customer', 'evangelist'];
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const pairKey = (a, b) => [a, b].sort().join('|');
const digits = (s) => s.replace(/[^0-9]/g, '').slice(-9);
const domainOf = (email) => email.split('@')[1] ?? '';
const fullName = (c) => [c.firstName, c.lastName].filter(Boolean).join(' ');
const label = (c) => `${fullName(c) || 'no name'} <${c.email || 'no email'}>`;
const fields = (c) => ({ email: c.email, name: fullName(c), phone: c.phone, 'job title': c.jobTitle, company: c.company, owner: c.ownerId, 'customer number': c.customerId });
const print = (c) => `${c.id}: ${Object.values(fields(c)).join(' / ')}`;
const fingerprint = (a, b) => (a.id < b.id ? [a, b] : [b, a]).map(print).join(' || ').trim(); // a sheet drops trailing spaces

// The same mailbox written differently: a "+tag" everywhere, and dots at Gmail.
function mailbox(email, gmail) {
  const domain = domainOf(email);
  if (!domain) return '';
  const base = email.split('@')[0].split('+')[0];
  return gmail.includes(domain) ? `${base.replace(/[.]/g, '')}@gmail.com` : `${base}@${domain}`;
}

function compare(a, b, s) {
  const found = [];
  const add = (points, note) => found.push({ points, note });
  if (a.email && b.email && mailbox(a.email, s.gmailDomains) === mailbox(b.email, s.gmailDomains)) add(60, 'same mailbox');
  if (digits(a.phone).length === 9 && digits(a.phone) === digits(b.phone)) add(35, 'same phone number');
  const [f1, l1, f2, l2] = [a.firstName, a.lastName, b.firstName, b.lastName].map((x) => x.toLowerCase());
  const initial = (p, q) => p.replace('.', '').length === 1 && q.startsWith(p[0]);
  if (l1 && l2 && l1 !== l2) add(-40, 'different last names');
  else if (l1 && l2 && f1 && f2) {
    if (f1 === f2) add(30, 'same name');
    else if ((s.nicknames[f1] ?? f1) === (s.nicknames[f2] ?? f2) || initial(f1, f2) || initial(f2, f1)) add(20, 'same last name and a matching short first name');
    else add(-30, 'different first names');
  }
  const [d1, d2] = [a, b].map((c) => domainOf(c.email)).map((d) => (s.freeDomains.includes(d) ? '' : d));
  if (d1 && d1 === d2) add(20, 'same company domain');
  else if (d1 && d2) add(-10, 'different company domains');
  return { score: found.reduce((t, x) => t + x.points, 0), evidence: found.map((x) => `${x.note} (${x.points > 0 ? '+' : ''}${x.points})`).join(', ') };
}

function blockedBecause(a, b, s) {
  if (a.customerId && b.customerId && a.customerId !== b.customerId) return `they are two billing customers, ${[a.customerId, b.customerId].sort().join(' and ')}`;
  return a.mergeCount + b.mergeCount + 1 > s.mergeLimit ? `HubSpot allows ${s.mergeLimit} merges for one record` : null;
}

// Keep the record with the most to lose. The oldest wins a tie.
function order(a, b) {
  const value = (c) => [c.customerId ? 1 : 0, STAGES.indexOf(c.stage), c.deals, -Date.parse(c.createdAt)];
  const [x, y] = [value(a), value(b)];
  const i = x.findIndex((v, n) => v !== y[n]);
  return (i === -1 ? a.id < b.id : x[i] > y[i]) ? [a, b] : [b, a];
}

function propose(a, b, now, s) {
  const { score, evidence } = compare(a, b, s);
  const [keep, gone] = order(a, b);
  const [k, g] = [fields(keep), fields(gone)];
  const lost = Object.keys(k).filter((f) => f !== 'email' && g[f] && k[f] && k[f].toLowerCase() !== g[f].toLowerCase()).map((f) => `${f}: ${g[f]}`);
  const warnings = [
    ...(keep.ownerId && gone.ownerId && keep.ownerId !== gone.ownerId ? ['they have different owners'] : []),
    ...(keep.optedOut !== gone.optedOut ? [`${label(keep.optedOut ? keep : gone)} opted out of email, so check consent after the merge`] : []),
    ...(keep.deals && gone.deals ? [`both have deals (${keep.deals} and ${gone.deals})`] : []),
  ];
  const link = (c) => `https://app.hubspot.com/contacts/${s.portalId}/record/0-1/${c.id}`;
  return { addedAt: now, pairKey: pairKey(a.id, b.id), confidence: score >= s.likelyScore ? 'likely' : 'possible', score, keepId: keep.id, mergeId: gone.id, keep: label(keep), merge: label(gone), evidence,
    warnings: warnings.join('; '), lost: lost.join('; '), keepLink: link(keep), mergeLink: link(gone), fingerprint: fingerprint(a, b), decision: '', decidedBy: '' };
}

module.exports = function run({ now, queue, results, records, candidates, settings: s }) {
  const merges = [], outcomes = [], problems = [], proposals = [], pairs = [];
  const used = new Set();
  let waiting = 0;
  const live = (id) => records.find((r) => r.askedId === id)?.contact ?? null;

  for (const q of queue.filter((x) => x.decision)) {
    const close = (outcome, detail) => outcomes.push({ loggedAt: now, pairKey: q.pairKey, outcome, keepId: q.keepId, mergeId: q.mergeId, decidedBy: q.decidedBy, detail });
    if (!['merge', 'swap', 'keep both'].includes(q.decision)) { problems.push(`${q.pairKey}: "${q.decision}" is not merge, swap or keep both`); continue; }
    if (!q.decidedBy) { problems.push(`${q.pairKey}: decidedBy is empty`); continue; }
    if (q.decision === 'keep both') { close('kept separate', ''); continue; }
    const [keep, gone] = (q.decision === 'swap' ? [q.mergeId, q.keepId] : [q.keepId, q.mergeId]).map(live);
    if (!keep || !gone) { close('changed', 'one of the records no longer exists'); continue; }
    if (keep.id === gone.id) { close('changed', `both are already record ${keep.id}`); continue; }
    if (pairKey(keep.id, gone.id) !== q.pairKey || fingerprint(keep, gone) !== q.fingerprint) {
      close('changed', 'a record changed after the pair was listed, so it needs a new look');
      pairs.push([keep, gone]);
      continue;
    }
    const block = blockedBecause(keep, gone, s);
    if (block) { close('blocked', block); continue; }
    // A merge can give the surviving record a new ID, so each record takes part in one merge per run.
    if (merges.length >= s.maxMerges || used.has(keep.id) || used.has(gone.id)) { waiting += 1; continue; }
    used.add(keep.id).add(gone.id);
    const saved = { ...fields(gone), stage: gone.stage, 'opted out': gone.optedOut, created: gone.createdAt };
    merges.push({ pairKey: q.pairKey, keepId: keep.id, mergeId: gone.id, decidedBy: q.decidedBy, backup: Object.entries(saved).map(([f, v]) => `${f}: ${v}`).join('\n') });
  }

  // A pair is listed again only if its last result was "changed" or "failed".
  const reopened = outcomes.filter((o) => o.outcome === 'changed').map((o) => o.pairKey);
  const seen = new Set([...results.filter((r) => !['changed', 'failed'].includes(r.outcome)).map((r) => r.pairKey), ...queue.map((q) => q.pairKey).filter((p) => !reopened.includes(p))]);
  for (const c of candidates) for (const other of c.lookalikes) pairs.push([c.contact, other]);
  for (const [a, b] of pairs) {
    const key = pairKey(a.id, b.id);
    if (a.id === b.id || seen.has(key) || used.has(a.id) || used.has(b.id)) continue;
    seen.add(key);
    const p = propose(a, b, now, s);
    if (p.score < s.possibleScore) continue;
    const block = blockedBecause(a, b, s);
    if (block) outcomes.push({ loggedAt: now, pairKey: key, outcome: 'blocked', keepId: p.keepId, mergeId: p.mergeId, decidedBy: '', detail: block });
    else proposals.push(p);
  }
  proposals.sort((a, b) => b.score - a.score || (a.pairKey < b.pairKey ? -1 : 1));
  const added = proposals.slice(0, s.maxProposals);

  const old = queue.filter((q) => !q.decision && (Date.parse(now) - Date.parse(q.addedAt)) / DAY > s.remindDays).length;
  const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const lines = [
    ...(added.length ? [`- ${count(added.length, 'new pair', 'new pairs')} to review, ${added.filter((p) => p.confidence === 'likely').length} likely`, ...added.slice(0, 5).map((p) => `    ${slackSafe(p.merge)} into ${slackSafe(p.keep)}: ${p.evidence}`)] : []),
    ...(merges.length ? [`- ${count(merges.length, 'approved merge', 'approved merges')} running now`] : []),
    ...(waiting ? [`- ${count(waiting, 'approved merge waits', 'approved merges wait')} for the next run`] : []),
    ...outcomes.filter((o) => o.outcome !== 'kept separate').map((o) => `- ${o.pairKey} ${o.outcome}: ${slackSafe(o.detail)}`),
    ...(old ? [`- ${count(old, 'pair has', 'pairs have')} waited more than ${s.remindDays} days for a decision`] : []),
    ...problems.map((p) => `- Cannot read the decision for ${slackSafe(p)}`),
  ];
  return { merges, outcomes, proposals: added, notListed: proposals.length - added.length, waiting, problems, digest: lines.length ? `Duplicate contacts\n${lines.join('\n')}` : null };
};
