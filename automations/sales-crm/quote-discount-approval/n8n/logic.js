'use strict';

const DAY = 86400000;
const rnd = (n, digits) => { const f = 10 ** digits; return Math.floor((n + Number.EPSILON) * f + 0.5) / f; };
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const LEVELS = ['rep', 'manager', 'finance', 'cfo'];

module.exports = function run({ now, reason, quote, lines, products, people, decisions, settings: s }) {
  const today = now.slice(0, 10);
  const money = (n) => `${quote.currency} ${n.toFixed(2)}`;
  const fingerprint = `${quote.currency} ${quote.total ?? '-'} ${lines.map((l) => `${l.id}:${l.quantity}:${l.amount}`).sort().join('|')}`;
  const rate = s.rates[quote.currency] ?? null;
  const notes = [];

  // List prices come from the product library. A price that the rep typed over would hide the discount.
  let list = 0, net = 0, cost = 0, costKnown = true, custom = 0;
  const priced = lines.map((l) => {
    const product = products.find((p) => p.id === l.productId);
    const listPrice = product && product.price !== null && rate ? product.price / rate : null;
    if (listPrice === null) custom += 1;
    if (product && product.cost !== null && rate) cost += (product.cost / rate) * l.quantity;
    else costKnown = false;
    const lineList = Math.max(listPrice ?? l.price, l.price) * l.quantity;
    list += lineList;
    net += l.amount;
    return { name: l.name, pct: lineList > 0 ? rnd((1 - l.amount / lineList) * 100, 1) : 0 };
  });
  if (quote.total !== null && quote.total < net - 0.01) {
    notes.push('The quote total is lower than its lines, so a discount on the whole quote is included');
    net = quote.total;
  }
  const discount = list > 0 ? rnd((1 - net / list) * 100, 1) : 0;
  const margin = costKnown && net > 0 ? rnd((1 - cost / net) * 100, 1) : null;

  // Other quotes for the same deal count towards its size, so splitting a deal does not lower the approver.
  const recent = (d) => (Date.parse(now) - Date.parse(d.loggedAt)) / DAY <= s.approvalDays;
  const others = new Map();
  for (const d of decisions) if (quote.dealId && d.dealId === quote.dealId && d.quoteId !== quote.id && recent(d)) others.set(d.quoteId, d);
  const other = [...others.values()].filter((d) => d.outcome !== 'refused');
  const netBase = rnd(net * (rate ?? 1), 2);
  const dealSize = netBase + other.reduce((sum, d) => sum + d.netBase, 0);
  const large = dealSize >= s.largeDeal;
  if (other.length) notes.push(`${other.length === 1 ? 'Another quote' : `${other.length} other quotes`} for the same deal from the last ${s.approvalDays} days counted towards its size`);

  const limits = large ? s.limitsLarge : s.limits;
  const why = [];
  let level = limits.filter((x) => discount > x).length;
  if (level) why.push(`The discount of ${discount.toFixed(1)}% is above ${limits[level - 1]}%${large ? ' for a large deal' : ''}`);
  const raise = (to, text) => { if (level < to) level = to; why.push(text); };
  if (margin !== null && margin < s.marginCfo) raise(3, `The margin of ${margin.toFixed(1)}% is below ${s.marginCfo}%`);
  else if (margin !== null && margin < s.marginFinance) raise(2, `The margin of ${margin.toFixed(1)}% is below ${s.marginFinance}%`);
  const deep = priced.filter((l) => l.pct > s.lineLimit);
  if (deep.length) raise(1, `More than ${s.lineLimit}% off on ${deep.map((l) => `${l.name} (${l.pct.toFixed(1)}%)`).join(', ')}`);
  if (!costKnown && discount > 0) raise(1, 'The margin is unknown, because a cost price is missing');
  if (custom) notes.push(rate ? `${custom} of ${lines.length} lines have no price in the product library, so the price on the quote was used` : `There is no exchange rate for ${quote.currency}, so the prices on the quote were used`);

  const out = { action: 'free', level: LEVELS[level], discount, margin, repSlackId: null, approvers: [], card: null, repMessage: null, opsMessage: null, fingerprint, row: null };
  const name = `<https://app.hubspot.com/contacts/${s.portalId}/record/0-14/${quote.id}|${slackSafe(quote.title)}>`;
  const person = (id) => people.find((p) => p.ownerId === id) ?? null;
  const rep = person(quote.ownerId);
  if (!rep) return { ...out, action: 'stuck', opsMessage: `Quote ${name} cannot be checked. Its owner ${quote.ownerId || '(empty)'} is not on the People tab.` };
  out.repSlackId = rep.slackId;
  const back = (text) => ({ ...out, action: 'return', repMessage: `Quote ${name} was not sent for approval. ${text}` });

  if (['APPROVED', 'APPROVAL_NOT_NEEDED'].includes(quote.status)) return back('It is already published. Make a copy and change that.');
  if (quote.status === 'PENDING_APPROVAL') return back('It is already waiting for an answer.');
  if (!lines.length) return back('It has no line items.');
  if (!quote.expires || quote.expires < today) return back('Its expiry date is missing or has passed.');

  const row = (outcome, approvedBy) => ({ loggedAt: now, quoteId: quote.id, dealId: quote.dealId, title: quote.title, owner: rep.name, discount, margin: margin ?? '', netBase, level: LEVELS[level], outcome, approvedBy, reason, fingerprint });
  const same = decisions.filter((d) => d.quoteId === quote.id && d.fingerprint === fingerprint).pop();
  if (same?.outcome === 'refused') return back(`The same prices were refused on ${same.loggedAt.slice(0, 10)}. Change the quote first.`);
  if (same?.outcome === 'approved' && recent(same)) {
    return { ...out, row: row('approved before', same.approvedBy), repMessage: `Quote ${name} was approved on ${same.loggedAt.slice(0, 10)} by ${slackSafe(same.approvedBy)} and has not changed. You can publish it.` };
  }
  if (!level) return { ...out, row: row('within limit', ''), repMessage: `Quote ${name} needs no approval. The discount is ${discount.toFixed(1)}%. You can publish it.` };
  if (reason.length < s.minReason) return back(`It needs approval by ${LEVELS[level]}. Please send it again with a reason, for example a competing offer or a longer contract.`);

  const away = (p) => p.awayUntil !== null && p.awayUntil >= today;
  const missing = [];
  for (const role of level === 1 ? ['manager'] : ['manager', LEVELS[level]]) {
    let p = role === 'manager' ? person(rep.managerId) : people.find((x) => x.role === role) ?? null;
    if (p && away(p)) p = person(p.deputyId);
    if (p && (p.ownerId === rep.ownerId || away(p))) p = null; // nobody approves their own quote
    if (!p) missing.push(role);
    else if (!out.approvers.some((a) => a.slackId === p.slackId)) out.approvers.push({ name: p.name, slackId: p.slackId });
  }
  if (missing.length) return { ...out, approvers: [], action: 'stuck', opsMessage: `Quote ${name} needs approval, but nobody is available as ${missing.join(' and ')}. Check managers and deputies on the People tab.` };

  const refused = decisions.filter((d) => d.quoteId === quote.id && d.outcome === 'refused').pop();
  if (refused) notes.push(`An earlier version with ${refused.discount.toFixed(1)}% was refused on ${refused.loggedAt.slice(0, 10)}`);
  const by = out.approvers.map((a) => a.name).join(' and ');
  out.card = [`Approve this discount? ${name} by ${slackSafe(rep.name)}`, `List ${money(list)}, offered ${money(net)}: ${discount.toFixed(1)}% off. Margin ${margin === null ? 'unknown' : `${margin.toFixed(1)}%`}.`,
    ...why.map((x) => `- ${slackSafe(x)}`), ...notes.map((x) => `- ${x}`), `Reason from the rep: ${slackSafe(reason)}`].join('\n');
  out.repMessage = `Quote ${name} was approved by ${slackSafe(by)}. You can publish it. If you change a price, send it for approval again.`;
  return { ...out, action: 'ask', row: row('approved', by) };
};
