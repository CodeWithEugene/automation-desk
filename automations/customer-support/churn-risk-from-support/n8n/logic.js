'use strict';

const DAY = 86_400_000;
const squash = (s) => s.toLowerCase().replace(/[ \t\r\n]+/g, ' ').trim();
const POINTS = { cancel: 35, competitor: 20 };
const LABEL = { cancel: 'talks about leaving', competitor: 'mentions an alternative' };

module.exports = function run({ now, truncated, accounts, tickets, readings, flags, settings }) {
  const age = (t) => (Date.parse(now) - Date.parse(t)) / DAY;
  const rows = accounts.map((a) => {
    const own = tickets.filter((t) => t.orgId === a.orgId);
    const recent = own.filter((t) => age(t.createdAt) <= settings.windowDays);
    const prior = own.filter((t) => age(t.createdAt) > settings.windowDays && age(t.createdAt) <= 2 * settings.windowDays);
    const signals = [];
    const add = (points, text) => signals.push({ points, text });
    if (recent.length >= 3 && recent.length >= 2 * prior.length) add(25, `${recent.length} tickets in ${settings.windowDays} days, ${prior.length} in the period before`);
    // A cut-off export would look like silence, so silence is only trusted when every ticket was read.
    if (!truncated && prior.length >= 5 && !recent.length) add(20, `no tickets at all after ${prior.length} in the period before`);
    const reopened = recent.filter((t) => t.reopens > 0);
    if (reopened.length >= 2) add(20, `${reopened.length} tickets were reopened`);
    const bad = recent.filter((t) => t.csat === 'bad');
    if (bad.length) add(Math.min(30, 15 * bad.length), `${bad.length} bad satisfaction rating(s)`);
    const stuck = own.filter((t) => ['urgent', 'high'].includes(t.priority) && !['solved', 'closed'].includes(t.status) && age(t.createdAt) > settings.stuckDays);
    if (stuck.length) add(15, `${stuck.length} high priority ticket(s) open for over ${settings.stuckDays} days`);

    const reading = readings.find((r) => r.orgId === a.orgId);
    const seen = [];
    for (const s of reading?.signals ?? []) {
      const source = recent.find((t) => t.id === s.ticketId);
      // A claim only counts when its quote is really in that ticket.
      if (!POINTS[s.kind] || seen.includes(s.kind) || !source || squash(s.quote).length < 15 || !squash(source.text).includes(squash(s.quote))) continue;
      seen.push(s.kind);
      add(POINTS[s.kind], `${LABEL[s.kind]} in ticket ${s.ticketId}: "${s.quote}"`);
    }
    const unread = Boolean(reading?.error);

    const days = a.renewalDate ? (Date.parse(a.renewalDate) - Date.parse(now.slice(0, 10))) / DAY : null;
    const renewing = days !== null && days >= 0 && days <= settings.renewalDays;
    const base = signals.reduce((s, x) => s + x.points, 0);
    const score = Math.min(100, Math.round(renewing ? base * 1.5 : base));
    let tier = score >= settings.highScore ? 'high' : score >= settings.watchScore ? 'watch' : 'healthy';
    if (unread && tier === 'healthy') tier = 'watch';
    const why = signals.map((s) => s.text);
    if (renewing) why.push(`renews in ${days} days`);
    if (unread) why.push('ticket text could not be read, check it by hand');

    const history = flags.filter((f) => f.orgId === a.orgId);
    const last = history.filter((f) => f.tier === 'high').sort((x, y) => (x.flaggedAt < y.flaggedAt ? -1 : 1)).at(-1);
    const repeat = tier === 'high' && last !== undefined && age(last.flaggedAt) < settings.quietDays && score < last.score + settings.worseBy;
    const escalate = tier !== 'healthy' && last !== undefined && !last.acknowledgedAt && age(last.flaggedAt) >= settings.ackDays
      && !history.some((f) => f.tier === 'escalated' && f.flaggedAt > last.flaggedAt);
    return { orgId: a.orgId, name: a.name, owner: a.owner, arr: a.arr, score, tier, repeat, escalate, why, lastFlaggedAt: last?.flaggedAt ?? null };
  });
  const byRisk = [...rows].sort((a, b) => b.score - a.score || b.arr - a.arr || a.orgId - b.orgId);
  const describe = (r) => `${r.name} (score ${r.score}, ARR ${r.arr}): ${r.why.join('; ')}`;
  const alerts = byRisk.filter((r) => r.tier === 'high' && !r.repeat).map((r) => ({ orgId: r.orgId, name: r.name, owner: r.owner, score: r.score,
    subject: `Churn risk: ${r.name} (${r.score})`, body: `${describe(r)}\n\nPlease talk to them this week, then put a date in acknowledgedAt on the Flags tab.` }));
  const watch = byRisk.filter((r) => r.tier === 'watch' && !r.escalate);
  const escalations = byRisk.filter((r) => r.escalate).map((r) => ({ orgId: r.orgId, score: r.score,
    text: `Nobody acknowledged the churn flag of ${r.lastFlaggedAt.slice(0, 10)} for ${r.name} (owner ${r.owner}). Now: ${describe(r)}` }));
  const record = [...alerts.map((a) => ({ orgId: a.orgId, flaggedAt: now, score: a.score, tier: 'high' })), ...escalations.map((e) => ({ orgId: e.orgId, flaggedAt: now, score: e.score, tier: 'escalated' }))];
  return {
    alerts, escalations, record,
    digest: watch.length ? `Accounts to watch:\n${watch.map((r) => `- ${describe(r)}`).join('\n')}` : '',
    scores: byRisk.map((r) => ({ orgId: r.orgId, score: r.score, tier: r.tier })),
    summary: { loggedAt: now, accounts: rows.length, high: rows.filter((r) => r.tier === 'high').length, watch: rows.filter((r) => r.tier === 'watch').length, alerted: alerts.length, incomplete: truncated ? 'yes' : 'no' },
  };
};
