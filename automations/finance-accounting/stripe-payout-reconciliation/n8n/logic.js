'use strict';

const NO_CENTS = ['bif', 'clp', 'djf', 'gnf', 'jpy', 'kmf', 'krw', 'mga', 'pyg', 'rwf', 'vnd', 'vuv', 'xaf', 'xof', 'xpf'];
// Stripe's reporting categories, and the side of the journal each one belongs to.
const BUCKET = { charge: 'sales', refund: 'refunds', partial_capture_reversal: 'refunds', refund_failure: 'refunds', dispute: 'disputes', dispute_reversal: 'disputes', fee: 'fees' };
const dayNumber = (d) => Date.parse(`${d}T00:00:00Z`) / 86400000;
const decimals = (currency) => (NO_CENTS.includes(currency) ? 0 : 2);
const major = (minor, currency) => minor / 10 ** decimals(currency);
const show = (minor, currency) => `${currency.toUpperCase()} ${major(minor, currency).toLocaleString('en-US', { minimumFractionDigits: decimals(currency), maximumFractionDigits: decimals(currency) })}`;

// Gross amounts per bucket. Fees taken from single payments and fees billed on their own go together.
function addUp(lines) {
  const total = { sales: 0, refunds: 0, disputes: 0, fees: 0, net: 0, unknown: [] };
  for (const l of lines) {
    total.net += l.net;
    total.fees += l.fee;
    const bucket = BUCKET[l.category];
    if (!bucket) total.unknown.push(l.category);
    else if (bucket === 'fees') total.fees -= l.amount;
    else total[bucket] += l.amount;
  }
  return total;
}

function findInBank(p, bankLines, used, settings) {
  const from = dayNumber(p.arrivalDate) - 1, to = dayNumber(p.arrivalDate) + settings.bankWindowDays;
  const fits = bankLines.filter((b) => !used.has(b.id) && b.currency === p.currency && Math.round(b.amount * 10 ** decimals(p.currency)) === p.amount && dayNumber(b.date) >= from && dayNumber(b.date) <= to)
    .sort((a, b) => (a.date + a.id < b.date + b.id ? -1 : 1));
  const traced = fits.find((b) => p.traceId && b.description.includes(p.traceId));
  const named = fits.find((b) => b.description.toLowerCase().includes('stripe'));
  return { line: traced ?? named ?? fits[0] ?? null, sure: Boolean(traced ?? named) };
}

function judge(p, { today, homeCurrency, bankLines, ledger, settings }, used) {
  const stop = (detail) => ({ action: 'stop', detail });
  const age = dayNumber(today) - dayNumber(p.arrivalDate);
  if (['failed', 'canceled'].includes(p.status)) {
    const why = p.failureCode ? ` (${p.failureCode})` : '';
    return stop(p.record?.state === 'posted' ? `${p.status}${why} after it was booked. Reverse journal ${p.record.journalId}` : `${p.status}${why}. The money is back in the Stripe balance`);
  }
  if (p.status !== 'paid') return { action: 'wait' };
  if (p.reconciliation === 'not_applicable') return stop('is a manual or instant payout. Stripe cannot list its payments, so match it by hand');
  if (p.reconciliation !== 'completed') return age > settings.waitDays ? stop('still has no list of payments from Stripe') : { action: 'wait' };

  const total = addUp(p.lines);
  if (p.lines.some((l) => l.currency !== p.currency)) return stop('mixes currencies');
  if (total.net !== p.amount) return stop(`does not add up. Its payments come to ${show(total.net, p.currency)}, the payout is ${show(p.amount, p.currency)}`);
  if (total.unknown.length) return stop(`has entries this flow does not book: ${[...new Set(total.unknown)].sort().join(', ')}`);
  if (p.currency !== homeCurrency) return stop(`is in ${p.currency.toUpperCase()}, not in the home currency`);
  const bank = findInBank(p, bankLines, used, settings);
  if (!bank.line) return age > settings.bankWindowDays ? stop(`of ${show(p.amount, p.currency)} is not on the bank statement`) : { action: 'wait' };

  const reasons = [];
  if (!bank.sure) reasons.push(`the bank line "${bank.line.description}" does not name Stripe`);
  const charges = p.lines.filter((l) => l.category === 'charge');
  const booked = new Map(ledger.map((s) => [s.chargeId, s.amount]));
  const missing = charges.filter((c) => !booked.has(c.source));
  const wrong = charges.filter((c) => booked.has(c.source) && booked.get(c.source) !== c.amount);
  const sum = (list) => show(list.reduce((s, c) => s + c.amount, 0), p.currency);
  if (missing.length) reasons.push(`${missing.length} payment(s) worth ${sum(missing)} are not in the sales ledger: ${missing.slice(0, 5).map((c) => c.source).join(', ')}`);
  if (wrong.length) reasons.push(`${wrong.length} payment(s) have another amount in the sales ledger: ${wrong.slice(0, 5).map((c) => c.source).join(', ')}`);
  used.add(bank.line.id);
  return { action: reasons.length && p.record?.state !== 'approved' ? 'ask' : 'post', reasons, bank: bank.line, total };
}

