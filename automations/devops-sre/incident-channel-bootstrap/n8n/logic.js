'use strict';

const esc = (s) => String(s).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
const minutes = (from, to) => Math.floor((Date.parse(to) - Date.parse(from)) / 60000);
const span = (m) => (m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`);

// Slack allows lowercase letters, digits, hyphens and underscores, 80 characters at most.
function channelName(number, title) {
  const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, 50).replace(/^-+|-+$/g, '');
  return slug ? `inc-${number}-${slug}` : `inc-${number}`;
}

// The same person can be on call through several schedules. Keep the lowest level.
function responders(oncalls, maxLevel) {
  const best = new Map();
  for (const o of oncalls) if (o.level <= maxLevel && (!best.has(o.userId) || o.level < best.get(o.userId).level)) best.set(o.userId, o);
  return [...best.values()].sort((a, b) => a.level - b.level || (a.userId < b.userId ? -1 : 1));
}

function choose({ now, event, incident, service, channels, settings }) {
  const order = settings.priorityOrder;
  // An unknown or missing priority ranks below every known one.
  const rankOf = (p) => (order.includes(p) ? order.indexOf(p) : order.length);
  const rank = rankOf(incident.priority);
  const label = incident.priority ?? 'no priority';
  const own = channels.find((c) => c.incidentId === incident.id);
  const mine = own && !own.parentId ? own : null;

  if (event.type === 'incident.resolved') {
    if (mine && !mine.closedAt) return { action: 'close', reason: 'resolved', target: mine };
    return { action: 'ignore', reason: mine ? 'the channel is already closed' : 'no channel of its own' };
  }
  if (incident.status === 'resolved') return { action: 'ignore', reason: 'the incident is already resolved' };
  if (mine) {
    if (mine.closedAt) return event.type === 'incident.reopened' ? { action: 'update', reason: 'reopened', target: mine } : { action: 'ignore', reason: 'the channel is already closed' };
    if (mine.priority !== incident.priority) return { action: 'update', reason: `priority changed from ${mine.priority ?? 'none'} to ${label}`, target: mine };
    return { action: 'ignore', reason: 'the channel is already open' };
  }

  const critical = service.tier === 1;
  let action = 'ignore';
  if (rank <= rankOf(settings.openAt)) action = 'open';
  else if (critical && (rank <= rankOf(settings.askAt) && rank < order.length || rank === order.length && incident.urgency === 'high')) action = 'ask';
  if (action === 'ignore') return { action, reason: `${label} on a tier ${service.tier} service does not need a channel` };

  if (own) {
    const parent = channels.find((c) => c.incidentId === own.parentId);
    if (!parent || action !== 'open' || rank >= rankOf(parent.priority)) return { action: 'ignore', reason: 'already linked to another incident channel' };
    return { action: 'open', reason: `now ${label}, above the incident it was linked to` };
  }
  // Several incidents on one service within a short time are usually one problem.
  const sibling = channels.filter((c) => !c.parentId && !c.closedAt && c.serviceId === service.id && minutes(c.openedAt, now) <= settings.joinMinutes && rankOf(c.priority) <= rank)
    .sort((a, b) => (a.openedAt > b.openedAt ? -1 : 1))[0];
  if (sibling) return { action: 'join', reason: `#${sibling.channelName} is open for the same service`, target: sibling };
  return { action, reason: action === 'open' ? `${label} is at or above ${settings.openAt}` : `${label} on a tier 1 service` };
}

module.exports = function run(input) {
  const { now, incident, service, oncalls, alerts, settings } = input;
  const { action, reason, target } = choose(input);
  const label = incident.priority ?? 'No priority';
  const title = `${label}: ${esc(incident.title)}`;
  const link = `<${incident.url}|PagerDuty #${incident.number}>`;
  const wide = incident.priority === settings.priorityOrder[0];
  const people = ['open', 'ask', 'update'].includes(action) ? responders(oncalls, wide ? 2 : 1) : [];
  const age = minutes(target ? target.openedAt : incident.createdAt, now);

  let text = '';
  if (action === 'open' || action === 'ask') {
    const shown = alerts.slice(0, 3).map((a) => `- ${esc(a)}`);
    if (alerts.length > 3) shown.push(`- and ${alerts.length - 3} more`);
    text = [
      `*${title}*`, `${esc(service.name)} (tier ${service.tier}), ${incident.status} since ${incident.createdAt.slice(11, 16)} UTC. ${link}`,
      `On call: ${people.length ? people.map((p) => `${esc(p.name)} (level ${p.level})`).join(', ') : 'nobody found, page the duty manager'}`,
      ...(shown.length ? ['Alerts:', ...shown] : ['No alert details were available.']),
      ...(service.runbookUrl ? [`Runbook: ${service.runbookUrl}`] : ['No runbook is registered for this service.']),
      ...(service.dashboardUrl ? [`Dashboard: ${service.dashboardUrl}`] : []), ...(incident.bridgeUrl ? [`Call: ${incident.bridgeUrl}`] : []),
    ].join('\n');
  } else if (action === 'join') text = `Another incident on ${esc(service.name)}: *${title}*. ${link}\nIt is tracked here because this channel opened ${span(age)} ago. If it is a separate problem, raise its priority in PagerDuty and it gets its own channel.`;
  else if (action === 'update') text = `*${title}*\nThis incident was updated: ${reason}. ${link}`;
  else if (action === 'close') text = `Resolved after ${span(age)}: *${title}*. ${link}\nWrite down what is still unclear while it is fresh.`;

  // A review is due after every top incident, and after any other that ran long.
  const review = action === 'close' && (target.priority === settings.priorityOrder[0] || age >= settings.reviewMinutes);
  const state = action === 'close' ? 'RESOLVED' : label;
  return {
    action, reason, channelName: action === 'open' || action === 'ask' ? channelName(incident.number, incident.title) : target?.channelName ?? null, channelId: target?.channelId ?? null,
    people: people.map(({ name, email, level }) => ({ name, email, level })), text, topic: `${state} | ${service.name} | ${incident.url}`.slice(0, 250), review, minutes: age,
  };
};
