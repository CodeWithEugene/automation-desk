'use strict';

const PRIORITIES = ['low', 'normal', 'high', 'urgent'];
const CRITICAL = ['service_down', 'data_loss', 'security_breach'];
const MAJOR = ['many_users_blocked', 'payment_problem'];

// Stands in for the answer when Claude failed or declined.
const UNREAD = { category: 'unsorted', secondCategory: null, confidence: 0, signals: [], incidentId: null, summary: 'Claude could not read this ticket.' };

const plain = (s) => s.toLowerCase().replace(/[‘’]/g, "'").replace(/[“”]/g, '"').replace(/\s+/g, ' ').trim();
const bareSubject = (s) => plain(s).replace(/^((re|fw|fwd):\s*)+/, '');
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;'); // stops <!channel> in a ticket from pinging everyone

module.exports = function run({ now, ticket, customer, recentTickets, incidents, answer: given, settings }) {
  const failed = given.error !== undefined;
  const answer = failed ? UNREAD : given;
  const issues = failed ? [`Claude gave no answer: ${given.error}`] : [];
  const text = plain(`${ticket.subject}\n${ticket.text}`);
  if (!ticket.text.trim()) issues.push('the ticket has no text from the customer');

  // Trust nothing in the answer that cannot be checked against the ticket or the settings.
  const signals = answer.signals.filter(({ kind, quote }) => {
    if (![...CRITICAL, ...MAJOR].includes(kind)) { issues.push(`unknown signal ${kind}`); return false; }
    if ([...plain(quote)].length >= 8 && text.includes(plain(quote))) return true;
    issues.push(`the quote for ${kind} is not in the ticket`);
    return false;
  });
  if (failed) { /* nothing to check */ } else if (!(answer.confidence >= 0 && answer.confidence <= 1)) issues.push(`confidence ${answer.confidence} is outside 0 to 1`);
  else if (answer.confidence < settings.minConfidence) issues.push(`confidence ${answer.confidence} is below ${settings.minConfidence}`);
  const incident = incidents.find((i) => i.id === answer.incidentId) ?? null;
  if (answer.incidentId !== null && !incident) issues.push(`incident ${answer.incidentId} is not open`);

  // A proven security report goes to security, whatever category was suggested.
  const category = signals.some((s) => s.kind === 'security_breach') ? 'security' : answer.category;
  const group = settings.categories.find((c) => c.name === category);
  if (!group && !failed) issues.push(`category ${category} has no team`);
  if (answer.secondCategory !== null && answer.secondCategory !== category) issues.push(`it also asks about ${answer.secondCategory}`);

  // An outage that is already on the status page has a team on it, so it does not page anyone again.
  const paging = signals.filter((s) => CRITICAL.includes(s.kind) && !(incident && s.kind === 'service_down'));
  let level = paging.length ? 3 : signals.length ? 2 : ['how_to', 'feature_request'].includes(category) ? 0 : 1;
  if (level < 2 && settings.priorityTiers.includes(customer.tier)) level += 1;
  if (ticket.priority === 'urgent' && !paging.length) issues.push('it is marked urgent but nothing in the text supports that');
  const priority = PRIORITIES[Math.max(level, PRIORITIES.indexOf(ticket.priority))];

  const age = (t) => Date.parse(now) - Date.parse(t.createdAt);
  const duplicateIds = recentTickets
    .filter((t) => t.id !== ticket.id && !['solved', 'closed'].includes(t.status) && age(t) >= 0 && age(t) <= settings.duplicateDays * 86400000 && bareSubject(t.subject) === bareSubject(ticket.subject))
    .map((t) => t.id);

  const route = paging.length ? 'urgent' : issues.length ? 'review' : 'auto';
  const summary = [...answer.summary].slice(0, 300).join('');
  const who = `${customer.name} (${customer.tier})`;
  const evidence = signals.map((s) => `${s.kind}: "${s.quote}"`);
  const context = [
    ...(incident ? [`Known incident: ${incident.name} ${incident.url}`] : []),
    ...(duplicateIds.length ? [`Possible duplicate of ${duplicateIds.map((id) => `#${id}`).join(', ')}`] : []),
  ];
  return {
    ticketId: ticket.id, route, category, groupId: group ? group.groupId : settings.triageGroupId, priority, summary, issues, duplicateIds, incidentId: incident ? incident.id : null,
    signals: signals.map((s) => s.kind),
    addTags: ['triaged', `cat-${category}`, ...(incident ? [`incident-${incident.id}`] : []), ...(duplicateIds.length ? ['possible-duplicate'] : [])],
    note: [`Automatic triage: ${category}, ${priority} priority.`, `Summary: ${summary}`, `Customer: ${who}`, ...evidence, ...context, ...issues.map((i) => `Check: ${i}`)].join('\n'),
    message: [`Ticket ${ticket.id} from ${slackSafe(who)}: ${category}, ${priority} priority`, slackSafe(summary), ...evidence.map((e) => `> ${slackSafe(e.replace(/\s+/g, ' '))}`), ...context.map(slackSafe), `${settings.zendeskUrl}/agent/tickets/${ticket.id}`].join('\n'),
  };
};
