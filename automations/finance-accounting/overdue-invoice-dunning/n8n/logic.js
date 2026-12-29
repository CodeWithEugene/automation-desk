'use strict';

const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const sum = (list, f) => round(list.reduce((s, x) => s + f(x), 0));
const daysBetween = (a, b) => Math.round((Date.parse(b) - Date.parse(a)) / 86400000);
const money = (currency, n) => `${currency} ${n.toFixed(2).replace(/\B(?=(\d{3})+\.)/g, ',')}`;

// UK statutory interest at 8 points over base rate, plus the fixed sum for each invoice.
function lateCharges(invoices, today, baseRatePct) {
  return sum(invoices, (i) => {
    const interest = round((i.amountDue * (8 + baseRatePct) * daysBetween(i.due, today)) / 36500);
    return interest + (i.amountDue < 1000 ? 40 : i.amountDue < 10000 ? 70 : 100);
  });
}

function judge(list, { today, credits, contacts, rules, disputes, log, settings: s }) {
  const { contactId, contact: name, currency } = list[0];
  const mine = (r) => r.contactId === contactId && r.currency === currency;
  const rule = rules.find((r) => r.contactId === contactId) ?? { segment: '', ownerEmail: '', payMethod: '', hold: '', holdUntil: '' };
  const promisedLater = (i) => i.expected !== null && i.expected > i.due;
  const disputed = list.filter((i) => disputes.some((d) => d.number === i.number));
  const promised = list.filter((i) => !disputed.includes(i) && promisedLater(i) && daysBetween(i.expected, today) <= s.promiseGraceDays);
  const chase = list.filter((i) => !disputed.includes(i) && !promised.includes(i));
  const wait = (reason) => ({ wait: { contactId, name, currency, reason } });
  if (!chase.length) return wait(`${disputed.length} disputed and ${promised.length} promised, nothing left to chase`);

  const oldest = chase[0];
  const overdue = sum(chase, (i) => i.amountDue);
  const days = daysBetween(oldest.due, today);
  const broken = chase.some(promisedLater);
  const counted = days - (rule.payMethod === 'cheque' ? s.chequeGraceDays : 0);
  const reached = s.stageDays.filter((d) => counted >= d).length;
  const earned = broken && reached > 0 ? Math.min(4, reached + 1) : reached;
  // Contacts before the oldest open invoice fell due belong to an earlier, settled debt.
  const history = log.filter((r) => mine(r) && r.sentOn >= oldest.due);
  const lastOn = history.reduce((m, r) => (r.sentOn > m ? r.sentOn : m), '');
  const lastStage = history.reduce((m, r) => (r.status === 'sent' && r.stage > m ? r.stage : m), 0);
  const stage = Math.min(earned, lastStage + 1);

  if (rule.hold && (!rule.holdUntil || rule.holdUntil >= today)) return wait(`on hold: ${rule.hold}`);
  if (overdue < s.minAmount) return wait(`${money(currency, overdue)} is below the minimum`);
  if (stage === 0) return wait(`${days} days late, inside the grace period`);
  if (lastOn && daysBetween(lastOn, today) < s.minDaysBetween) return wait(`last contact was on ${lastOn}`);

  const credit = sum(credits.filter(mine), (c) => c.amount);
  const email = contacts.find((c) => c.id === contactId)?.email ?? '';
  const lines = chase.map((i) => `- ${i.number}, due ${i.due}, ${daysBetween(i.due, today)} days late: ${money(currency, i.amountDue)}`).join('\n');
  const amount = money(currency, overdue);
  const base = { contactId, name, email, ownerEmail: rule.ownerEmail, currency, overdue, days, invoiceId: oldest.id, invoiceIds: chase.map((i) => i.id) };
  const task = (route, why, subject = '', at = stage, status = 'sent') => ({ action: { ...base, route, stage: at, status, reason: why, subject, text: `${name} owes ${amount}, oldest ${days} days late. ${why}\n${lines}` } });

  if (credit > 0 && credit * 100 >= overdue * s.creditBlockPct) return task('ledger', `${money(currency, credit)} of credit is not allocated. Allocate it before anyone writes to the customer.`, '', lastStage, 'internal');
  if (!email) return task('ledger', 'Xero has no email address for this customer. Add one so that reminders can go out.', '', lastStage, 'internal');
  if (lastStage === 4) return task('call', 'The final notice has run out. Decide with the controller whether to start formal recovery.');
  if (rule.segment === 'key' && stage >= 2 && rule.ownerEmail) return task('owner', `This is a key account, so nothing was sent to the customer. Please speak to them (step ${stage} of 4).`, `Key account ${name} owes ${amount}`);
  if (stage === 3) return task('call', broken ? 'A promised payment date has passed. Call the customer and agree a new date.' : 'Two reminders had no effect. Call the customer and agree a date.');

  const left = disputed.length + promised.length;
  const opening = {
    1: 'Our records show that the invoices below are past their due date. If your payment is on its way, please ignore this message.',
    2: `We wrote to you on ${lastOn} and the invoices below are still open.${broken ? ' The payment date we had noted has also passed.' : ''} Please pay them this week, or reply with the date on which you will pay.`,
    4: 'This is our final notice before we consider formal recovery. Please pay the invoices below within 7 days, or reply today if something is wrong.',
  }[stage];
  const charges = stage === 4 && currency === s.interestCurrency ? lateCharges(chase, today, s.baseRatePct) : null;
  const text = [`Hello ${name},`, '', opening, '', lines, '', `Total overdue: ${amount}`,
    ...(credit > 0 ? [`You also have ${money(currency, credit)} of credit with us. Tell us if we should set it against these invoices.`] : []),
    ...(left ? [`We left out ${left} invoice(s) that are in dispute or have an agreed payment date.`] : []),
    ...(charges === null ? [] : [`UK law on late commercial payments lets us claim interest and fixed costs. Today that would be ${money(currency, charges)}. It is not included above.`])].join('\n');
  const subject = `${{ 1: 'Payment reminder', 2: 'Second reminder', 4: 'Final notice' }[stage]}: ${amount} overdue`;
  return { action: { ...base, route: stage === 4 ? 'final' : 'email', stage, status: 'sent', reason: broken ? 'Broken promise' : `${days} days late`, subject, text }, charges };
}

