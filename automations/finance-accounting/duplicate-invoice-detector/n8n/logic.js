'use strict';

const plain = (s) => s.toUpperCase().replace(/[^A-Z0-9]/g, '');
const isDigit = (c) => c >= '0' && c <= '9';
const daysBetween = (a, b) => Math.abs(Math.round((Date.parse(b) - Date.parse(a)) / 86400000));
const sameAmount = (a, b) => Math.abs(a - b) < 0.005;

// Bill numbers as people mistype them: INV-0104l, 1041 and "1041 copy" are all the same number.
function tidy(number) {
  let s = plain(number);
  for (const word of ['DUPLICATE', 'REVISED', 'COPY', 'DUP']) if (s.length > word.length && s.endsWith(word)) { s = s.slice(0, -word.length); break; }
  for (const word of ['INVOICE', 'BILL', 'INV', 'NO', 'NR']) if (s.length > word.length && s.startsWith(word)) { s = s.slice(word.length); break; }
  const c = [...s.replace(/O/g, '0').replace(/[IL]/g, '1')];
  let out = '';
  c.forEach((x, i) => { if (!(x === '0' && !isDigit(out.at(-1) ?? '') && isDigit(c[i + 1] ?? ''))) out += x; });
  return out;
}

// Two neighbours changed places, the most common slip when somebody types a number.
function swapped(a, b) {
  if (a.length !== b.length) return false;
  const off = [...a].map((_, i) => i).filter((i) => a[i] !== b[i]);
  return off.length === 2 && off[1] === off[0] + 1 && a[off[0]] === b[off[1]] && a[off[1]] === b[off[0]];
}

function compareNumbers(a, b) {
  const [x, y] = [tidy(a), tidy(b)];
  if (!x || !y) return 'missing';
  if (x === y) return 'same';
  if (Math.min(x.length, y.length) < 5) return 'other';
  const [short, long] = x.length < y.length ? [x, y] : [y, x];
  const oneMore = long.length === short.length + 1 && [...long].some((_, i) => long.slice(0, i) + long.slice(i + 1) === short);
  // One digit that differs is not a slip: 1041 and 1042 are simply two invoices.
  return swapped(x, y) || oneMore ? 'near' : 'other';
}

function weigh(bill, other, family, credits, settings) {
  if (bill.repeating && other.repeating) return null;
  const number = compareNumbers(bill.number, other.number);
  const same = sameAmount(bill.total, other.total);
  const slip = !same && swapped(String(Math.round(bill.total * 100)), String(Math.round(other.total * 100)));
  const days = daysBetween(bill.date, other.date);
  const equal = family.filter((b) => sameAmount(b.total, bill.total)).map((b) => b.date).sort();
  const series = equal.length >= 3 && equal.every((d, i) => i === 0 || daysBetween(equal[i - 1], d) >= 6);
  // Utilities and landlords often print the customer number where the bill number should be.
  const reused = family.filter((b) => compareNumbers(b.number, bill.number) === 'same').length >= 3;

  let tier = null;
  if (same && number === 'same') tier = series ? 'possible' : 'certain';
  else if (same && !series && (number === 'near' || (number === 'missing' && days <= settings.sameDays))) tier = 'likely';
  else if (same && !series && number === 'other' && days <= settings.sameDays) tier = 'possible';
  else if (slip && number === 'same' && !reused) tier = 'likely';
  else if (number === 'same' && !reused && days <= settings.changeDays) tier = 'possible';
  if (!tier) return null;

  const credited = credits.some((c) => c.group === bill.group && c.currency === bill.currency && sameAmount(c.total, other.total) && c.date >= other.date);
  if (credited) tier = 'possible';
  const reasons = [
    { same: 'same number', near: 'number differs by one slip', missing: 'a number is missing', other: 'different numbers' }[number],
    same ? 'same amount' : slip ? 'two digits of the amount are swapped' : 'different amounts', `${days} day(s) apart`,
    ...(bill.contactId !== other.contactId ? [`two supplier records (${other.supplier} and ${bill.supplier})`] : []),
    ...(credited ? ['a credit note for this amount exists'] : []), ...(series ? ['the same amount comes regularly'] : [])];
  return { tier, reasons };
}

