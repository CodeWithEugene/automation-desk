'use strict';

const lower = (s) => String(s ?? '').toLowerCase();
const DAY = 86400000;
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

function quarter(now) {
  return `${now.slice(0, 4)}-Q${Math.floor((Number(now.slice(5, 7)) - 1) / 3) + 1}`;
}

// Every account becomes one line with what is known about it and a suggested decision.
function review(data, campaign) {
  const { now, apps, accounts, lastUse, truncated, roster, settings } = data;
  const people = new Map(roster.map((p) => [lower(p.email), p]));
  const service = settings.serviceAccounts.map(lower);
  const used = new Set(lastUse.map((u) => `${u.appId}|${u.userId}`));
  const holds = new Set(accounts.map((a) => `${a.appId}|${lower(a.username)}`));
  return accounts.map((a) => {
    const app = apps.find((x) => x.appId === a.appId);
    const user = lower(a.username);
    const person = people.get(user);
    const flags = [];
    if (service.includes(user)) flags.push('service account');
    else if (!person) flags.push('no HR record');
    else if (person.status !== 'active') flags.push('has left');
    if (/admin|owner/i.test(a.role ?? '')) flags.push('privileged role');
    const old = Date.parse(now) - Date.parse(a.created) > settings.unusedDays * DAY;
    if (old && !used.has(`${a.appId}|${a.userId}`)) flags.push(truncated.includes(a.appId) ? 'usage unknown' : `no sign-in for ${settings.unusedDays} days`);
    for (const [x, y] of settings.conflicts) {
      const other = a.appId === x ? y : a.appId === y ? x : null;
      if (other && holds.has(`${other}|${user}`)) flags.push(`also has ${apps.find((p) => p.appId === other)?.app ?? other}`);
    }
    let suggestion = flags.length ? 'check' : 'keep';
    if (flags.includes('has left') || flags.includes('no HR record') || flags.some((f) => f.startsWith('no sign-in'))) suggestion = 'revoke';
    // Nobody reviews their own access.
    const reviewer = lower(app.reviewer) === user ? lower(app.backup) : lower(app.reviewer);
    return { campaign, itemId: `${campaign}:${a.appId}:${a.userId}`, app: app.app, appId: a.appId, userId: a.userId, username: user, role: a.role ?? '', flags: flags.join(', '), suggestion, reviewer, decision: '', decidedBy: '' };
  }).sort((a, b) => order(a.itemId, b.itemId));
}

const line = (i) => `- ${i.username} in ${i.app}${i.role ? ` (${i.role})` : ''}: suggested ${i.suggestion}${i.flags ? `. ${i.flags}` : ''} [${i.itemId}]`;
// Stored items carry no suggestion, so a chaser names only the account.
const pendingLine = (i) => `- ${i.username} in ${i.app} [${i.itemId}]`;

function perPerson(items, address, subject, intro, describe) {
  const groups = new Map();
  for (const i of items) groups.set(address(i), [...(groups.get(address(i)) ?? []), i]);
  return [...groups].sort((a, b) => order(a[0], b[0])).map(([to, list]) => ({ to, subject, text: [intro, ...list.map(describe)].join('\n') }));
}

