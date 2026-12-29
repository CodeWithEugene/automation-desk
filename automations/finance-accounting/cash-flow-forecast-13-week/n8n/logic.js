'use strict';

const WEEKS = 13;
const STEP = { once: null, week: { days: 7 }, '2 weeks': { days: 14 }, month: { months: 1 }, quarter: { months: 3 }, year: { months: 12 } };
const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const num = (d) => Date.parse(`${d}T00:00:00Z`) / 86400000;
const iso = (n) => new Date(n * 86400000).toISOString().slice(0, 10);
const show = (n) => (round(n, 0) + 0).toLocaleString('en-US');
const sum = (list) => list.reduce((s, x) => s + x.amount, 0);
const bigger = (a, b) => b.amount - a.amount || (a.number < b.number ? -1 : 1);

function median(values) {
  const v = [...values].sort((a, b) => a - b), m = Math.floor(v.length / 2);
  return round(v.length % 2 ? v[m] : (v[m - 1] + v[m]) / 2, 0);
}

// Same day of a later month, or its last day when that month is shorter.
function addMonths(day, n) {
  const [y, m, d] = day.split('-').map(Number), last = new Date(Date.UTC(y, m + n, 0)).getUTCDate();
  return Date.UTC(y, m - 1 + n, Math.min(d, last)) / 86400000;
}

function occurrences(item, from, to) {
  const step = STEP[item.every], out = [];
  for (let i = 0; ; i += 1) {
    const day = !step ? num(item.firstDate) : step.days ? num(item.firstDate) + i * step.days : addMonths(item.firstDate, i * step.months);
    if (day >= to) break;
    if (day >= from) out.push(day);
    if (!step) break;
  }
  return out;
}

// Weekly totals and the running balance. `slip` makes receipts later, `moved` gives bills a new pay day.
function project(opening, start, receipts, payments, slip, moved) {
  let closing = opening;
  return Array.from({ length: WEEKS }, (_, w) => {
    const inWeek = (day) => Math.floor((day - start) / 7) === w;
    const came = round(sum(receipts.filter((r) => inWeek(r.day + slip))));
    const went = round(sum(payments.filter((p) => inWeek(moved[p.id] ?? p.day))));
    closing = round(closing + came - went);
    return { weekOf: iso(start + w * 7), receipts: came, payments: went, closing };
  });
}
const lowest = (weeks) => weeks.reduce((best, w, i) => (w.closing < weeks[best].closing ? i : best), 0);

function check(bank, plan) {
  const problems = bank.length ? [] : ['Xero returned no bank balances'];
  for (const p of plan) {
    if (!(p.every in STEP)) problems.push(`${p.name}: "${p.every}" is not a known interval`);
    if (!(p.amount > 0)) problems.push(`${p.name}: the amount must be above 0`);
    if (!/^\d{4}-\d\d-\d\d$/.test(p.firstDate)) problems.push(`${p.name}: the first date must look like 2026-01-31`);
    if (!['in', 'out'].includes(p.direction)) problems.push(`${p.name}: the direction must be in or out`);
  }
  return problems;
}

