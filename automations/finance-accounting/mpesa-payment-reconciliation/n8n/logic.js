'use strict';

const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const plain = (s) => s.toUpperCase().replace(/[^A-Z0-9]/g, '');
// Last run of digits without leading zeros: "INV-2026-01042" and "inv 1042" both give "1042".
const serial = (s) => (s.match(/\d+/g)?.at(-1) ?? '').replace(/^0+/, '');
const phoneKey = (s) => { const d = s.replace(/[^0-9]/g, ''); return d.length >= 9 && !s.includes('*') ? d.slice(-9) : ''; };

// One wrong, missing, extra or swapped digit.
function oneSlip(a, b) {
  if (a.length === b.length) {
    const off = [...a].map((_, i) => i).filter((i) => a[i] !== b[i]);
    return off.length === 1 || (off.length === 2 && off[1] === off[0] + 1 && a[off[0]] === b[off[1]] && a[off[1]] === b[off[0]]);
  }
  const [long, short] = a.length > b.length ? [a, b] : [b, a];
  return long.length === short.length + 1 && [...long].some((_, i) => long.slice(0, i) + long.slice(i + 1) === short);
}

// Decides which invoices a payment belongs to. `sure` may be booked at once; anything else needs a person.
function identify(p, invoices, customers) {
  const open = invoices.filter((i) => i.balance > 0);
  const byPhone = (key) => { const hit = key ? customers.filter((c) => c.phones.map(phoneKey).includes(key)) : []; return hit.length === 1 ? hit[0] : null; };
  const [ref, digits, payer] = [plain(p.reference), serial(p.reference), byPhone(phoneKey(p.phone))];
  const long = digits.length >= 3;

  let hit = ref ? open.filter((i) => plain(i.number) === ref) : [];
  if (hit.length !== 1 && long) hit = open.filter((i) => serial(i.number) === digits);
  if (hit.length === 1) return { sure: true, list: hit, why: `The account number is invoice ${hit[0].number}` };

  const near = long ? open.filter((i) => oneSlip(serial(i.number), digits)) : [];
  const [amountFits, phoneFits] = [(i) => i.balance === p.amount, (i) => payer !== null && i.customerId === payer.id];
  const both = near.filter((i) => amountFits(i) && phoneFits(i));
  if (both.length === 1) return { sure: true, list: both, why: `The account number is one digit off invoice ${both[0].number}, and phone and amount agree` };
  const either = near.filter((i) => amountFits(i) || phoneFits(i));
  if (either.length === 1) return { sure: false, list: either, why: `The account number is one digit off invoice ${either[0].number}, and only the ${amountFits(either[0]) ? 'amount' : 'phone'} agrees` };

  const customer = byPhone(phoneKey(p.reference)) ?? payer;
  if (customer) {
    const mine = open.filter((i) => i.customerId === customer.id).sort((a, b) => (a.dueDate + a.number < b.dueDate + b.number ? -1 : 1));
    const same = mine.filter(amountFits);
    const phone = `The phone belongs to ${customer.name}`;
    if (same.length === 1) return { sure: true, list: same, customer, why: `${phone} and the amount is exactly invoice ${same[0].number}` };
    if (mine.length > 1 && round(mine.reduce((s, i) => s + i.balance, 0)) === p.amount) return { sure: true, list: mine, customer, why: `${phone} and the amount clears all ${mine.length} open invoices` };
    if (mine.length) return { sure: false, list: mine, customer, why: `${phone}, but no invoice number or exact amount fits. Oldest invoice first` };
    return { sure: false, list: [], customer, why: `${phone}, who has no open invoice. Keep it as credit` };
  }
  const same = open.filter(amountFits);
  return same.length === 1 ? { sure: false, list: same, why: `Only the amount fits, invoice ${same[0].number} of ${same[0].customerName}` } : null;
}

