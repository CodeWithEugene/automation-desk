'use strict';

const MIN = 60000;
const DAY = 1440 * MIN;
const CAUSES = { slow_reply: 'slow reply', wrong_answer: 'wrong answer', not_solved: 'problem not solved', careless: 'careless or rude reply', product_fault: 'product fault', policy: 'policy', billing: 'price or billing', other: 'something else' };
const THREATS = { leaving: 'says they are leaving', public_complaint: 'mentions a public complaint', legal: 'mentions legal action' };
const plain = (s) => s.toLowerCase().replace(/[‘’]/g, "'").replace(/[“”]/g, '"').replace(/\s+/g, ' ').trim();
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const cut = (s, n) => [...s].slice(0, n).join('');

// Add working minutes, Monday to Friday between two hours in UTC.
function addWork(start, minutes, { workStartHour, workEndHour }) {
  let at = Math.ceil(start / MIN) * MIN;
  let left = minutes;
  for (let guard = 0; guard < 60; guard += 1) {
    const midnight = Math.floor(at / DAY) * DAY;
    const [open, close] = [midnight + workStartHour * 60 * MIN, midnight + workEndHour * 60 * MIN];
    const weekday = new Date(midnight).getUTCDay();
    if (weekday > 0 && weekday < 6 && at < close) {
      at = Math.max(at, open);
      const room = (close - at) / MIN;
      if (left <= room) return at + left * MIN;
      left -= room;
    }
    at = midnight + DAY;
  }
  return at;
}

module.exports = function run({ now, ticket, customer, rating, customerText, recentTickets, lead, answer, log, settings: s }) {
  const said = plain(`${rating.comment}\n${customerText}`);
  const proven = (q) => typeof q === 'string' && [...plain(q)].length >= 8 && said.includes(plain(q));
  const issues = [];
  if (answer.error) issues.push(`Claude did not finish: ${answer.error}`);

  // The cause and the threat only count when the customer's own words prove them.
  let cause = null, threat = null;
  if (!answer.error) {
    if (CAUSES[answer.cause] && proven(answer.causeQuote)) cause = answer.cause;
    else issues.push('The cause is a guess, because no quote from the customer proves it');
    if (THREATS[answer.threat] && proven(answer.threatQuote)) threat = answer.threat;
  }

  const priority = s.priorityTiers.includes(customer.tier);
  const repeated = recentTickets >= s.repeatTickets;
  const silent = !rating.comment.trim();
  const praise = !answer.error && answer.praise === true && !threat;
  // Mail scanners open survey links. A bare score with nothing behind it is not worth disturbing the customer.
  const quiet = praise || (silent && !cause && !threat && !answer.error);
  const urgent = !quiet && (threat !== null || (answer.stillOpen === true && (priority || repeated)));
  const level = quiet ? 'check' : urgent ? 'call' : 'reply';

  // The person who is criticised does not handle the recovery.
  const byLead = urgent || cause === 'careless' || ticket.assigneeId === null || Boolean(answer.error);
  const owner = byLead ? { id: lead.id, name: lead.name, slackId: lead.slackId } : { id: ticket.assigneeId, name: 'the ticket owner', slackId: null };
  const due = level === 'check' ? null : addWork(Date.parse(now), level === 'call' ? s.callMinutes : s.replyMinutes, s);
  const dueAt = due === null ? null : new Date(due).toISOString();
  const waitMinutes = due === null ? 0 : Math.ceil((due - Date.parse(now)) / MIN);

  const action = level === 'check' ? (ticket.status === 'closed' ? 'log' : 'note') : ticket.status === 'closed' ? 'followup' : 'reopen';
  const facts = [
    `Score ${rating.score}${silent ? ' without a comment' : `: "${cut(rating.comment.trim(), 300)}"`}`,
    ...(cause ? [`Cause: ${CAUSES[cause]} ("${answer.causeQuote.trim()}")`] : []),
    ...(threat ? [`Risk: the customer ${THREATS[threat]} ("${answer.threatQuote.trim()}")`] : []),
    ...(answer.stillOpen === true && answer.need ? [`Still needed: ${cut(answer.need, 300)}`] : []),
    ...(praise ? ['The words are positive, so the score may be a mistake'] : []),
    ...(repeated ? [`${recentTickets} tickets in the last 30 days`] : []),
    ...(priority ? [`Customer tier: ${customer.tier}`] : []),
    ...issues,
  ];
  const advice = {
    call: 'Phone the customer, or write personally if there is no number. Bring a fix, not only an apology.',
    reply: 'Fix what is still open first. Then write personally and say what you changed.',
    check: 'Read the ticket once. Contact the customer only if you find a real problem.',
  }[level];
  const until = dueAt ? ` by ${dueAt.slice(0, 10)} ${dueAt.slice(11, 16)} UTC` : '';
  const heading = { call: `Recovery call needed${until}.`, reply: `Personal follow-up needed${until}.`, check: 'Low score without clear evidence.' }[level];

  // Count this month's ratings with the same cause, and speak up at every fifth one.
  const same = cause && cause !== 'other' ? log.filter((r) => r.cause === cause && Date.parse(now) - Date.parse(r.loggedAt) < 30 * DAY).length + 1 : 0;
  const pattern = same > 0 && same % s.patternSize === 0 ? `${same} low ratings in 30 days have the same cause: ${CAUSES[cause]}. Latest: ticket ${ticket.id}. Please choose one fix and an owner.` : null;
  return {
    level, action, priority: level === 'call' && !['high', 'urgent'].includes(ticket.priority) ? 'high' : null, cause: cause ?? 'unknown', threat, owner, dueAt, waitMinutes, pattern,
    note: [`${heading} [survey ${rating.responseId}]`, ...facts.map((f) => `- ${f}`), '', advice, ...(level === 'check' ? [] : ['Write #contacted in a private note after a call. A public reply counts by itself.', 'Do not ask the customer to change the score.'])].join('\n'),
    slackText: `${level === 'call' ? ':telephone_receiver:' : ':envelope:'} ${heading} ${slackSafe(customer.name)}, "${slackSafe(ticket.subject)}".\n${facts.map((f) => `- ${slackSafe(f)}`).join('\n')}`,
  };
};
