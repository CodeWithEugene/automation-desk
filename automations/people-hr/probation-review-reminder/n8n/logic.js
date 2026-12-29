'use strict';

const day = (s) => Math.round(Date.parse(`${s.slice(0, 10)}T00:00:00Z`) / 864e5);
const iso = (d) => new Date(d * 864e5).toISOString().slice(0, 10);

// Calendar months, clamped to the end of a short month: 31 August plus 6 months is 28 February.
function addMonths(date, months) {
  const [y, m, d] = date.split('-').map(Number);
  const last = new Date(Date.UTC(y, m - 1 + months + 1, 0)).getUTCDate();
  return Math.round(Date.UTC(y, m - 1 + months, Math.min(d, last)) / 864e5);
}

module.exports = function run({ now, employees, leave, reviews, reminders, partners, settings }) {
  const today = day(now);
  const lastSent = (key) => reminders.filter((r) => r.key === key).map((r) => r.sentOn).sort().at(-1);
  const out = { today: iso(today), managerMails: [], bookings: [], escalations: [], tickets: [], hrText: null, absenceFlags: [], issues: [], logRows: [] };
  const hrLines = [];
  const log = (key, e, stage, level) => out.logRows.push({ key, employeeId: e.id, stage, level, sentOn: iso(today) });

  for (const e of employees) {
    if (e.status !== 'Active') continue;
    if (!e.hireDate) { out.issues.push(`${e.name}: no hire date, so probation cannot be tracked`); continue; }
    if (e.hireDate < settings.trackHiresFrom) continue;
    const hire = day(e.hireDate);
    const first = e.endDateOverride ? day(e.endDateOverride) : addMonths(e.hireDate, settings.probationMonths);
    const mine = reviews.filter((r) => r.employeeId === e.id).sort((a, b) => (a.submittedAt < b.submittedAt ? -1 : a.submittedAt > b.submittedAt ? 1 : 0));
    const finals = mine.filter((r) => r.stage === 'final');
    if (finals.some((r) => r.outcome === 'pass')) continue;

    // An extension counts only with a later date that was confirmed in writing before the old end date.
    let end = first;
    const notes = [];
    for (const r of finals.filter((x) => x.outcome === 'extend')) {
      if (r.extendedTo && day(r.extendedTo) > end && r.confirmedInWritingOn && day(r.confirmedInWritingOn) <= end) end = day(r.extendedTo);
      else notes.push(` The extension recorded on ${r.submittedAt.slice(0, 10)} is not valid: it needs a later date, confirmed in writing by ${iso(end)}.`);
    }

    if (finals.some((r) => r.outcome === 'fail')) {
      const key = `${e.id}|fail`;
      if (!lastSent(key)) {
        out.tickets.push({ employeeId: e.id, summary: `Probation not passed: ${e.name}`, description: `The manager recorded that ${e.name} has not passed probation (ends ${iso(end)}). HR runs the meeting, the notice and the letter. Nothing was sent to the employee.` });
        log(key, e, 'final', 'fail');
      }
      continue;
    }

    const absent = leave.filter((l) => l.employeeId === e.id).reduce((n, l) => n + Math.max(0, Math.min(day(l.end), end) - Math.max(day(l.start), hire) + 1), 0);
    if (absent > settings.absenceFlagDays) out.absenceFlags.push(e.id);

    const deadline = end - settings.noticeDays;
    const left = deadline - today;
    const middle = hire + Math.floor((first - hire) / 2);
    let stage = 'final';
    let level = today > end ? 'lapsed' : left < 0 ? 'critical' : left <= settings.urgentDays ? 'urgent' : left <= settings.remindDays ? 'remind' : null;
    if (!level) {
      if (mine.some((r) => r.stage === 'midpoint') || today < middle - settings.midpointLeadDays || today > middle + 14) continue;
      [stage, level] = ['midpoint', 'checkin'];
    }

    const key = `${e.id}|${stage}|${iso(end)}|${level}`;
    const before = lastSent(key);
    const repeats = level === 'critical' || level === 'lapsed';
    if (before && !(repeats && today - day(before) >= settings.repeatDays)) continue;

    const extra = (absent > settings.absenceFlagDays ? ` ${absent} days of approved leave fall inside the probation period; consider whether an extension is fair.` : '') + notes.join('');
    const manager = e.managerEmail;
    let sent = false;
    if (level !== 'lapsed') {
      if (!manager) out.issues.push(`${e.name}: no manager email, so the ${stage} reminder reached nobody`);
      else {
        const ask = stage === 'midpoint'
          ? `Please hold a mid-probation check-in with ${e.name} around ${iso(middle)} and record it in the review form.`
          : `${e.name}'s probation ends on ${iso(end)}. Record your decision (pass, extend or end) by ${iso(deadline)}; later than that leaves less than ${settings.noticeDays} days' notice. An extension must be confirmed to ${e.name} in writing before ${iso(end)}.`;
        const late = level === 'critical' ? ' The decision date has passed and HR has been told.' : '';
        out.managerMails.push({ employeeId: e.id, to: manager, subject: `Probation ${stage === 'midpoint' ? 'check-in' : 'decision'}: ${e.name} (${level})`, text: `${ask}${late}${extra}\n\nReview form: ${settings.reviewFormUrl}` });
        sent = true;
      }
    }
    if (level === 'remind' && manager) {
      out.bookings.push({ employeeId: e.id, date: iso(Math.max(today + 1, deadline - 7)), attendee: manager, summary: `Probation review: ${e.name}`, description: `Decision due ${iso(deadline)}. Probation ends ${iso(end)}.` });
    }
    if (level === 'urgent' || repeats) {
      const line = `${level.toUpperCase()}: ${e.name} (${e.department}), probation ends ${iso(end)}, decision due ${iso(deadline)}.${extra}`;
      hrLines.push(line);
      sent = true;
      if (repeats) {
        const partner = partners.find((p) => p.department === e.department);
        out.escalations.push({ employeeId: e.id, to: partner ? partner.email : settings.hrLead, subject: `Probation ${level}: ${e.name}`, text: level === 'lapsed' ? `${line}\n\nThe end date has passed with no recorded outcome. Do not assume either a pass or a fail: check the contract and take advice.` : `${line}\n\nPlease reach the manager today.` });
      }
    }
    const ticketKey = `${e.id}|ticket|${iso(end)}`;
    if (level === 'lapsed' && !lastSent(ticketKey)) {
      out.tickets.push({ employeeId: e.id, summary: `Probation end date passed with no outcome: ${e.name}`, description: `Probation ended ${iso(end)}. No pass, fail or valid extension is on record.${notes.join('')}` });
      log(ticketKey, e, 'final', 'ticket');
    }
    if (sent) log(key, e, stage, level);
  }
  const lines = [...hrLines, ...out.issues];
  if (lines.length) out.hrText = [`Probation reviews, ${iso(today)}`, ...lines.map((l) => `- ${l}`)].join('\n');
  return out;
};
