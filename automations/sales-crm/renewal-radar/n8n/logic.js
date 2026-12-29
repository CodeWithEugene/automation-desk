'use strict';

const dayOf = (d) => Date.parse(`${d.slice(0, 10)}T00:00:00Z`) / 864e5;
const dateOf = (n) => new Date(n * 864e5).toISOString().slice(0, 10);
const round = (n) => Math.round(n + Number.EPSILON);
const safe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const count = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;
const sum = (list) => round(list.reduce((s, a) => s + (a.value ?? 0), 0));

// Evidence that the customer may leave. Every point carries its reason.
function judge(a, today, rules) {
  const found = [];
  const add = (points, reason) => found.push({ points, reason });
  if (!a.usage) add(1, 'no usage data');
  else if (a.usage.now === 0) add(4, 'nobody used the product in 28 days');
  else {
    const change = a.usage.before > 0 ? round((a.usage.now / a.usage.before - 1) * 100) : 0;
    if (change <= -rules.usageDropPct) add(3, `active users down ${-change}% (${a.usage.before} to ${a.usage.now})`);
    else if (change <= -rules.usageDropPct / 2) add(1, `active users down ${-change}%`);
    if (a.seats > 0 && (a.usage.now / a.seats) * 100 < rules.lowSeatPct) add(2, `${a.usage.now} of ${a.seats} seats used`);
  }
  const urgent = a.tickets.filter((t) => ['HIGH', 'URGENT'].includes(t.priority)).length;
  const old = a.tickets.filter((t) => today - dayOf(t.createdOn) > 14).length;
  if (urgent) add(2, `${count(urgent, 'urgent ticket')} open`);
  if (old) add(1, `${count(old, 'ticket')} open for over 14 days`);
  const late = a.unpaidSince.length ? today - dayOf(a.unpaidSince[0]) : 0;
  if (late > 0) add(late > rules.overdueDays ? 2 : 1, `invoice ${count(late, 'day')} overdue`);
  const points = found.reduce((s, f) => s + f.points, 0);
  return { points, level: points >= rules.highRisk ? 'high' : points >= rules.mediumRisk ? 'medium' : 'low', reasons: found.map((f) => f.reason) };
}

// The date that matters is the last day on which the customer can still leave or must sign.
function place(a, today, level, rules) {
  const end = dayOf(a.endDate);
  const decision = a.autoRenews ? end - (a.noticeDays ?? rules.defaultNoticeDays) : end;
  const daysLeft = decision - today;
  if (a.renewal.wonOn && dayOf(a.renewal.wonOn) >= end - rules.renewedWithinDays) return { decision, daysLeft, stage: 'renewed', milestone: -1 };
  if (daysLeft < 0) return { decision, daysLeft, stage: a.autoRenews ? 'rolled' : 'lapsed', milestone: 0 };
  const passed = [...rules.milestones, ...(level === 'high' ? rules.earlyMilestones : [])].filter((m) => daysLeft <= m);
  return { decision, daysLeft, stage: 'open', milestone: passed.length ? Math.min(...passed) : null };
}

function action(a, p, level, today, rules) {
  if (p.milestone === null) return 'none';
  if (!a.last || p.milestone < a.last.milestone) return p.stage === 'open' ? 'milestone' : p.stage;
  if (p.stage === 'open' && level === 'high' && a.last.level !== 'high') return 'risk rose';
  if (p.stage === 'lapsed' && today - dayOf(a.last.alertedOn) >= rules.repeatDays) return 'lapsed';
  return 'none';
}

