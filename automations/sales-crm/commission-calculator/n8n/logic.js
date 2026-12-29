'use strict';

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const dayOf = (d) => Date.parse(`${d}T00:00:00Z`) / 864e5;
const safe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const whole = (n) => Math.floor(n + 0.5);
const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

// "0:8, 100:10" means 8% from the start and 10% above 100% of quota.
function readTiers(text) {
  const tiers = text.split(',').map((t) => t.trim()).map((t) => (/^[0-9]+(\.[0-9]+)?:[0-9]+(\.[0-9]+)?$/.test(t) ? t.split(':').map(Number) : null));
  const good = tiers.every((t, i) => t && (i === 0 ? t[0] === 0 : tiers[i - 1] && t[0] > tiers[i - 1][0]));
  return good ? tiers : null;
}

// "101:75, 102:25" gives each person's share. An empty split gives everything to the owner.
function readSplit(deal) {
  if (!deal.split) return deal.ownerId ? { shares: [[deal.ownerId, 100]] } : { problem: 'it has no owner and no split' };
  const parts = deal.split.split(',').map((p) => p.trim());
  if (!parts.every((p) => /^[0-9]+:[0-9]+(\.[0-9]+)?$/.test(p))) return { problem: `the split "${deal.split}" cannot be read` };
  const shares = parts.map((p) => [p.split(':')[0], Number(p.split(':')[1])]);
  if (new Set(shares.map(([id]) => id)).size !== shares.length) return { problem: 'the split names somebody twice' };
  const sum = shares.reduce((n, [, pct]) => n + pct, 0);
  return Math.abs(sum - 100) < 0.001 ? { shares } : { problem: `the split adds up to ${whole(sum * 100) / 100}%, not 100%` };
}

// Each part of a deal earns the rate of the tier it falls in.
function marginal(plan, before, credit) {
  const parts = plan.tiers.map(([from, rate], i) => {
    const low = Math.max(before, (plan.quota * from) / 100);
    const high = i + 1 < plan.tiers.length ? Math.min(before + credit, (plan.quota * plan.tiers[i + 1][0]) / 100) : before + credit;
    return { rate, part: Math.max(0, high - low) };
  }).filter((p) => p.part > 0);
  return { parts, commission: whole(parts.reduce((n, p) => n + (p.part * p.rate) / 100, 0)) };
}

