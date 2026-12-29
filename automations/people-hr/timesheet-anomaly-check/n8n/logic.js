'use strict';

const DAY = 86400000;
const round = (n) => Math.round((n + Number.EPSILON) * 100) / 100;
const shift = (date, days) => new Date(Date.parse(date) + days * DAY).toISOString().slice(0, 10);
const WEIGHT = { high: 0, medium: 1, low: 2 };

// Harvest sends "9:00am" or "09:00", depending on the account setting.
function clock(text) {
  const m = /^(\d{1,2}):(\d{2})\s*(am|pm)?$/i.exec(String(text ?? '').trim());
  if (!m) return null;
  const hour = m[3] ? (Number(m[1]) % 12) + (m[3].toLowerCase() === 'pm' ? 12 : 0) : Number(m[1]);
  return hour * 60 + Number(m[2]);
}

// Timed stretches of one day. Gaps shorter than a meal break do not interrupt a stretch.
function stretches(spans, mealMinutes) {
  const out = [];
  for (const [from, to] of [...spans].sort((a, b) => a[0] - b[0] || a[1] - b[1])) {
    const last = out.at(-1);
    if (last && from - last[1] < mealMinutes) last[1] = Math.max(last[1], to);
    else out.push([from, to]);
  }
  return out;
}

function check(person, data, days) {
  const { week, settings, holidays } = data;
  const all = data.entries.filter((e) => e.userId === person.userId);
  const mine = all.filter((e) => e.date >= week.start && e.date <= week.end);
  const leave = data.leave.filter((l) => l.userId === person.userId).map((l) => l.date);
  const findings = [];
  const add = (severity, code, date, detail) => findings.push({ severity, code, date, detail });
  let meal = 0;
  for (const date of days) {
    const today = mine.filter((e) => e.date === date);
    const hours = round(today.reduce((s, e) => s + e.hours, 0));
    const weekday = new Date(Date.parse(date)).getUTCDay();
    const offDay = weekday === 0 || weekday === 6 || holidays.includes(date);
    if (!today.length) {
      if (!offDay && !leave.includes(date) && person.weeklyHours >= 35) add('medium', 'missing_day', date, 'no time logged on a working day');
      continue;
    }
    if (today.some((e) => e.running)) add('high', 'running_timer', date, 'a timer is still running');
    if (hours > settings.dailyMax) add('high', 'long_day', date, `${hours} hours in one day, above ${settings.dailyMax}`);
    if (leave.includes(date)) add('medium', 'leave_conflict', date, `${hours} hours logged on a day of approved leave`);
    else if (offDay) add('low', 'off_day_work', date, `${hours} hours on a weekend or holiday`);
    const spans = today.map((e) => [clock(e.started), clock(e.ended)]).filter(([a, b]) => a !== null && b !== null && b > a).sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    let reach = 0;
    if (spans.some(([from, to]) => { const hit = from < reach; reach = Math.max(reach, to); return hit; })) add('high', 'overlap', date, 'two entries cover the same time');
    if (person.mealRule && stretches(spans, settings.mealMinutes).some(([a, b]) => b - a > settings.mealAfterHours * 60)) meal += 1;
    const seen = today.map((e) => [e.project, e.notes, e.hours, e.started ?? ''].join('|'));
    if (new Set(seen).size < seen.length) add('medium', 'duplicate', date, 'the same entry appears twice');
  }
  if (meal) add('medium', 'no_meal_break', '', `${meal} day(s) with more than ${settings.mealAfterHours} hours without a ${settings.mealMinutes} minute break`);
  const hours = round(mine.reduce((s, e) => s + e.hours, 0));
  const approved = data.overtime.filter((o) => o.userId === person.userId && o.weekStart === week.start).reduce((s, o) => s + o.hours, 0);
  const overtime = person.exempt ? 0 : round(Math.max(0, hours - settings.weeklyLimit));
  if (overtime > approved) add('high', 'unapproved_overtime', '', `${overtime} overtime hours, ${approved} approved`);
  const signature = (rows, offset) => rows.map((e) => [shift(e.date, offset), e.project, e.hours, e.started ?? ''].join('|')).sort().join(';');
  const previous = all.filter((e) => e.date < week.start);
  if (mine.length >= 5 && signature(mine, 0) === signature(previous, 7)) add('low', 'copied_week', '', 'identical to the week before');
  const late = mine.filter((e) => (Date.parse(e.createdAt.slice(0, 10)) - Date.parse(e.date)) / DAY > settings.lateDays).length;
  if (late >= 3) add('low', 'late_entry', '', `${late} entries were added more than ${settings.lateDays} days after the work`);
  findings.sort((a, b) => WEIGHT[a.severity] - WEIGHT[b.severity]);
  return { hours, overtime, findings };
}

