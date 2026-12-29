'use strict';

const minutes = (iso) => Math.floor(Date.parse(iso) / 60000);
const iso = (m) => `${new Date(m * 60000).toISOString().slice(0, 16)}:00Z`;
const two = (n) => String(n).padStart(2, '0');
const localText = (m, offset) => {
  const t = new Date((m + offset) * 60000).toISOString();
  const a = Math.abs(offset);
  return `${t.slice(0, 10)} ${t.slice(11, 16)} (UTC${offset < 0 ? '-' : '+'}${two(Math.floor(a / 60))}:${two(a % 60)})`;
};
const dayOf = (m, offset) => Math.floor((m + offset) / 1440);
const weekOf = (day) => Math.floor((day + 3) / 7); // weeks start on Monday

// Is [t, t + length] on a weekday and inside the person's working hours, on their own clock?
function inHours(t, length, offset, from, to) {
  const day = dayOf(t, offset);
  const start = t + offset - day * 1440;
  const weekday = (((day + 4) % 7) + 7) % 7;
  return weekday >= 1 && weekday <= 5 && start >= from * 60 && start + length <= to * 60;
}

// Fill one seat per skill with a different person each, trying the least loaded first.
function fillSeats(seats, taken) {
  if (!seats.length) return [];
  const [seat, ...rest] = seats;
  for (const person of seat.people) {
    if (taken.includes(person.email)) continue;
    const others = fillSeats(rest, [...taken, person.email]);
    if (others) return [{ skill: seat.skill, order: seat.order, ...person }, ...others];
  }
  return null;
}

module.exports = function run({ now, request, stage, interviewers, busy, calendarErrors, booked, settings }) {
  const { candidate } = request;
  const warnings = calendarErrors.map((email) => `The calendar of ${email} cannot be read, so they are left out`);
  const usable = interviewers.filter((p) => !calendarErrors.includes(p.email));
  const missing = stage ? stage.skills.filter((skill) => !usable.some((p) => p.skills.includes(skill))) : [];
  const reasons = [];
  if (!stage) reasons.push(`there is no stage plan for ${request.jobId} ${request.stage}`);
  else if (!stage.skills.length) reasons.push('the stage plan lists no skills');
  if (missing.length) reasons.push(`no interviewer with a readable calendar covers: ${missing.join(', ')}`);
  if (!candidate.emailOk) reasons.push('the candidate has no valid email address');

  const options = [];
  if (!reasons.length) {
    const length = stage.durationMinutes;
    const first = Math.ceil((minutes(now) + settings.noticeHours * 60) / settings.stepMinutes) * settings.stepMinutes;
    const last = minutes(now) + settings.horizonDays * 1440;
    const spans = Object.fromEntries(usable.map((p) => [p.email, (busy[p.email] ?? []).map((b) => [minutes(b.start), minutes(b.end)])]));
    const best = new Map();
    for (let t = first; t + length <= last; t += settings.stepMinutes) {
      if (!inHours(t, length, candidate.utcOffsetMinutes, settings.candidateStartHour, settings.candidateEndHour)) continue;
      const free = usable.filter((p) => inHours(t, length, p.utcOffsetMinutes, p.startHour, p.endHour)
        && !spans[p.email].some(([s, e]) => s < t + length + settings.bufferMinutes && e > t - settings.bufferMinutes))
        .map((p) => {
          const day = dayOf(t, p.utcOffsetMinutes);
          const days = booked.filter((b) => b.interviewers.includes(p.email)).map((b) => dayOf(minutes(b.start), p.utcOffsetMinutes));
          return { ...p, week: days.filter((d) => weekOf(d) === weekOf(day)).length, today: days.filter((d) => d === day).length };
        })
        .filter((p) => p.week < p.weeklyCap && p.today < p.dailyCap)
        .sort((a, b) => a.week - b.week || (a.email < b.email ? -1 : 1));
      // Hardest seat first, so that a rare skill is not used up on a common one.
      const seats = stage.skills.map((skill, order) => ({ skill, order, people: free.filter((p) => p.skills.includes(skill)) }))
        .sort((a, b) => a.people.length - b.people.length || a.order - b.order);
      const panel = fillSeats(seats, []);
      if (!panel) continue;
      const load = panel.reduce((s, p) => s + p.week, 0);
      const day = dayOf(t, candidate.utcOffsetMinutes);
      if (!best.has(day) || load < best.get(day).load) best.set(day, { t, load, panel });
    }
    for (const o of [...best.values()].slice(0, settings.maxOptions)) {
      options.push({
        startUtc: iso(o.t), endUtc: iso(o.t + length), candidateTime: localText(o.t, candidate.utcOffsetMinutes), load: o.load,
        panel: o.panel.sort((a, b) => a.order - b.order).map((p) => ({ skill: p.skill, email: p.email, name: p.name })),
      });
    }
  }
  const status = reasons.length ? 'blocked' : options.length ? 'proposed' : 'no_slot';
  const who = (o) => o.panel.map((p) => `${p.name} (${p.skill})`).join(', ');
  const head = `${request.stage} interview for application ${request.applicationId}`;
  const message = [
    status === 'proposed' ? `${head}. Book the first option that is still free?` : status === 'no_slot' ? `No common time for the ${head} in ${settings.horizonDays} days.` : `Cannot schedule the ${head}: ${reasons.join('; ')}.`,
    ...options.map((o, i) => `${i + 1}. ${o.candidateTime} for the candidate, with ${who(o)}`),
    ...warnings.map((w) => `Note: ${w}.`),
  ].join('\n');
  return { status, applicationId: request.applicationId, stage: request.stage, options, reasons, warnings, message };
};
