'use strict';

const DAY = 86400000;
const round = (n, d = 0) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const monthNo = (m) => Number(m.slice(0, 4)) * 12 + Number(m.slice(5, 7)) - 1;
const RANK = { ok: 0, projected: 1, near: 2, crossed: 3 };

// The month ranges [first, last] each kind of rule looks at, ending with the last complete month.
function windows(kind, last) {
  const year = Math.floor(last.now / 12);
  const thisYear = { label: `${year}`, first: year * 12, last: last.done, current: true };
  const lastYear = { label: `${year - 1}`, first: (year - 1) * 12, last: (year - 1) * 12 + 11 };
  if (kind === 'previous_year') return [lastYear];
  if (kind === 'current_or_previous_year') return last.done >= year * 12 ? [thisYear, lastYear] : [lastYear];
  if (kind === 'rolling_12') return [{ label: 'last 12 months', first: last.done - 11, last: last.done }];
  if (kind === 'ny_quarters') {
    // New York sales tax quarters end in February, May, August and November.
    let end = last.done;
    while (![1, 4, 7, 10].includes(end % 12)) end -= 1;
    return [{ label: 'last four sales tax quarters', first: end - 11, last: end }];
  }
  return null;
}

module.exports = function run({ now, rules, registrations, sales, memory, settings }) {
  const nowMonth = monthNo(now);
  const last = { now: nowMonth, done: nowMonth - 1 };
  const registered = new Set(registrations);
  const before = new Map(memory.map((m) => [m.state, m.status]));
  const states = [], alerts = [], stale = [], invalid = [];

  for (const rule of rules) {
    if (rule.checkedOn && (Date.parse(now.slice(0, 10)) - Date.parse(rule.checkedOn)) / DAY > settings.staleRuleDays) stale.push(rule.state);
    if (!rule.checkedOn) stale.push(rule.state);
    const spans = windows(rule.window, last);
    if (!spans || !(rule.salesThreshold > 0)) { invalid.push(rule.state); continue; }
    const rows = sales.filter((s) => s.state === rule.state && (s.channel !== 'marketplace' || rule.marketplaceCounts));
    let best = null, projected = false;
    for (const span of spans) {
      const inside = rows.filter((s) => monthNo(s.month) >= span.first && monthNo(s.month) <= span.last);
      const total = inside.reduce((t, s) => t + (rule.basis === 'net' ? s.net : s.gross), 0);
      const amount = round(total, 2);
      const orders = inside.reduce((t, s) => t + s.orders, 0);
      const salesMet = rule.salesOp === 'over' ? amount > rule.salesThreshold : amount >= rule.salesThreshold;
      const txnMet = rule.txnThreshold > 0 && orders >= rule.txnThreshold;
      const both = rule.join === 'and' && rule.txnThreshold > 0;
      const crossed = both ? salesMet && txnMet : salesMet || txnMet;
      const bySales = amount / rule.salesThreshold;
      const byOrders = rule.txnThreshold > 0 ? orders / rule.txnThreshold : null;
      const ratio = byOrders === null ? bySales : both ? Math.min(bySales, byOrders) : Math.max(bySales, byOrders);
      const found = { window: span.label, sales: amount, orders, crossed, ratio };
      if (!best || (found.crossed && !best.crossed) || (found.crossed === best.crossed && found.ratio > best.ratio)) best = found;
      // A straight-line forecast of this year, once there is enough of it.
      const months = span.last - span.first + 1;
      if (span.current && !both && months >= settings.minMonthsToProject && (amount * 12) / months > rule.salesThreshold) projected = true;
    }
    const status = registered.has(rule.state) ? 'registered' : best.crossed ? 'crossed' : best.ratio >= settings.nearRatio ? 'near' : projected ? 'projected' : 'ok';
    const percent = Math.floor(best.ratio * 100);
    states.push({ state: rule.state, status, window: best.window, sales: best.sales, orders: best.orders, percent });

    const collected = round(sales.filter((s) => s.state === rule.state && s.channel === 'shopify' && monthNo(s.month) === last.done).reduce((t, s) => t + s.taxes, 0), 2);
    if (status !== 'registered' && collected > 0) {
      alerts.push({ kind: 'collecting', route: 0, state: rule.state, text: `${rule.state}: ${collected} tax was charged last month, but no registration is recorded` });
    }
    if (status !== 'registered' && RANK[status] > (RANK[before.get(rule.state)] ?? 0)) {
      const figures = `${best.sales} sales and ${best.orders} orders in ${best.window}`;
      if (status === 'crossed') alerts.push({ kind: 'crossed', route: 1, state: rule.state, text: `${rule.state}: threshold crossed with ${figures}. Ask your accountant about registering` });
      else alerts.push({ kind: status, route: 2, state: rule.state, text: status === 'near' ? `${rule.state}: ${percent}% of the threshold with ${figures}` : `${rule.state}: on course to cross the threshold this year (${figures})` });
    }
  }
  alerts.sort((a, b) => a.route - b.route);
  const known = new Set(rules.map((r) => r.state));
  const unmapped = [...new Set(sales.filter((s) => !known.has(s.state)).map((s) => s.state))].sort();

  const open = states.filter((s) => s.status === 'crossed').map((s) => s.state);
  const lines = [`Sales tax thresholds as of ${now.slice(0, 10)} (complete months only)`, '',
    ...states.map((s) => `${s.state}: ${s.status}, ${s.percent}% (${s.sales} sales, ${s.orders} orders, ${s.window})`)];
  if (open.length) lines.push('', `Crossed and not registered: ${open.join(', ')}`);
  if (unmapped.length) lines.push('', `Sales with no rule row: ${unmapped.join(', ')}`);
  if (invalid.length) lines.push('', `Rule rows that could not be read: ${invalid.join(', ')}`);
  if (!rules.length) lines.push('', 'The rules table is empty, so nothing was checked.');
  return { states, alerts, stale, invalid, unmapped, digest: lines.join('\n') };
};