module.exports = function run(input) {
  const accounts = new Map();
  const ordered = input.invoices.filter((i) => i.due < input.today && i.amountDue > 0).sort((a, b) => (a.due + a.number < b.due + b.number ? -1 : 1));
  for (const i of ordered) {
    const key = `${i.contactId}|${i.currency}`;
    accounts.set(key, [...(accounts.get(key) ?? []), i]);
  }
  const judged = [...accounts.values()].map((list) => judge(list, input));
  const all = judged.filter((j) => j.action);
  const finals = all.filter((j) => j.action.route === 'final').map((j) => ({ ...j.action, charges: j.charges }));
  const actions = all.map((j) => j.action).filter((a) => a.route !== 'final');
  const waiting = judged.filter((j) => j.wait).map((j) => j.wait);
  const count = (route) => actions.filter((a) => a.route === route).length;
  // Invoices older than this in dispute are a problem of ours, not of the customer.
  const staleDisputes = input.disputes.filter((d) => ordered.some((i) => i.number === d.number) && daysBetween(d.openedOn, input.today) > input.settings.disputeDays)
    .map((d) => `${d.number} (${daysBetween(d.openedOn, input.today)} days): ${d.reason}`);
  return {
    actions, finals, waiting, staleDisputes,
    approvalText: finals.length ? `Send ${finals.length} final notice(s)?\n${finals.map((f) => `- ${f.name}: ${money(f.currency, f.overdue)}, oldest ${f.days} days late${f.charges === null ? '' : `, claimable charges ${money(f.currency, f.charges)}`}`).join('\n')}\nBalances are read again before anything is sent.` : '',
    summary: [`Overdue run for ${input.today}: ${accounts.size} account(s). ${count('email')} reminder(s), ${count('call')} call(s), ${count('owner')} for account owners, ${count('ledger')} ledger fix(es), ${finals.length} final notice(s) to approve, ${waiting.length} left alone.`,
      ...waiting.map((w) => `- ${w.name} (${w.currency}): ${w.reason}`), ...(staleDisputes.length ? ['Disputes open too long:', ...staleDisputes.map((d) => `- ${d}`)] : [])].join('\n'),
  };
};