module.exports = function run(input) {
  const { period, from, quarterStart, deals, ledger, events, rules } = input;
  const money = (cents) => `${cents < 0 ? '-' : ''}${rules.currency} ${Math.floor(Math.abs(cents) / 100)}.${String(Math.abs(cents) % 100).padStart(2, '0')}`;
  const month = `${MONTHS[Number(period.slice(5)) - 1]} ${period.slice(0, 4)}`;
  const problems = [];
  const plans = new Map();
  for (const p of input.plans) {
    const tiers = readTiers(p.tiers);
    if (tiers && p.quota > 0 && p.email) plans.set(p.repId, { ...p, quota: whole(p.quota * 100), tiers });
    else problems.push(`${p.name}: the plan needs an email, a quota and tiers such as "0:8, 100:10"`);
  }

  // 1. Fix the commission of each new deal, in the order in which the deals were won.
  const rates = ledger.filter((r) => r.kind === 'rate');
  const booked = new Map();
  for (const r of rates.filter((x) => x.details.closedOn >= quarterStart)) booked.set(r.repId, (booked.get(r.repId) ?? 0) + r.basis);
  const fixed = new Map();
  for (const deal of [...deals].sort((a, b) => byText(a.closedOn, b.closedOn) || byText(a.id, b.id))) {
    const contract = whole(deal.amount * 100);
    const old = rates.find((r) => r.dealId === deal.id);
    if (old) {
      if (old.details.contract !== contract) problems.push(`${deal.name}: the amount changed from ${money(old.details.contract)} to ${money(contract)} after the commission was fixed. The fixed commission stays`);
      continue;
    }
    const { shares, problem } = readSplit(deal);
    const stranger = shares?.find(([id]) => !plans.has(id));
    const wrong = contract <= 0 ? 'it has no amount' : deal.currency !== rules.currency ? `it is in ${deal.currency}, and the plans are in ${rules.currency}` : problem ?? (stranger ? `there is no usable plan for ${stranger[0]}` : null);
    if (wrong) { problems.push(`${deal.name}: ${wrong}. No commission was fixed`); continue; }
    for (const [repId, pct] of shares) {
      const credit = whole((contract * pct) / 100);
      const before = booked.get(repId) ?? 0;
      const { parts, commission } = marginal(plans.get(repId), before, credit);
      booked.set(repId, before + credit);
      const row = { entryId: `rate:${deal.id}:${repId}`, kind: 'rate', repId, dealId: deal.id, amount: commission, basis: credit, on: deal.closedOn, details: { name: deal.name, contract, closedOn: deal.closedOn } };
      rates.push(row);
      fixed.set(repId, [...(fixed.get(repId) ?? []), { row, parts }]);
    }
  }

  // 2. Release it as the customer pays, and take it back when a paid invoice is credited.
  const cash = new Map();
  for (const r of ledger.filter((x) => x.kind === 'payment' || x.kind === 'clawback')) cash.set(`${r.dealId} ${r.repId}`, (cash.get(`${r.dealId} ${r.repId}`) ?? 0) + r.basis);
  const done = new Set(ledger.map((r) => r.entryId));
  const moves = [];
  for (const e of [...events].sort((a, b) => byText(a.on, b.on) || byText(a.id, b.id))) {
    const fresh = e.on >= from;
    const label = `${e.kind === 'payment' ? 'Invoice' : 'Credit note'} ${e.number} of ${e.on}`;
    const owed = rates.filter((r) => r.dealId === e.dealId);
    if (owed.some((r) => done.has(`${e.id}:${r.repId}`))) continue;
    if (!e.dealId) { if (fresh) problems.push(`${label}: it has no deal_id, so nobody gets commission`); continue; }
    if (!owed.length) { problems.push(`${label}: deal ${e.dealId} has no fixed commission yet`); continue; }
    if (e.currency !== rules.currency) { problems.push(`${label}: it is in ${e.currency}, and the plans are in ${rules.currency}`); continue; }
    if (e.kind === 'clawback' && dayOf(e.on) - dayOf(owed[0].details.closedOn) > rules.clawbackDays) {
      if (fresh) problems.push(`${label}: more than ${rules.clawbackDays} days after ${owed[0].details.name} was won, so nothing is taken back`);
      continue;
    }
    for (const r of owed) {
      if (!plans.has(r.repId)) { problems.push(`${label}: there is no usable plan for ${r.repId}`); continue; }
      const key = `${r.dealId} ${r.repId}`;
      const before = cash.get(key) ?? 0;
      const after = before + (e.kind === 'payment' ? e.cash : -e.cash);
      // Working from the running total keeps the sum of all parts equal to the whole commission.
      const released = (paid) => whole((r.amount * Math.min(Math.max(paid, 0), r.details.contract)) / r.details.contract);
      cash.set(key, after);
      moves.push({ entryId: `${e.id}:${r.repId}`, kind: e.kind, repId: r.repId, dealId: r.dealId, amount: released(after) - released(before), basis: after - before, on: e.on, details: { name: r.details.name, number: e.number } });
    }
  }

  // 3. One statement for each person with news or an open balance.
  const statements = [];
  for (const [repId, plan] of [...plans].sort(([a], [b]) => byText(a, b))) {
    const past = ledger.filter((r) => r.kind === 'statement' && r.repId === repId).sort((a, b) => byText(b.on, a.on));
    const carriedIn = past[0]?.details.carriedOut ?? 0;
    const mine = moves.filter((m) => m.repId === repId && m.amount !== 0);
    const news = fixed.get(repId) ?? [];
    if (!mine.length && !news.length && carriedIn === 0) continue;
    const earned = mine.reduce((n, m) => n + m.amount, 0);
    const [payable, carriedOut] = [Math.max(0, earned + carriedIn), Math.min(0, earned + carriedIn)];
    const recent = past.slice(0, 6);
    const usual = recent.length >= 3 ? recent.reduce((n, r) => n + r.amount, 0) / recent.length : 0;
    const total = booked.get(repId) ?? 0;
    const next = plan.tiers.find(([pct]) => (plan.quota * pct) / 100 > total);
    const list = (title, rows) => (rows.length ? ['', title, ...rows] : []);
    const line = (m) => `- ${m.details.name}, ${m.kind === 'payment' ? 'invoice' : 'credit note'} ${m.details.number} of ${m.on}: ${money(m.basis)} without tax, ${money(m.amount)} commission`;
    statements.push({
      entryId: `statement:${period}:${repId}`, repId, name: plan.name, email: plan.email, earned, carriedIn, payable, carriedOut,
      attainment: whole((total / plan.quota) * 100), unusual: usual > 0 && payable > usual * rules.unusualFactor,
      subject: `Your commission for ${month}: ${money(payable)}`,
      text: [`Hello ${plan.name},`, '', `Your commission for ${month} is ${money(payable)}.`,
        ...list('Customers paid:', mine.filter((m) => m.kind === 'payment').map(line)), ...list('Taken back, because an invoice was credited:', mine.filter((m) => m.kind === 'clawback').map(line)),
        ...list('New deals. This commission is paid when the customer pays:', news.map(({ row, parts }) => `- ${row.details.name}: ${money(row.amount)} (${parts.map((p) => `${p.rate}% of ${money(whole(p.part))}`).join(' and ')})`)),
        ...(carriedIn ? ['', `Carried over from last month: ${money(carriedIn)}`] : []), ...(carriedOut ? ['', `Carried over to next month: ${money(carriedOut)}`] : []),
        '', `Your deals this quarter: ${money(total)}, which is ${whole((total / plan.quota) * 100)}% of your quota of ${money(plan.quota)}.`,
        ...(next ? [`After ${money(whole((plan.quota * next[0]) / 100 - total))} more, you earn ${next[1]}%.`] : []),
        '', 'Is something wrong? Reply to this email within ten days.'].join('\n'),
    });
  }

  const back = moves.filter((m) => m.kind === 'clawback').reduce((n, m) => n - m.amount, 0);
  const total = statements.reduce((n, s) => n + s.payable, 0);
  const many = problems.length === 1 ? '1 thing needs' : `${problems.length} things need`;
  const rows = [...[...fixed.values()].flat().map((f) => f.row), ...moves,
    ...statements.map((s) => ({ entryId: s.entryId, kind: 'statement', repId: s.repId, dealId: null, amount: s.payable, basis: s.earned, on: from, details: { carriedIn: s.carriedIn, carriedOut: s.carriedOut } }))];
  return {
    statements, total, problems, entries: rows.map((r) => ({ ...r, period })),
    approval: statements.length ? [`*Commission for ${month}: ${money(total)}*`,
      ...statements.map((s) => `• ${safe(s.name)}: ${money(s.payable)}, at ${s.attainment}% of quota${s.carriedIn ? `, after ${money(s.carriedIn)} carried over` : ''}${s.carriedOut ? `, with ${money(s.carriedOut)} left to carry over` : ''}.${s.unusual ? ` *Check this one: more than ${rules.unusualFactor} times the usual amount.*` : ''}`),
      ...(back ? [`Taken back for credited invoices: ${money(back)}.`] : []), ...(problems.length ? [`${many} correction and ${problems.length === 1 ? 'is' : 'are'} not in these amounts.`] : []),
      '', 'Save the month and email the statements? This does not pay any money.'].join('\n') : '',
    problemText: problems.length ? [`*Commission for ${month}: ${many} correction*`, ...problems.map((p) => `• ${safe(p)}.`), 'Corrected deals and invoices are picked up in the next run.'].join('\n') : '',
  };
};
