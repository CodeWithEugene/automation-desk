'use strict';

const DAY = 86_400_000;
const WORDS = {
  1: ['outage', 'down', 'breach', 'data loss', 'cannot log in', "can't log in"],
  2: ['error', 'broken', 'failing', 'fails', 'blocked'],
};

// Adds working minutes, Monday to Friday 09:00 to 17:00 UTC.
function addWorkingMinutes(from, minutes) {
  let t = from;
  let left = minutes * 60_000;
  for (;;) {
    const midnight = Math.floor(t / DAY) * DAY;
    const weekday = new Date(t).getUTCDay();
    const open = midnight + 9 * 3_600_000;
    const close = midnight + 17 * 3_600_000;
    if (weekday === 0 || weekday === 6 || t >= close) t = open + DAY;
    else {
      const start = Math.max(t, open);
      if (left <= close - start) return start + left;
      left -= close - start;
      t = open + DAY;
    }
  }
}

module.exports = function run({ now, ticket, account, comments, openCount, log, settings }) {
  const skip = (reason) => ({ action: 'skip', reason, tier: null, severity: null, ackBy: null, finalBy: null, page: false, priority: null, summary: '', accountManager: null });
  const tier = account?.tier ?? (ticket.tags.includes('vip') ? 'gold' : null);
  if (tier !== 'platinum' && tier !== 'gold') return skip('not a VIP account');
  if (['solved', 'closed'].includes(ticket.status)) return skip(`ticket is ${ticket.status}`);
  if (comments.some((c) => c.public && c.fromAgent)) return skip('an agent already replied');

  const text = `${ticket.subject} ${ticket.description}`.toLowerCase();
  const words = text.split(/[^a-z']+/);
  const has = (level) => WORDS[level].find((w) => (w.includes(' ') ? text.includes(w) : words.includes(w)));
  let severity = 3;
  let why = 'no urgent words';
  if (ticket.priority === 'urgent' || has(1)) [severity, why] = [1, has(1) ? `says "${has(1)}"` : 'marked urgent'];
  else if (ticket.priority === 'high' || has(2)) [severity, why] = [2, has(2) ? `says "${has(2)}"` : 'marked high'];
  if (severity > 1 && openCount >= settings.pileUp) [severity, why] = [severity - 1, `${why}, ${openCount} open tickets`];

  if (log.some((l) => l.severity <= severity)) return skip('already escalated at this severity');

  const minutes = settings.ackMinutes[tier][severity - 1];
  const created = Date.parse(now);
  // Severity 1 and 2 run around the clock. Severity 3 counts working hours only.
  const due = (from) => (severity < 3 ? from + minutes * 60_000 : addWorkingMinutes(from, minutes));
  const ackBy = due(created);
  const hour = new Date(now).getUTCHours();
  const weekday = new Date(now).getUTCDay();
  const offHours = weekday === 0 || weekday === 6 || hour < 9 || hour >= 17;
  const iso = (t) => new Date(t).toISOString();
  return {
    action: 'escalate', reason: why, tier, severity, ackBy: iso(ackBy), finalBy: iso(due(ackBy)),
    page: severity === 1 || (severity === 2 && tier === 'platinum' && offHours),
    priority: severity === 1 ? 'urgent' : severity === 2 ? 'high' : 'normal',
    summary: `Severity ${severity} ${tier} ticket ${ticket.id} from ${account?.name ?? 'a tagged VIP'}: ${ticket.subject} (${why}). Reply due ${iso(ackBy).slice(0, 16)}Z.`,
    accountManager: account?.manager ?? settings.fallbackManager,
  };
};
