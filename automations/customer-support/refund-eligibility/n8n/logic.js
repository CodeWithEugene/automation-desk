'use strict';

const DAY = 86400000;
const money = (cents, currency) => `${(cents / 100).toFixed(2)} ${currency}`;
const days = (from, to) => Math.floor((Date.parse(to) - Date.parse(from)) / DAY);
const REASONS = { changed_mind: 'changed their mind', damaged: 'arrived damaged', wrong_item: 'wrong item', not_received: 'did not arrive' };
const OPEN_DISPUTE = ['NEEDS_RESPONSE', 'UNDER_REVIEW'];
const LOST_DISPUTE = ['LOST', 'ACCEPTED'];

// What the policy says about one item: block, ask, wait or doubt, always with a sentence for the evidence list.
function checkItem(item, { reason, askedAt, photos, policy, settings }) {
  const name = `${item.title} x${item.quantity}`;
  if (item.quantity > item.refundableQuantity) return { block: `${name}: only ${item.refundableQuantity} can still be refunded` };
  if (reason === 'not_received') {
    if (item.deliveredAt) return { doubt: `${name}: the carrier reports delivery on ${item.deliveredAt.slice(0, 10)}` };
    if (!item.shippedAt) return { doubt: `${name}: not shipped yet, so stop the shipment first` };
    const waited = days(item.shippedAt, askedAt);
    if (waited < settings.lostAfterDays) return { wait: `${name}: shipped ${waited} days before the request, counted as lost after ${settings.lostAfterDays}` };
    return { fact: `${name}: shipped ${waited} days before the request and never delivered` };
  }
  if (!item.deliveredAt) return { doubt: `${name}: no delivery date, so the time limit cannot be checked` };
  const since = days(item.deliveredAt, askedAt);
  const rule = policy.find((p) => p.productType.toLowerCase() === item.productType.toLowerCase()) ?? policy.find((p) => p.productType === 'default') ?? { windowDays: 0, finalSale: false };
  const limit = reason === 'changed_mind' ? rule.windowDays : settings.claimDays;
  if (reason === 'changed_mind' && rule.finalSale) return { block: `${name}: ${item.productType || 'this product'} is final sale` };
  if (since > limit) return { block: `${name}: asked ${since} days after delivery, the limit is ${limit}` };
  if (reason !== 'changed_mind' && photos === 0) return { ask: 'a photo that shows the problem' };
  return { fact: `${name}: asked ${since} days after delivery, the limit is ${limit}` };
}

// Patterns that need a second look. They are never a reason to refuse by themselves.
function habits(history, askedAt, s) {
  const recent = history.flatMap((o) => o.refundedAt).filter((t) => days(t, askedAt) < 90).length;
  const [spent, back] = [history.reduce((n, o) => n + o.totalCents, 0), history.reduce((n, o) => n + o.refundedCents, 0)];
  const share = spent > 0 ? Math.round((back / spent) * 100) : 0;
  return [
    ...(recent > s.maxRefundsIn90Days ? [`${recent} refunds in the last 90 days`] : []),
    ...(history.length >= 3 && share > s.maxRefundSharePct ? [`${share}% of what this customer spent was refunded`] : []),
  ];
}