module.exports = function run({ weekStart, currency, bank, receivables, payables, history, plan, terms, previous, settings }) {
  const start = num(weekStart), end = start + WEEKS * 7, floor = settings.minimumCash;
  const problems = check(bank, plan);
  if (problems.length) {
    return { status: 'blocked', weekStart, problems, weeks: [], chase: [], deferrals: [], message: `The cash forecast for the week of ${weekStart} was not made.\n${problems.map((p) => `- ${p}`).join('\n')}` };
  }

  // Customers pay when they usually pay, not when the invoice says.
  const usualDelay = (rows) => (rows.length >= 3 ? Math.max(0, median(rows.map((h) => h.daysLate))) : null);
  const receipts = [], doubtful = [], overdue = [];
  for (const r of receivables) {
    const daysOverdue = start - num(r.dueDate);
    if (daysOverdue > 0) overdue.push({ number: r.number, contact: r.contact, amount: r.amount, daysOverdue });
    if (daysOverdue > settings.doubtfulAfterDays) { doubtful.push(r); continue; }
    const usual = num(r.dueDate) + (usualDelay(history.filter((h) => h.contact === r.contact)) ?? usualDelay(history) ?? 0);
    const promised = r.expectedDate && num(r.expectedDate) >= start ? num(r.expectedDate) : null;
    receipts.push({ amount: r.amount, day: promised ?? (usual >= start ? usual : start + 7) });
  }
  const bills = payables.map((b) => ({ ...b, day: Math.max(start, num(b.plannedDate ?? b.dueDate)) }));
  const payments = [...bills];
  for (const p of plan) {
    for (const day of occurrences(p, start, end)) {
      if (p.direction === 'in') receipts.push({ amount: p.amount, day });
      // When the real bill has arrived, the planned one would count twice.
      else if (!bills.some((b) => p.contact && b.contact === p.contact && Math.abs(b.day - day) <= 10)) payments.push({ amount: p.amount, day });
    }
  }

  const opening = round(bank.reduce((s, b) => s + b.balance, 0));
  const base = project(opening, start, receipts, payments, 0, {});
  const stressed = project(opening, start, receipts, payments, settings.slipDays, {});
  const low = lowest(base), late = lowest(stressed);
  const breach = base.findIndex((w) => w.closing < floor);
  const errorPct = previous && previous.closing > 0 ? round((opening / previous.closing - 1) * 100, 1) : null;
  const unreliable = errorPct !== null && Math.abs(errorPct) > settings.maxErrorPct;

  let status = 'ok';
  if (breach >= 0) status = breach < settings.urgentWeeks ? 'urgent' : 'act';
  else if (stressed[late].closing < floor || unreliable) status = 'watch';

  // Move bills past the low week, largest first, and never later than the supplier accepts.
  const deferrals = [], moved = {}, target = start + (low + 1) * 7;
  let gap = breach >= 0 ? floor - base[low].closing : 0;
  const movable = bills.filter((b) => { const t = terms.find((x) => x.contact === b.contact); return t && b.day < target && b.day + t.maxDeferDays >= target; });
  for (const b of movable.sort(bigger)) {
    if (gap <= 0) break;
    moved[b.id] = target;
    gap -= b.amount;
    deferrals.push({ id: b.id, number: b.number, contact: b.contact, amount: b.amount, from: iso(b.day), to: iso(target) });
  }
  const after = project(opening, start, receipts, payments, 0, moved);
  const lowAfter = after[lowest(after)].closing;
  const chase = overdue.sort(bigger).slice(0, 10);

  const weeks = base.map((w, i) => ({ madeOn: weekStart, ...w, closingIfLate: stressed[i].closing }));
  const message = [
    `13-week cash forecast from ${weekStart}, in ${currency}`,
    `Cash today: ${show(opening)}. Lowest: ${show(base[low].closing)} in the week of ${base[low].weekOf}. If customers pay ${settings.slipDays} days later: ${show(stressed[late].closing)} in the week of ${stressed[late].weekOf}. Floor: ${show(floor)}.`,
    ...(breach >= 0 ? [`Cash falls below the floor in the week of ${base[breach].weekOf}. The gap at the lowest point is ${show(floor - base[low].closing)}.`] : []),
    ...(errorPct === null ? [] : [`Cash today is ${errorPct.toFixed(1)}% away from last week's forecast${unreliable ? `, above the ${settings.maxErrorPct}% limit. Find out what was missed` : ''}.`]),
    ...(doubtful.length ? [`Not counted: ${doubtful.length} invoice(s) worth ${show(sum(doubtful))}, more than ${settings.doubtfulAfterDays} days overdue.`] : []),
  ].join('\n');
  return {
    status, weekStart, problems, opening, lowest: base[low].closing, lowestWeek: base[low].weekOf, lowestIfLate: stressed[late].closing, errorPct, doubtfulTotal: round(sum(doubtful)),
    weeks, chase, deferrals, lowAfter, message,
    table: ['Week of | In | Out | Closing | Closing if late', ...weeks.map((w) => [w.weekOf, ...[w.receipts, w.payments, w.closing, w.closingIfLate].map(show)].join(' | '))].join('\n'),
    chaseText: `Overdue invoices to chase this week, largest first:\n${chase.map((c) => `- ${c.number}, ${c.contact}: ${currency} ${show(c.amount)}, ${c.daysOverdue} days overdue`).join('\n')}`,
    askText: `Move these supplier payments to protect cash?\n${deferrals.map((d) => `- ${d.number}, ${d.contact}: ${currency} ${show(d.amount)}, from ${d.from} to ${d.to}`).join('\n')}\nThe lowest balance would go from ${show(base[low].closing)} to ${show(lowAfter)} (floor ${show(floor)}). Agree the new dates with the suppliers first.`,
  };
};