module.exports = function run({ today, bills, suspects, credits, reviewed, settings }) {
  const rank = { certain: 0, likely: 1, possible: 2 };
  const describe = (b) => `${b.number || '(no number)'} of ${b.date} for ${b.currency} ${b.total.toFixed(2)}`;
  // Paid bills come first, so an unpaid copy is stopped even when it is the older one.
  const key = (b) => [b.status === 'PAID' ? '0' : '1', b.date, String(b.updated).padStart(15, '0'), b.id].join(' ');
  const ordered = [...bills].sort((a, b) => (key(a) < key(b) ? -1 : 1));
  const settled = new Set(reviewed.filter((r) => r.verdict !== 'asked').map((r) => r.pair));
  const asked = new Set(reviewed.filter((r) => r.verdict === 'asked').map((r) => r.pair));

  const findings = [];
  ordered.forEach((bill, at) => {
    if (!suspects.includes(bill.id)) return;
    const family = ordered.filter((b) => b.group === bill.group && b.currency === bill.currency);
    let best = null;
    for (const other of ordered.slice(0, at)) {
      const pair = `${other.id}|${bill.id}`;
      if (other.group !== bill.group || other.currency !== bill.currency || settled.has(pair)) continue;
      const found = weigh(bill, other, family, credits, settings);
      if (found && (!best || rank[found.tier] < rank[best.tier])) best = { ...found, pair, other };
    }
    if (!best) return;
    const paid = bill.status === 'PAID';
    findings.push({
      pair: best.pair, billId: bill.id, originalId: best.other.id, tier: best.tier, action: best.tier !== 'certain' ? 'review' : paid ? 'recover' : 'void', isNew: !asked.has(best.pair),
      supplier: bill.supplier, supplierEmail: bill.supplierEmail, status: bill.status, total: bill.total, currency: bill.currency,
      text: `${bill.supplier}: bill ${describe(bill)} (${bill.status.toLowerCase()}) looks like ${describe(best.other)} (${best.other.status.toLowerCase()}): ${best.reasons.join(', ')}.`,
      letter: `our records show that we paid ${describe(best.other)} and also ${describe(bill)}. We believe that these are the same delivery.`,
    });
  });

  const voids = findings.filter((f) => f.action === 'void');
  const recoveries = findings.filter((f) => f.action === 'recover');
  const review = findings.filter((f) => f.action === 'review');
  const bullets = (list) => list.map((f) => `- ${f.text}`).join('\n');
  const verdict = { void: 'asked', recover: 'paid twice', review: 'reported' };
  return {
    findings: findings.map(({ pair, tier, action, text }) => ({ pair, tier, action, text })),
    voids: voids.map((f) => ({ billId: f.billId, pair: f.pair, supplier: f.supplier, status: f.status, total: f.total, isNew: f.isNew, closeWith: f.status === 'AUTHORISED' ? 'VOIDED' : 'DELETED', text: f.text })),
    notes: findings.filter((f) => f.isNew && f.status !== 'PAID' && f.tier !== 'possible').map((f) => ({ billId: f.billId, text: `Possible duplicate, please do not pay before it is checked. ${f.text}`.slice(0, 450) })),
    recoveries: recoveries.map((f) => ({
      pair: f.pair, subject: `Paid twice: ${f.supplier}, ${f.currency} ${f.total.toFixed(2)}`,
      text: `${f.text}\n\nPlease check both bills. If you agree, send this to ${f.supplierEmail || 'the supplier'}:\n\nHello,\n\n${f.letter} Please confirm the credit of ${f.currency} ${f.total.toFixed(2)} and tell us if you will pay it back or set it off against the next invoice.\n\nThank you.`,
    })),
    records: findings.filter((f) => f.isNew).map((f) => ({ pair: f.pair, verdict: verdict[f.action], on: today, supplier: f.supplier, detail: f.text })),
    askText: voids.length ? `These ${voids.length} unpaid bill(s) are already in Xero under another entry:\n${bullets(voids)}\nVoid all of them? With a no, or without an answer, nothing changes and the question returns on the next working day. To keep a bill, set its row in the Findings tab to "kept".` : '',
    reviewText: review.length ? `These bills need a look before the next payment run:\n${bullets(review)}` : '',
  };
};
