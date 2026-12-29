'use strict';

const HOUR = 36e5;
const ms = (t) => Date.parse(t);
const round = (n) => Math.round((n + Number.EPSILON) * 10) / 10;
const hours = (s) => (ms(s.end) - ms(s.start)) / HOUR;
const dayNumber = (t) => Math.floor(ms(t) / 864e5);
const weekOf = (t) => Math.floor((dayNumber(t) + 3) / 7); // weeks start on Monday; day 0 was a Thursday
const when = (s) => `${s.start.slice(0, 10)} from ${s.start.slice(11, 16)} to ${s.end.slice(11, 16)} UTC`;

// Length of the run of worked days that would include the new shift.
function runLength(days, day) {
  let n = 1;
  for (let d = day - 1; days.has(d); d -= 1) n += 1;
  for (let d = day + 1; days.has(d); d += 1) n += 1;
  return n;
}

function ruledOut(person, shift, own, unavailable, cfg) {
  const missing = shift.requires.find((code) => !person.qualifications.some((q) => q.code === code && (!q.expires || q.expires >= shift.start.slice(0, 10))));
  if (missing) return `no valid ${missing}`;
  const [from, to] = [ms(shift.start), ms(shift.end)];
  if (own.some((s) => ms(s.start) < to && ms(s.end) > from)) return 'already working then';
  if (unavailable.some((u) => u.employeeId === person.id && ms(u.start) < to && ms(u.end) > from)) return 'marked unavailable';
  const rest = cfg.minRestHours * HOUR;
  if (own.some((s) => (ms(s.end) <= from && from - ms(s.end) < rest) || (ms(s.start) >= to && ms(s.start) - to < rest))) return `less than ${cfg.minRestHours} hours rest`;
  if (runLength(new Set(own.map((s) => dayNumber(s.start))), dayNumber(shift.start)) > cfg.maxConsecutiveDays) return `more than ${cfg.maxConsecutiveDays} days in a row`;
  return null;
}

module.exports = function run({ now, request, shifts, staff, unavailable, pastSwaps, settings }) {
  const out = { status: 'offer', reason: null, requestId: request.requestId, shiftId: request.shiftId, requester: null, candidates: [], excluded: [], managerText: null, declinedText: null, rejectText: null };
  const me = staff.find((p) => p.id === request.employeeId) || null;
  out.requester = me ? { id: me.id, name: me.name, email: me.email } : null;
  if (pastSwaps.some((p) => p.requestId === request.requestId && ['approved', 'declined', 'escalated', 'rejected'].includes(p.status))) return { ...out, status: 'duplicate' };

  const shift = shifts.find((s) => s.id === request.shiftId);
  const problem = !me ? 'we do not know that employee number' : !shift ? 'that shift is not on the roster' : shift.employeeId !== me.id ? 'that shift is not yours' : ms(shift.start) <= ms(now) ? 'that shift has already started' : null;
  if (problem) return { ...out, status: 'reject', reason: problem, rejectText: `Your swap request ${request.requestId} for shift ${request.shiftId} could not be taken: ${problem}.` };

  const head = `Shift swap ${request.requestId}: ${me.name} asked to give up the ${shift.role} shift on ${when(shift)}.`;
  const toManager = (reason) => ({ ...out, status: 'manager', reason, managerText: `${head} ${reason}. ${out.excluded.map((x) => `${x.name}: ${x.why}`).join('; ')}`.trim() });
  if (ms(shift.start) - ms(now) < settings.minNoticeHours * HOUR) return toManager(`It starts in under ${settings.minNoticeHours} hours, so it is not offered automatically`);

  const eligible = [];
  for (const p of staff) {
    if (p.id === me.id) continue;
    const own = shifts.filter((s) => s.employeeId === p.id);
    const week = own.filter((s) => weekOf(s.start) === weekOf(shift.start)).reduce((n, s) => n + hours(s), 0) + hours(shift);
    const why = ruledOut(p, shift, own, unavailable, settings) || (week > p.maxWeeklyHours ? `would pass ${p.maxWeeklyHours} hours in the week` : null);
    if (why) { out.excluded.push({ id: p.id, name: p.name, why }); continue; }
    const recentCovers = pastSwaps.filter((s) => s.status === 'approved' && s.coverId === p.id && ms(now) - ms(s.at) <= settings.fairnessDays * 864e5).length;
    eligible.push({ id: p.id, name: p.name, email: p.email, slackId: p.slackId, weekHours: round(week), overtime: week > settings.overtimeHours, recentCovers });
  }
  // Nobody on overtime first, then whoever covered least lately, then whoever has the fewest hours.
  eligible.sort((a, b) => a.overtime - b.overtime || a.recentCovers - b.recentCovers || a.weekHours - b.weekHours || (a.id < b.id ? -1 : 1));
  if (!eligible.length) return toManager('Nobody can cover it within the rules');

  out.candidates = eligible.slice(0, 2).map((c) => ({ ...c,
    ask: `Can you take ${me.name}'s ${shift.role} shift on ${when(shift)}? It would bring your week to ${c.weekHours} hours${c.overtime ? ', which is overtime' : ''}.`,
    approve: `${head} ${c.name} has agreed to cover. Their week becomes ${c.weekHours} hours${c.overtime ? ' (overtime)' : ''}. Move the shift?` }));
  out.declinedText = `${head} ${out.candidates.map((c) => c.name).join(' and ')} did not accept. Please arrange cover.`;
  return out;
};