module.exports = function run(input) {
  const { ticket, orderName, order, items, unknown, quote, history, previous, problem, settings: s } = input;
  const facts = [], doubts = [];
  const finish = (outcome, reply, why) => {
    const amount = quote && order ? money(quote.amountCents, order.currency) : null;
    const heading = { agent: `Within policy: refund ${amount}.`, lead: `Needs a lead: refund ${amount}.`, return_first: 'Within policy, after the item is back.', ask: 'Something is missing.', wait: 'Too early to refund.',
      decline: 'Outside the policy.', dispute: 'Do not refund. A payment dispute is open or lost.', manual: 'Check this one by hand.', done: 'Already handled.' }[outcome];
    const route = { agent: 0, lead: 1, done: 3 }[outcome] ?? 2;
    return {
      route, outcome, amountCents: ['agent', 'lead'].includes(outcome) ? quote.amountCents : 0, facts, doubts, reply,
      summary: [`Refund request in ticket ${ticket.id}${order ? `, order ${order.name}` : ''} (${REASONS[ticket.reason] ?? 'no reason given'}). ${heading}`, ...(why ? [`- ${why}`] : []), ...facts.map((f) => `- ${f}`), ...doubts.map((d) => `- Check: ${d}`)].join('\n'),
      idempotencyKey: order ? `refund-${ticket.id}-${order.id.split('/').at(-1)}-${order.refundedCents}` : null,
    };
  };

  if (previous) return finish('done', null, `This ticket was already settled as ${previous.status} on ${previous.loggedAt.slice(0, 10)}`);
  if (problem) return finish('manual', null, problem);
  if (!REASONS[ticket.reason]) return finish('ask', 'Could you tell us why you would like a refund?', 'The form has no reason');
  if (!orderName) return finish('ask', 'Could you send us your order number? It is in your confirmation email.', 'The form has no order number');
  // Nothing about the order may reach somebody who only knows its number.
  if (!order || order.email.toLowerCase() !== ticket.email.toLowerCase()) {
    return finish('ask', `We could not match order ${orderName} to your email address. Could you check the number, or write to us from the address you ordered with?`, order ? 'The order belongs to a different email address' : `Shopify has no order ${orderName}`);
  }
  const dispute = order.disputes.find((d) => [...OPEN_DISPUTE, ...LOST_DISPUTE].includes(d));
  if (dispute) return finish('dispute', 'Your bank is already handling a claim for this payment, so we cannot refund it separately. We will reply to your bank with what we know.', `Dispute status is ${dispute}. A refund now could pay the customer twice`);
  if (unknown.length) return finish('ask', `Which items is this about? We could not find ${unknown.join(', ')} in order ${order.name}.`, `Not in the order: ${unknown.join(', ')}`);
  if (!items.length) return finish('decline', `Everything in order ${order.name} has already been refunded.`, 'Nothing is left to refund');

  const checks = items.map((i) => checkItem(i, { ...input, reason: ticket.reason, askedAt: ticket.createdAt }));
  for (const c of checks) if (c.fact || c.wait) facts.push(c.fact ?? c.wait);
  const blocks = checks.filter((c) => c.block).map((c) => c.block);
  if (blocks.length === checks.length) {
    facts.push(...blocks);
    return finish('decline', `We checked your request for order ${order.name}, and our refund policy does not cover it:\n${blocks.map((b) => `- ${b}`).join('\n')}\nIf something is wrong with the product itself, tell us and we will look again.`, null);
  }
  const asks = [...new Set(checks.filter((c) => c.ask).map((c) => c.ask))];
  if (asks.length) return finish('ask', `We are sorry about this. Could you send us ${asks.join(' and ')}?`, `Missing: ${asks.join(' and ')}`);
  if (checks.some((c) => c.wait)) return finish('wait', `Your parcel is still on its way. If it has not arrived ${s.lostAfterDays} days after it was shipped, write to us and we will refund you.`, null);
  if (!quote || quote.amountCents <= 0) return finish('manual', null, 'Shopify suggests no refund for these items');

  // From here on the request is payable. Doubts decide who has to agree.
  doubts.push(...blocks.map((b) => `outside policy: ${b}`), ...checks.filter((c) => c.doubt).map((c) => c.doubt), ...habits(history, ticket.createdAt, s));
  if (order.cancelledAt) doubts.push(`the order was cancelled on ${order.cancelledAt.slice(0, 10)}`);
  if (order.disputes.length) doubts.push(`an earlier dispute ended as ${order.disputes[0]}`);
  if (quote.amountCents > s.agentLimitCents) doubts.push(`the amount is above ${money(s.agentLimitCents, order.currency)}`);
  if (ticket.reason === 'changed_mind' && !ticket.returned && quote.amountCents > s.keepItemCents) {
    return finish('return_first', 'You can return this order. Please send the items back in their original condition. We refund you as soon as they reach us.', null);
  }
  return finish(doubts.length ? 'lead' : 'agent', `We have refunded ${money(quote.amountCents, order.currency)} to your original payment method. Your bank may need a few days to show it.`, null);
};