module.exports = function run(data) {
  const { now, apps, accounts, items, events, settings } = data;
  const out = { phase: 'idle', campaign: null, day: 0, newItems: [], emails: [], revocations: [], events: [], leavers: '', summary: '' };
  const closed = new Set(events.filter((e) => e.event === 'closed').map((e) => e.campaign));
  const open = events.filter((e) => e.event === 'opened' && !closed.has(e.campaign)).at(-1);
  const stamp = (campaign, event, itemId = '') => ({ campaign, event, itemId, at: now });

  if (!open) {
    const campaign = quarter(now);
    out.campaign = campaign;
    if (closed.has(campaign)) return { ...out, summary: `${campaign} is already closed.` };
    const lines = review(data, campaign);
    const leavers = lines.filter((i) => i.flags.includes('has left'));
    return { ...out, phase: 'open', newItems: lines,
      emails: perPerson(lines, (i) => i.reviewer, `Access review ${campaign}`, `Set decision (keep or revoke) and decidedBy (your address) in the Items tab within ${settings.remindDay} days.`, line),
      leavers: leavers.length ? `People who have left still hold access:\n${leavers.map(line).join('\n')}` : '',
      events: [stamp(campaign, 'opened')], summary: `${campaign} opened: ${lines.length} account(s), ${lines.filter((i) => i.suggestion !== 'keep').length} need attention.` };
  }

  const campaign = open.campaign;
  const day = Math.floor((Date.parse(now) - Date.parse(open.at)) / DAY);
  const mine = items.filter((i) => i.campaign === campaign);
  const present = new Set(accounts.map((a) => `${a.appId}|${a.userId}`));
  const exists = (i) => present.has(`${i.appId}|${i.userId}`);
  const valid = (i) => ['keep', 'revoke'].includes(lower(i.decision)) && lower(i.decidedBy) !== '' && lower(i.decidedBy) !== lower(i.username);
  // An account that is already gone needs no decision.
  const pending = mine.filter((i) => exists(i) && !valid(i));
  const toRevoke = mine.filter((i) => exists(i) && valid(i) && lower(i.decision) === 'revoke');
  const revocations = toRevoke.map((i) => ({ appId: i.appId, userId: i.userId, app: i.app, username: i.username }));
  const logged = new Set(events.filter((e) => e.campaign === campaign).map((e) => `${e.event}|${e.itemId ?? ''}`));
  const verified = mine.filter((i) => !exists(i) && valid(i) && lower(i.decision) === 'revoke' && !logged.has(`verified|${i.itemId}`));
  const newEvents = verified.map((i) => stamp(campaign, 'verified', i.itemId));
  const base = { ...out, campaign, day, revocations };

  if ((!pending.length && !toRevoke.length) || day >= settings.closeDay) {
    const removed = mine.filter((i) => valid(i) && lower(i.decision) === 'revoke' && !exists(i)).length;
    const exceptions = [...pending.map((i) => `No decision: ${i.username} in ${i.app}`), ...toRevoke.map((i) => `Revocation not yet confirmed: ${i.username} in ${i.app}`)];
    const text = [`Access review ${campaign} closed on day ${day}.`, `Accounts reviewed: ${mine.length}. Kept: ${mine.filter((i) => valid(i) && lower(i.decision) === 'keep').length}. Removed and confirmed: ${removed}. Exceptions: ${exceptions.length}.`, ...exceptions].join('\n');
    return { ...base, phase: 'close', emails: [{ to: settings.auditor, subject: `Access review ${campaign} evidence`, text }], events: [...newEvents, stamp(campaign, 'closed')], summary: text };
  }

  let emails = [];
  if (pending.length && day >= settings.escalateDay && !logged.has('escalated|')) {
    emails = perPerson(pending, (i) => lower(apps.find((a) => a.appId === i.appId)?.backup ?? settings.auditor), `Overdue access review ${campaign}`, `These have had no valid decision for ${day} days. You are the backup reviewer.`, pendingLine);
    newEvents.push(stamp(campaign, 'escalated'));
  } else if (pending.length && day >= settings.remindDay && day < settings.escalateDay && !logged.has('reminded|')) {
    const chase = (i) => {
      const app = apps.find((a) => a.appId === i.appId);
      return lower(lower(app.reviewer) === lower(i.username) ? app.backup : app.reviewer);
    };
    emails = perPerson(pending, chase, `Reminder: access review ${campaign}`, 'These still need a decision and your address in decidedBy. Deciding on your own access does not count.', pendingLine);
    newEvents.push(stamp(campaign, 'reminded'));
  }
  return { ...base, phase: 'followup', emails, events: newEvents, summary: `${campaign} day ${day}: ${pending.length} undecided, ${revocations.length} to remove, ${verified.length} newly confirmed.` };
};
