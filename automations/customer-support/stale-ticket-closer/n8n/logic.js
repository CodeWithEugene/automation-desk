'use strict';

const plain = (s) => s.toLowerCase().split(/\s+/).filter(Boolean).join(' ');
const html = (s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
const slackSafe = html; // Slack asks for the same three characters
const isReminder = (m) => m.from === 'agent' && /reminder [0-9] of [0-9] for ticket/.test(plain(m.text));

// Working days after `from`, up to and including `to`.
function workingDays(from, to, holidays) {
  let days = 0;
  for (let t = Date.parse(from) + 86400000; t <= Date.parse(to); t += 86400000) {
    const d = new Date(t);
    if (![0, 6].includes(d.getUTCDay()) && !holidays.includes(d.toISOString().slice(0, 10))) days += 1;
  }
  return days;
}

// What the ticket is waiting for, read from its public messages and Claude's reading of our last message.
function assess(ticket, today, holidays, settings) {
  const { messages, reading } = ticket;
  const result = (action, reason, more = {}) => ({ action, reason, ...more });
  if (ticket.long) return result('check', 'the conversation is longer than one page');
  const last = messages.at(-1);
  if (!last || last.from === 'customer') return result('back', 'the customer wrote last');

  const asked = messages.findLastIndex((m) => m.from === 'agent' && !isReminder(m));
  if (asked === -1) return result('check', 'no message from an agent was found');
  const sent = messages.length - 1 - asked; // only reminders can follow our last real message
  const waited = workingDays(last.at.slice(0, 10), today, holidays);
  if (waited < settings.stepDays) return result('wait', `${waited} working day(s) since our last message`);
  if (ticket.newer.length) return result('hand', `the customer wrote again in ticket ${ticket.newer.join(', ')}`);

  if (!reading || reading.error) return result('check', 'Claude did not finish');
  const quoted = plain(reading.quote).length >= 8 && plain(messages[asked].text).includes(plain(reading.quote));
  if (reading.waitingFor === 'us' && quoted) return result('back', `we promised something: "${reading.quote.trim()}"`);
  const ask = reading.ask.trim();
  const clear = reading.waitingFor === 'nobody' || (reading.waitingFor === 'customer' && quoted && ask && ask.length <= 200 && !/http|www\./i.test(ask));
  if (!clear) return result('check', 'it is not clear who has to act');

  const of = reading.waitingFor === 'nobody' ? 1 : 2;
  if (sent < of) return result('remind', `reminder ${sent + 1} of ${of}`, { number: sent + 1, of, ask: reading.waitingFor === 'nobody' ? '' : ask });
  const tag = ticket.tags.find((t) => settings.protectedTags.includes(t));
  if (ticket.priority === 4) return result('hand', 'urgent tickets are closed by a person');
  if (tag) return result('hand', `tag ${tag} is closed by a person`);
  return result('close', `no answer to ${of} reminder(s)`);
}

function reminderBody(ticket, { number, of, ask }, stepDays) {
  const lines = ask ? ['We are still waiting for this from you:', `<b>${html(ask)}</b>`, 'Please reply to this message.'] : ['Did our last answer solve this? If not, please reply to this message and tell us what is still wrong.'];
  if (number === of) lines.push(`If we do not hear from you, we will mark the ticket as resolved in about ${stepDays} working days. A reply opens it again at any time.`);
  return ['Hello,', ...lines, `Reminder ${number} of ${of} for ticket ${ticket.id}`].join('<br><br>');
}

module.exports = function run({ today, holidays, tickets, stats, settings }) {
  const told = new Set(); // one message per customer and run
  const results = [...tickets].sort((a, b) => a.id - b.id).map((ticket) => {
    let r = assess(ticket, today, holidays, settings);
    if (['remind', 'close'].includes(r.action)) {
      if (told.has(ticket.requesterId)) r = { action: 'wait', reason: 'this customer already gets a message today' };
      told.add(ticket.requesterId);
    }
    return { ticket, ...r };
  });
  const of = (action) => results.filter((r) => r.action === action);

  const reopenedPct = stats.closed ? Math.round((stats.reopened / stats.closed) * 100) : 0;
  const paused = stats.closed >= settings.minClosedForRate && reopenedPct >= settings.maxReopenedPct;
  const closing = of('close');
  const needsApproval = closing.length > 0 && (paused || closing.length > settings.maxAutoClose);
  const why = paused ? `${reopenedPct}% of the tickets closed this way in the last 30 days came back (limit ${settings.maxReopenedPct}%)` : `${closing.length} tickets is more than the daily limit of ${settings.maxAutoClose}`;
  const line = (r) => `- ${r.ticket.id} ${slackSafe(r.ticket.subject)}: ${slackSafe(r.reason)}`;
  const list = (title, rows) => (rows.length ? ['', title, ...rows.map(line)] : []);

  return {
    reminders: of('remind').map((r) => ({ ticketId: r.ticket.id, body: reminderBody(r.ticket, r, settings.stepDays) })),
    reopen: of('back').map((r) => ({ ticketId: r.ticket.id, note: `This ticket was set to waiting on the customer, but ${html(r.reason)}. It is open again.` })),
    closures: closing.map((r) => ({ ticketId: r.ticket.id, tags: [...r.ticket.tags.filter((t) => t !== 'auto-resolved'), 'auto-resolved'],
      body: `Hello,<br><br>We did not hear from you, so we marked ticket ${r.ticket.id} as resolved. Nothing is deleted. Reply to this message and it opens again.` })),
    needsApproval,
    question: needsApproval ? [`Resolve ${closing.length} ticket(s) without an answer? This needs a person because ${why}.`, ...closing.map(line)].join('\n') : '',
    reopenedPct,
    rows: results.filter((r) => r.action !== 'wait').map((r) => ({ ticketId: r.ticket.id, action: r.action === 'close' && needsApproval ? 'close, needs approval' : r.action, reason: r.reason })),
    digest: [
      `*Waiting tickets, ${today}*`,
      `${of('remind').length} reminded, ${closing.length} ${needsApproval ? 'waiting for approval to resolve' : 'resolved'}, ${of('back').length} back to open, ${of('hand').length + of('check').length} for a person, ${of('wait').length} left alone. Reopened in 30 days: ${stats.reopened} of ${stats.closed}.`,
      ...list('*We owe an answer*', of('back')), ...list('*Close or continue by hand*', of('hand')), ...list('*Please check*', of('check')),
    ].join('\n'),
  };
};
