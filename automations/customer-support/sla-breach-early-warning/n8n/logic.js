'use strict';

const MIN = 60000;
const DAY = 1440 * MIN;
const RANK = { tight: 1, late: 2, escalated: 3, breached: 4 };
const NAMES = { first_reply_time: 'first reply', next_reply_time: 'next reply', periodic_update_time: 'update', pausable_update_time: 'update', requester_wait_time: 'resolution', agent_work_time: 'resolution', total_resolution_time: 'resolution' };
const time = (ms) => `${new Date(ms).toISOString().slice(11, 16)} UTC`;
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const byDeadline = (a, b) => a.due - b.due || a.id - b.id;

// The shift that is running now, or the next one. Shifts may cross midnight.
function shiftOf(agent, now) {
  const at = (s) => (Number(s.slice(0, 2)) * 60 + Number(s.slice(3, 5))) * MIN;
  const length = ((at(agent.endUtc) - at(agent.startUtc) + DAY - 1 + DAY) % DAY) + 1;
  const first = Math.floor(now / DAY) * DAY + at(agent.startUtc);
  const start = [first - DAY, first, first + DAY].find((s) => s + length > now);
  return { on: start <= now, start: Math.max(start, now), end: start + length };
}

// Work through a queue in order of deadline and see when each ticket would be done.
function forecast(queue, shift) {
  let clock = shift.start;
  return [...queue].sort(byDeadline).map((t) => {
    clock += t.minutes * MIN;
    return { id: t.id, done: clock, late: clock > t.due || clock > shift.end, afterShift: clock > shift.end };
  });
}
const lateCount = (plan) => plan.filter((p) => p.late).length;

function judge(t, agent, plan, now, s) {
  const left = Math.floor((t.due - now) / MIN);
  if (t.due <= now) return { level: 'breached', reason: agent ? `${agent.name} owns it` : 'nobody on the roster owns it' };
  if (!agent) return { level: left < s.unownedMinutes ? 'late' : null, reason: t.assigneeId === null ? 'nobody owns it' : 'its owner is not on the roster' };
  const p = plan.find((x) => x.id === t.id);
  const spare = Math.floor((t.due - p.done) / MIN);
  if (p.late) {
    return { level: 'late', reason: !agent.shift.on ? `${agent.name} is off shift until ${time(agent.shift.start)}`
      : p.afterShift ? `${agent.name}'s shift ends at ${time(agent.shift.end)}` : `${agent.name}'s queue reaches it too late, done about ${time(p.done)}` };
  }
  return { level: spare < s.tightMinutes ? 'tight' : null, reason: `${agent.name} has ${spare} min to spare` };
}

module.exports = function run({ now: nowIso, tickets, roster, open, complete, settings: s }) {
  const now = Date.parse(nowIso);
  const agents = roster.map((a) => ({ ...a, shift: shiftOf(a, now), queue: [] }));
  const work = tickets.map((t) => {
    const clock = [...t.clocks].sort((a, b) => Date.parse(a.breachAt) - Date.parse(b.breachAt) || (a.metric < b.metric ? -1 : 1))[0];
    return { ...t, metric: clock.metric, breachAt: clock.breachAt, due: Date.parse(clock.breachAt), minutes: s.handleMinutes[clock.metric] ?? s.handleMinutes.other };
  }).sort(byDeadline);
  for (const t of work) agents.find((a) => a.agentId === t.assigneeId)?.queue.push(t);
  for (const a of agents) a.plan = forecast(a.queue, a.shift);

  const same = (w, t) => w.ticketId === t.id && w.metric === t.metric && w.breachAt === t.breachAt;
  const fresh = [];
  for (const t of work) {
    const agent = agents.find((a) => a.agentId === t.assigneeId) ?? null;
    let { level, reason } = judge(t, agent, agent?.plan, now, s);
    if (!level) continue;
    const before = open.find((w) => same(w, t));
    // A warning that changed nothing goes up one step.
    if (level === 'late' && before && now - Date.parse(before.warnedAt) >= s.escalateMinutes * MIN) level = 'escalated';
    if (before && RANK[level] <= RANK[before.level]) continue;
    const left = Math.floor((t.due - now) / MIN);
    const line = `<${s.zendeskUrl}/agent/tickets/${t.id}|#${t.id}> ${slackSafe(t.subject)}: ${NAMES[t.metric] ?? t.metric} due ${time(t.due)} (${left > 0 ? `${left} min left` : `${-left} min ago`}). ${reason[0].toUpperCase()}${reason.slice(1)}.${t.stale ? ' Zendesk could not confirm this just now.' : ''}`;
    fresh.push({ ...t, agent, level, line });
  }

  // Look for a colleague in the same group who can take a late ticket without missing anything of their own.
  const moves = [];
  for (const t of fresh) {
    if (!['late', 'escalated'].includes(t.level) || t.stale || moves.length >= s.maxMoves) continue;
    const load = (a) => a.queue.reduce((sum, q) => sum + q.minutes, 0);
    const taker = agents.filter((a) => a.agentId !== t.assigneeId && a.groupId === t.groupId && a.shift.on)
      .sort((a, b) => load(a) - load(b) || a.agentId - b.agentId)
      .find((a) => {
        const plan = forecast([...a.queue, t], a.shift);
        return !plan.find((p) => p.id === t.id).late && lateCount(plan) <= lateCount(forecast(a.queue, a.shift));
      });
    if (!taker) continue;
    if (t.agent) t.agent.queue = t.agent.queue.filter((q) => q.id !== t.id);
    taker.queue.push(t);
    t.move = true;
    moves.push({ ticketId: t.id, fromId: t.assigneeId, toId: taker.agentId, toName: taker.name, toSlackId: taker.slackId, line: t.line });
  }

  const nudges = agents.filter((a) => a.shift.on).map((a) => ({ a, mine: fresh.filter((t) => t.agent === a && ['tight', 'late'].includes(t.level)) })).filter((n) => n.mine.length)
    .map(({ a, mine }) => ({ slackId: a.slackId, text: [`${a.name}, these deadlines are close. Take them in this order:`, ...mine.map((t) => `- ${t.line}`)].join('\n') }));
  const forLead = fresh.filter((t) => t.level === 'breached' || (t.level !== 'tight' && !t.move));
  const section = (title, list) => (list.length ? [title, ...list.map((t) => `- ${t.line}`)] : []);
  const leadMessage = forLead.length ? [
    ...section(':red_circle: Already breached:', forLead.filter((t) => t.level === 'breached')),
    ...section(':warning: Will breach, and nobody in the group has room:', forLead.filter((t) => t.level !== 'breached')),
    ...(complete ? [] : ['Not every open ticket was checked. See maxPages and maxTickets.']),
  ].join('\n') : null;

  // A clock that stopped or moved ends its warning. With a partial list nothing can be concluded.
  const ended = complete ? open.filter((w) => !work.some((t) => same(w, t))).map((w) => ({
    ticketId: w.ticketId, metric: w.metric, breachAt: w.breachAt, outcome: w.level === 'breached' ? 'missed' : now < Date.parse(w.breachAt) ? 'met' : 'unclear',
  })) : [];
  return {
    warnings: fresh.map((t) => ({ ticketId: t.id, metric: t.metric, breachAt: t.breachAt, level: t.level, owner: t.agent?.name ?? null })),
    nudges, leadMessage, moves, ended,
    moveMessage: moves.length ? ['These tickets will breach where they are. Move them?', ...moves.map((m) => `- ${m.line} Move to ${m.toName}.`)].join('\n') : null,
  };
};