module.exports = function run(data) {
  const { week, employees, history, settings } = data;
  const days = Array.from({ length: 7 }, (_, i) => shift(week.start, i));
  const base = { weekStart: week.start, weekEnd: week.end, people: [], asks: [], managerDigests: [], repeats: [], ready: [], held: [], logRows: [] };
  if (data.truncated || !employees.length) {
    const why = data.truncated ? 'Harvest returned more than one page of entries' : 'the employee list is empty';
    return { ...base, status: 'blocked', summary: `Timesheet check for ${week.start} did not run: ${why}.`, repeatText: '', readyText: '' };
  }
  const line = (f) => `- ${f.date ? `${f.date}: ` : ''}${f.detail}`;
  for (const person of employees) {
    const { hours, overtime, findings } = check(person, data, days);
    const worst = findings[0]?.severity;
    const route = worst === 'high' ? 'review' : worst === 'medium' ? 'ask' : worst === 'low' ? 'note' : 'clean';
    const p = { userId: person.userId, name: person.name, email: person.email, managerSlack: person.managerSlack, route, hours, overtime, findings };
    base.people.push(p);
    if (route === 'review' || route === 'ask') {
      base.asks.push({ email: person.email, subject: `Please check your timesheet for ${week.start}`,
        text: [`Hello ${person.name},`, '', `Please look at these points in your time for ${week.start} to ${week.end}:`, ...findings.filter((f) => f.severity !== 'low').map(line), '', 'Correct the entries, or reply to say why they are right. Nothing has been changed, and hours you worked will be paid.'].join('\n') });
    }
    const past = history.filter((h) => h.userId === person.userId && h.severity === 'high' && h.weekStart < week.start && h.weekStart >= shift(week.start, -21));
    if (route === 'review' && new Set(past.map((h) => h.weekStart)).size >= 2) base.repeats.push(person.name);
    (route === 'review' ? base.held : base.ready).push(person.name);
    base.logRows.push({ weekStart: week.start, userId: person.userId, severity: worst ?? 'none', codes: findings.map((f) => f.code).join(', '), hours });
  }
  for (const manager of [...new Set(base.people.map((p) => p.managerSlack))]) {
    const team = base.people.filter((p) => p.managerSlack === manager && p.route !== 'clean');
    if (team.length) base.managerDigests.push({ channel: manager, text: [`Timesheets for week of ${week.start}:`, ...team.map((p) => `${p.name}, ${p.hours} h (${p.route}): ${p.findings.map((f) => f.detail).join('; ')}`)].join('\n') });
  }
  const status = base.people.some((p) => p.route !== 'clean') ? 'findings' : 'clean';
  return { ...base, status,
    summary: `Week of ${week.start}: ${base.ready.length} ready for payroll, ${base.held.length} to review (${settings.weeklyLimit} h overtime line).`,
    repeatText: `Serious timesheet findings in at least 3 of the last 4 weeks: ${base.repeats.join(', ')}.`,
    readyText: `Ready for payroll, week of ${week.start}: ${base.ready.join(', ') || 'nobody'}.\nNeeds review first: ${base.held.join(', ') || 'nobody'}.\nRelease the ready list to payroll?` };
};