module.exports = function run({ now, settings: s, payments, known, pulled, invoices, customers, booked }) {
  const ledger = invoices.map((i) => ({ ...i })); // balances fall as payments are applied
  const listed = (id) => pulled.find((x) => x.transId === id);
  const queue = [
    ...payments.map((p) => ({ ...p, phone: listed(p.transId)?.phone ?? '', payer: p.payer || listed(p.transId)?.payer || '' })),
    ...pulled.filter((x) => !known.includes(x.transId)).map((x) => ({ ...x, receivedAt: now, recovered: true })),
  ].sort((a, b) => (a.paidAt + a.transId < b.paidAt + b.transId ? -1 : 1));

  const decisions = queue.map((p) => {
    const money = `${s.currency} ${p.amount}`;
    const from = `${p.transId}: ${money} from ${p.payer || 'unknown payer'}, account "${p.reference}"`;
    const make = (outcome, why, more = {}) => ({
      transId: p.transId, outcome, recovered: Boolean(p.recovered), why, lines: [], credit: 0, email: '', receipt: '', payment: null, text: `${from}. ${why}.`,
      row: { trans_id: p.transId, amount: p.amount, reference: p.reference, payer: p.payer, paid_at: p.paidAt, status: { apply: 'settled', suggest: 'asked' }[outcome] ?? outcome, note: why, qbo_id: '' }, ...more,
    });
    const real = listed(p.transId);
    if (!real) {
      const minutes = Math.floor((Date.parse(now) - Date.parse(p.receivedAt)) / 60000);
      return minutes >= s.unverifiedAfterMinutes ? make('suspect', `M-PESA does not list it after ${minutes} minutes. Do not release goods against it`) : make('pending', 'M-PESA does not list it yet');
    }
    if (real.amount !== p.amount) return make('mismatch', `M-PESA lists ${s.currency} ${real.amount} for this receipt. Nothing was booked`);
    if (booked.includes(p.transId)) return make('booked', 'It is already in QuickBooks');
    const found = identify(p, ledger, customers);
    if (!found) return make('suspense', 'No open invoice or customer fits');

    let left = p.amount;
    const lines = [];
    for (const inv of found.list) {
      if (left <= 0) break;
      const amount = Math.min(inv.balance, left);
      inv.balance = round(inv.balance - amount);
      left = round(left - amount);
      lines.push({ invoiceId: inv.id, number: inv.number, amount, stillDue: inv.balance });
    }
    const customerId = found.customer?.id ?? found.list[0].customerId;
    const customer = customers.find((c) => c.id === customerId);
    const name = customer?.name ?? found.list[0].customerName;
    const date = `${p.paidAt.slice(0, 4)}-${p.paidAt.slice(4, 6)}-${p.paidAt.slice(6, 8)}`;
    const plan = [...lines.map((l) => `${l.amount} to invoice ${l.number}`), ...(left > 0 ? [`${left} as credit`] : [])].join(', ');
    return make(found.sure ? 'apply' : 'suggest', found.why, {
      lines, credit: left, email: found.list[0]?.email || customer?.email || '',
      receipt: [`We received ${money} by M-PESA on ${date}, receipt ${p.transId}.`, ...lines.map((l) => `Invoice ${l.number}: ${l.amount} applied, ${l.stillDue} still due.`), ...(left > 0 ? [`${left} is kept as credit on your account.`] : [])].join('\n'),
      payment: {
        TotalAmt: p.amount, TxnDate: date, PaymentRefNum: p.transId, PrivateNote: `M-PESA, account "${p.reference}". ${found.why}.`, CustomerRef: { value: customerId }, DepositToAccountRef: { value: s.depositAccountId },
        Line: lines.map((l) => ({ Amount: l.amount, LinkedTxn: [{ TxnId: l.invoiceId, TxnType: 'Invoice' }] })),
      },
      text: `${from}. ${found.why}. Plan for ${name}: ${plan}.`,
    });
  });

  const pick = (...outcomes) => decisions.filter((d) => outcomes.includes(d.outcome));
  const [post, suggest, close] = [pick('apply'), pick('suggest'), pick('booked', 'suspense', 'suspect', 'mismatch')];
  const alerts = [
    ...pick('suspense', 'suspect', 'mismatch').map((d) => d.text),
    ...post.filter((d) => d.credit > 0).map((d) => `${d.transId}: ${s.currency} ${d.credit} more than was owed is kept as credit.`),
    ...(pulled.length >= s.pageSize ? [`M-PESA returned ${pulled.length} payments, a full page. Check the M-PESA portal for any that are missing here.`] : []),
  ];
  return {
    decisions, post, suggest, close, waiting: pick('pending').length,
    approvalText: suggest.length ? [`${suggest.length} M-PESA payment(s) need a decision. Book them as planned?`, ...suggest.map((d) => `- ${d.text}`)].join('\n') : '',
    alertText: alerts.length ? ['M-PESA payments that need attention:', ...alerts.map((a) => `- ${a}`)].join('\n') : '',
  };
};