// Debits are positive. The payout clears gross sales out of the Stripe clearing account.
function journal(p, { bank, total }, accounts) {
  const sides = [['Payout received', accounts.bank, p.amount], ['Stripe fees', accounts.fees, total.fees], ['Refunds', accounts.refunds, -total.refunds], ['Disputes', accounts.disputes, -total.disputes], ['Gross sales', accounts.clearing, -total.sales]];
  return {
    DocNumber: `ST-${p.id.slice(-17)}`, TxnDate: bank.date, PrivateNote: `Stripe payout ${p.id}, bank line ${bank.id}`,
    Line: sides.filter((s) => s[2] !== 0).map(([Description, account, minor]) => ({ Description, Amount: major(Math.abs(minor), p.currency), DetailType: 'JournalEntryLineDetail', JournalEntryLineDetail: { PostingType: minor > 0 ? 'Debit' : 'Credit', AccountRef: { value: account } } })),
  };
}

module.exports = function run(input) {
  const out = { post: [], ask: [], stop: [], wait: [], known: [] }, used = new Set();
  const booked = [], asked = [];
  for (const p of input.payouts) {
    const r = judge(p, input, used);
    if (r.action === 'wait') { out.wait.push(p.id); continue; }
    const detail = r.detail ?? r.reasons.join('; ');
    // The same finding is reported once. It comes back when it changes.
    if (r.action !== 'post' && p.record && p.record.detail === detail && ['asked', 'flagged'].includes(p.record.state)) { out.known.push(p.id); continue; }
    if (r.action === 'stop') { out.stop.push({ payoutId: p.id, detail }); continue; }
    const t = r.total, c = p.currency;
    const text = `${p.id}: ${show(p.amount, c)} on ${r.bank.date}. Sales ${show(t.sales, c)}, refunds ${show(t.refunds, c)}, disputes ${show(t.disputes, c)}, fees ${show(t.fees, c)}`;
    if (r.action === 'ask') { out.ask.push({ payoutId: p.id, detail }); asked.push(`- ${text}\n  Problem: ${detail}`); continue; }
    out.post.push({ payoutId: p.id, bankLineId: r.bank.id, journal: journal(p, r, input.settings.accounts) });
    booked.push(`- ${text}${r.reasons.length ? ' (approved by a person)' : ''}`);
  }
  return {
    ...out,
    postText: `Stripe payouts booked in QuickBooks:\n${booked.join('\n')}`,
    askText: `These payouts add up, but the books do not agree with them:\n${asked.join('\n')}\n\nBook them anyway? The clearing account will keep the difference.`,
    stopText: `Stripe payouts that need a person:\n${out.stop.map((s) => `- ${s.payoutId} ${s.detail}.`).join('\n')}`,
  };
};
