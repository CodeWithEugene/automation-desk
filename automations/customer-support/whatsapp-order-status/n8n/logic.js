'use strict';

const HOUR = 3_600_000;
const HUMAN = ['agent', 'human', 'person', 'refund', 'cancel', 'return', 'change', 'address', 'wrong', 'damaged', 'broken', 'missing', 'complaint', 'not received', 'never arrived', 'not arrived', "didn't arrive"];
const STATUS = ['where', 'track', 'status', 'deliver', 'shipped', 'order', 'arrive', 'parcel', 'package'];
const STOP = ['stop', 'unsubscribe'];

const digits = (s) => String(s ?? '').replace(/[^0-9]/g, '');
// Compare the last 9 digits, so that +44 7700... and 07700... are the same phone.
const samePhone = (a, b) => digits(a).length >= 9 && digits(b).length >= 9 && digits(a).slice(-9) === digits(b).slice(-9);
const day = (t) => t.slice(0, 10);
const closed = (o) => Boolean(o.cancelledAt) || (o.shipments.length > 0 && o.shipments.every((s) => s.deliveredAt));

module.exports = function run({ now, message, history, orders, settings }) {
  const done = (action, reply, reason, extra = {}) => {
    const late = (Date.parse(now) - Date.parse(message.at)) / HOUR >= settings.windowHours;
    // Outside the 24 hour window WhatsApp only accepts an approved template, which can carry a status but not a question.
    const channel = !reply ? 'none' : !late ? 'text' : extra.status ? 'template' : 'none';
    return { action, channel, reply: channel === 'none' ? '' : reply, reason, escalate: action === 'handoff' || (late && Boolean(reply) && channel === 'none'), order: null, status: '', ...extra };
  };
  const text = message.text.toLowerCase().trim();
  const words = text.split(/[^a-z']+/);
  const has = (list) => list.find((w) => (w.includes(' ') ? text.includes(w) : words.some((x) => x.startsWith(w))));

  if (STOP.includes(text)) return done('optout', 'You will get no more messages from us unless you write first.', 'asked to stop');
  const sent = history.filter((h) => h.from === message.from && h.outcome !== 'quiet' && Date.parse(now) - Date.parse(h.at) < HOUR).length;
  if (sent >= settings.maxRepliesPerHour) return done('quiet', '', `${sent} replies to this number in the last hour`);
  if (message.type !== 'text') return done('handoff', 'Thanks. A colleague will look at what you sent.', `sent ${message.type}, not text`);
  const human = has(HUMAN);
  if (human) return done('handoff', 'Thanks. A colleague will take this over and reply here.', `mentions "${human}"`);

  const number = (text.match(/[0-9]+/g) ?? []).find((n) => n.length >= 4 && n.length <= 8);
  if (!number && !has(STATUS)) return done('handoff', 'Thanks. A colleague will read your message and reply here.', 'not an order status question');

  const own = orders.filter((o) => o.phones.some((p) => samePhone(p, message.from)));
  let order;
  if (number) {
    order = own.find((o) => digits(o.name) === number);
    // One answer for "no such order" and "not your order", so that nobody can probe order numbers.
    if (!order) return done('ask', `I could not match order ${number} to this phone number. Please check the number, or reply AGENT for a person.`, 'order not matched to the sender');
  } else {
    const open = own.filter((o) => !closed(o));
    if (open.length > 1) return done('ask', `You have ${open.length} open orders: ${open.map((o) => o.name).join(', ')}. Which one do you mean?`, 'more than one open order');
    order = open[0] ?? [...own].sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1))[0];
    if (!order) return done('ask', 'I found no order for this phone number. Please send the order number from your confirmation email.', 'no order for this phone');
  }

  const say = (action, status, reason) => done(action, `Order ${order.name}: ${status}`, reason, { order: order.name, status });
  if (order.cancelledAt) return say('reply', `it was cancelled on ${day(order.cancelledAt)}. Reply AGENT if that is not what you expected.`, 'cancelled');
  if (!order.shipments.length) {
    const age = (Date.parse(now) - Date.parse(order.createdAt)) / (24 * HOUR);
    if (age > settings.dispatchDays) return say('handoff', `it has not shipped yet and is later than usual. A colleague will check and reply here.`, `not shipped after ${Math.floor(age)} days`);
    return say('reply', 'we are preparing it. You will get the tracking link when it ships.', 'not shipped yet');
  }
  const waiting = order.shipments.filter((s) => !s.deliveredAt);
  if (!waiting.length) return say('reply', `it was delivered on ${day(order.shipments.map((s) => s.deliveredAt).sort().at(-1))}. If you do not have it, reply MISSING.`, 'delivered');
  const s = waiting[0];
  const track = `${s.company ?? 'Carrier'} ${s.number ?? ''}${s.url ? ` ${s.url}` : ''}`.trim();
  const parts = order.shipments.length > 1 ? ` ${order.shipments.length - waiting.length} of ${order.shipments.length} parcels have arrived.` : '';
  const overdue = s.estimatedDeliveryAt && Date.parse(now) - Date.parse(s.estimatedDeliveryAt) > 24 * HOUR;
  const silent = !s.estimatedDeliveryAt && s.inTransitAt && Date.parse(now) - Date.parse(s.inTransitAt) > settings.staleTransitDays * 24 * HOUR;
  if (overdue || silent) return say('handoff', `the parcel looks delayed. Tracking: ${track}. A colleague will chase the carrier and reply here.${parts}`, overdue ? `estimate ${day(s.estimatedDeliveryAt)} has passed` : `in transit since ${day(s.inTransitAt)} with no estimate`);
  return say('reply', `it is on its way${s.estimatedDeliveryAt ? `, expected ${day(s.estimatedDeliveryAt)}` : ''}. Tracking: ${track}.${parts}`, 'in transit');
};