module.exports = function run({ now, owners, accounts, rules }) {
  const today = dayOf(now);
  const names = new Map(owners.map((o) => [o.id, o.name]));
  const weekday = (today + 4) % 7; // 1970-01-01 was a Thursday, and 0 is Sunday
  const workday = (n) => { const d = (n + 4) % 7; return d === 6 ? n + 2 : d === 0 ? n + 1 : n; };
  const money = (v) => (v === null ? 'value unknown' : `${rules.currency} ${round(v)}`);

  const rows = accounts.map((a) => {
    const risk = judge(a, today, rules);
    const p = place(a, today, risk.level, rules);
    return { ...a, ...risk, ...p, decisionDate: dateOf(p.decision), ownerId: names.has(a.ownerId) ? a.ownerId : null, action: action(a, p, risk.level, today, rules) };
  }).sort((x, y) => x.daysLeft - y.daysLeft || (x.id < y.id ? -1 : 1));

  const line = (r) => {
    const guess = r.autoRenews && r.noticeDays === null ? ` Notice period is missing, so ${rules.defaultNoticeDays} days is assumed.` : '';
    const why = r.reasons.length ? `Risk ${r.level}: ${r.reasons.join('; ')}.` : 'No risk signs.';
    if (r.stage === 'renewed') return `renewal was won on ${r.renewal.wonOn}, but the contract still ends ${r.endDate}. Please enter the new end date.`;
    if (r.stage === 'rolled') return `notice deadline ${r.decisionDate} has passed, so the contract rolls over after ${r.endDate}. Please confirm and enter the new end date.${guess}`;
    if (r.stage === 'lapsed') return `contract ended ${count(-r.daysLeft, 'day')} ago (${r.endDate}) with no renewal won. ${why}`;
    const when = r.autoRenews ? `${count(r.daysLeft, 'day')} until the notice deadline ${r.decisionDate} (contract ends ${r.endDate})` : `${count(r.daysLeft, 'day')} until the contract ends on ${r.endDate}`;
    return `${when}. ${why}${r.action === 'risk rose' ? ' The risk is new since the last alert.' : ''}${guess}`;
  };
  const subjects = { milestone: 'Prepare renewal', 'risk rose': 'Renewal at risk', lapsed: 'Contract has lapsed', rolled: 'Confirm rollover', renewed: 'Update contract end date' };

  const due = rows.filter((r) => r.action !== 'none');
  const groups = [...new Set(due.map((r) => r.ownerId))].sort((x, y) => (x === null) - (y === null) || (x < y ? -1 : 1));
  const messages = groups.map((id) => {
    const mine = due.filter((r) => r.ownerId === id);
    const head = id === null ? `*No active owner*: ${count(mine.length, 'contract')} to assign` : `*${safe(names.get(id))}*: ${count(mine.length, 'contract')} to act on`;
    return { ownerId: id, orphan: id === null, text: [head, ...mine.map((r) => `• *${safe(r.name)}* (${money(r.value)}): ${line(r)}`)].join('\n') };
  });

  const asked = rows.filter((r) => r.stage === 'open' && r.level === 'high' && r.daysLeft <= rules.sponsorDays && !['approved', 'declined'].includes(r.last?.sponsor));
  const near = rows.filter((r) => r.stage === 'open' && r.daysLeft <= 90);
  const lapsed = rows.filter((r) => r.stage === 'lapsed');
  const at = (level) => near.filter((r) => r.level === level);
  return {
    accounts: rows.map((r) => ({ id: r.id, name: r.name, stage: r.stage, level: r.level, points: r.points, reasons: r.reasons, decisionDate: r.decisionDate, daysLeft: r.daysLeft, milestone: r.milestone, action: r.action })),
    newDeals: due.filter((r) => ['open', 'lapsed'].includes(r.stage) && !r.renewal.open).map((r) => ({ companyId: r.id, name: `${r.name} renewal ${r.endDate}`, amount: r.value, closeDate: r.stage === 'lapsed' ? dateOf(today) : r.decisionDate, ownerId: r.ownerId })),
    tasks: due.map((r) => ({
      companyId: r.id, ownerId: r.ownerId, subject: `${subjects[r.action]}: ${r.name}`, body: line(r), priority: r.level === 'high' || r.stage === 'lapsed' || (r.stage === 'open' && r.daysLeft <= 14) ? 'HIGH' : 'MEDIUM',
      dueAt: `${dateOf(workday(r.stage === 'open' && r.daysLeft <= 7 ? today : today + 2))}T09:00:00.000Z`,
    })),
    messages,
    saves: due.map((r) => ({ companyId: r.id, endDate: r.endDate, milestone: r.milestone, level: r.level, alertedOn: dateOf(today) })),
    sponsor: {
      text: asked.length ? [`${count(asked.length, 'high-risk renewal')} worth ${money(sum(asked))} must be decided within ${rules.sponsorDays} days. Assign the executive sponsor?`, ...asked.map((r) => `• *${safe(r.name)}* (${money(r.value)}): ${line(r)}`)].join('\n') : '',
      accounts: asked.map((r) => ({ companyId: r.id, endDate: r.endDate, subject: `Sponsor call: ${r.name}`, body: line(r), priority: 'HIGH', dueAt: `${dateOf(workday(today + 2))}T09:00:00.000Z` })),
    },
    summary: weekday === rules.summaryWeekday ? `*Renewals decided in the next 90 days*: ${near.length} worth ${money(sum(near))}\nHigh risk: ${at('high').length} worth ${money(sum(at('high')))}\nMedium risk: ${at('medium').length} worth ${money(sum(at('medium')))}\nLapsed without a renewal: ${lapsed.length} worth ${money(sum(lapsed))}` : null,
  };
};
