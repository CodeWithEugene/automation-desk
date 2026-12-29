'use strict';

const round = (n) => Math.round((n + Number.EPSILON) * 100) / 100;
const daysBetween = (a, b) => Math.round((Date.parse(b) - Date.parse(a)) / 86400000);
const squash = (s) => s.toLowerCase().replace(/\s+/g, ' ').trim();
const plain = (s) => s.toLowerCase().replace(/[^a-z0-9]/g, '');
const digits = (s) => s.replace(/[^0-9]/g, '');
const money = (currency, n) => `${currency} ${round(n).toFixed(2)}`;

// The last ECB rate on or before the day. Weekends and holidays have none of their own.
function toHome(line, rates, home) {
  if (line.currency === home) return round(line.amount);
  const day = Object.keys(rates).filter((d) => d <= line.date && daysBetween(d, line.date) <= 7).sort().at(-1);
  const rate = day ? rates[day][line.currency] : undefined;
  return rate ? round(line.amount / rate) : null;
}

// Claude's figure counts only if the words it quotes are on the receipt and contain that figure.
function proven(read, text) {
  const quoted = digits(read.totalQuote);
  const figure = digits(read.total.toFixed(2));
  return read.total > 0 && squash(read.totalQuote) !== '' && squash(text).includes(squash(read.totalQuote))
    && (quoted === figure || (Number.isInteger(read.total) && quoted === String(read.total)));
}

function checkReceipt(line, receipt, settings, add) {
  const read = receipt.read;
  if (!read || !proven(read, receipt.text)) {
    add('finance', 'the receipt could not be read with certainty, so check it by hand');
    return;
  }
  if (read.currency !== line.currency) add('fix', `the claim is in ${line.currency} but the receipt is in ${read.currency || 'an unknown currency'}`);
  else if (line.amount > read.total + 0.005) add('fix', `the claim is ${money(line.currency, line.amount)} but the receipt says ${money(read.currency, read.total)}`);
  // A hotel bill carries the day of departure.
  const dated = /^\d{4}-\d{2}-\d{2}$/.test(read.date);
  if (dated && line.nights === 0 && Math.abs(daysBetween(read.date, line.date)) > 1) add('fix', `the claim is dated ${line.date} but the receipt is dated ${read.date}`);
  for (const r of read.restricted) {
    if (settings.restricted.includes(r.kind) && squash(r.quote) && squash(receipt.text).includes(squash(r.quote))) add('fix', `the receipt shows ${r.kind} ("${squash(r.quote)}"), which the policy does not pay for`);
  }
}

module.exports = function run({ settings: s, report, person, lines, policy, history, rates, receipts }) {
  const home = s.homeCurrency;
  const findings = [];
  const valued = lines.map((l) => ({ ...l, home: toHome(l, rates, home) }));
  const total = round(valued.reduce((t, l) => t + (l.home ?? 0), 0));
  const bare = valued.filter((l) => !l.hasReceipt && l.home !== null && l.home < s.receiptFrom);

  if (!person) findings.push({ lineId: null, level: 'finance', text: `${report.employee} is not in the People tab` });
  else if (!person.manager || person.manager === report.employee) findings.push({ lineId: null, level: 'finance', text: 'the employee has no manager other than themselves, so somebody else must approve' });

  valued.forEach((line, at) => {
    const add = (level, text) => findings.push({ lineId: line.id, level, text: `${line.merchant}, ${line.date}, ${money(line.currency, line.amount)}: ${text}` });
    const rule = policy.find((p) => p.category === line.category);
    const age = daysBetween(line.date, report.submittedOn);
    if (age < 0) add('fix', 'the date is after the day of submission');
    if (age > s.maxAgeDays) add('manager', `spent ${age} days before submission, the limit is ${s.maxAgeDays}`);
    if (!rule) add('fix', `"${line.category}" is not a category in the policy`);
    if (line.home === null) add('finance', `there is no ECB rate for ${line.currency}, so convert it by hand`);

    if (!line.hasReceipt && line.home !== null) {
      const together = bare.filter((l) => l.date === line.date && plain(l.merchant) === plain(line.merchant));
      const joint = round(together.reduce((t, l) => t + l.home, 0));
      if (rule?.receiptAlways) add('fix', `a receipt is always needed for ${line.category}`);
      else if (line.home >= s.receiptFrom) add('fix', `a receipt is needed from ${money(home, s.receiptFrom)}`);
      else if (together.length > 1 && joint >= s.receiptFrom) add('fix', `${together.length} claims at this place on one day come to ${money(home, joint)}, so receipts are needed`);
    }

    if (rule && line.home !== null) {
      if (rule.needsGuests && !line.guests.length) add('fix', 'name the guests');
      const daily = rule.per === 'day';
      const sameDay = valued.filter((l) => l.category === line.category && l.date === line.date);
      if (!daily || sameDay[0].id === line.id) {
        const spent = daily ? round(sameDay.reduce((t, l) => t + (l.home ?? 0), 0)) : line.home;
        const units = { night: Math.max(1, line.nights), person: line.guests.length + 1 }[rule.per] ?? 1;
        const federal = rule.per === 'night' && line.federalRate !== null;
        const limit = round((federal ? line.federalRate : rule.limit) * units);
        if (spent > limit) {
          const over = `${money(home, spent)} is ${money(home, round(spent - limit))} over the ${federal ? 'GSA' : 'policy'} limit of ${money(home, limit)}`;
          if (line.reason) add('manager', `${over}. Reason given: ${line.reason}`);
          else add('fix', `${over}. Add a reason or lower the claim`);
        }
      }
    }

    const alike = (o) => o.date === line.date && o.currency === line.currency && Math.abs(o.amount - line.amount) < 0.005 && plain(o.merchant) === plain(line.merchant);
    const earlier = history.find(alike);
    const twin = valued.slice(0, at).find(alike);
    if (earlier) add('finance', `the same expense is in report ${earlier.reportId} from ${earlier.employee === report.employee ? 'the same person' : earlier.employee}`);
    if (twin) add('finance', `the same expense is also line ${twin.id} of this report`);
    if (line.hasReceipt) checkReceipt(line, receipts.find((r) => r.lineId === line.id) ?? { text: '', read: null }, s, add);
  });

  const [finance, fixes, exceptions] = ['finance', 'fix', 'manager'].map((level) => findings.filter((f) => f.level === level).map((f) => f.text));
  const bullets = (list) => list.map((t) => `- ${t}`).join('\n');
  const title = `Expense report ${report.id}, revision ${report.revision}, from ${person?.name ?? report.employee}: ${lines.length} line(s), ${money(home, total)}`;
  const decider = person && person.manager !== report.employee && person.manager ? `For ${person.manager} to decide.` : 'For finance to decide.';
  return {
    route: finance.length ? 'finance' : fixes.length ? 'employee' : 'manager', total, findings, fixCount: fixes.length,
    lines: valued.map((l) => ({ id: l.id, date: l.date, merchant: l.merchant, category: l.category, amount: l.amount, currency: l.currency, home: l.home })),
    financeText: finance.length ? `${title}\nA person has to look at this first:\n${bullets(finance)}${fixes.length ? `\nThe employee will also be asked to correct:\n${bullets(fixes)}` : ''}\nIs it in order?` : '',
    managerText: `${title}\n${decider}\n${exceptions.length ? `Outside policy:\n${bullets(exceptions)}` : 'Every line is within policy.'}\nApprove it for payment?`,
    employeeText: fixes.length ? `Your expense report ${report.id} needs a correction before it can be approved:\n${bullets(fixes)}\n\nChange these lines and send the report again with the next revision number.` : '',
  };
};
