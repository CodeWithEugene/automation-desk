'use strict';

const DAY = 86400000;
const isDate = (s) => /^\d{4}-\d{2}-\d{2}$/.test(String(s)) && !Number.isNaN(Date.parse(s)) && new Date(Date.parse(s)).toISOString().startsWith(s);
const covers = (row, date) => row.start <= date && date <= row.end;
const COUNTED = ['approved', 'recorded', 'waiting'];

module.exports = function run({ today, request, employees, policies, blackouts, log, holidays, settings }) {
  const r = request;
  const working = [];
  const employee = employees.find((e) => e.employeeId === r.employeeId);
  const policy = policies.find((p) => p.type === r.type);
  const datesOk = isDate(r.start) && isDate(r.end) && r.start <= r.end;
  const oneYear = datesOk && r.start.slice(0, 4) === r.end.slice(0, 4);
  if (oneYear) {
    for (let t = Date.parse(r.start); t <= Date.parse(r.end); t += DAY) {
      const date = new Date(t).toISOString().slice(0, 10);
      const weekday = new Date(t).getUTCDay();
      if (weekday !== 0 && weekday !== 6 && !holidays.includes(date)) working.push(date);
    }
  }
  const days = r.halfDay && working.length ? 0.5 : working.length;
  const mine = log.filter((row) => row.employeeId === r.employeeId && COUNTED.includes(row.status));
  const problems = [];
  if (!employee) problems.push(`no employee with id ${r.employeeId}`);
  if (!policy) problems.push(`there is no policy for leave type "${r.type}"`);
  if (!datesOk) problems.push('the dates are not valid or end before they start');
  else if (!oneYear) problems.push('the request spans two years, so send one request for each year');
  else if (!working.length) problems.push('there are no working days in that range');
  if (r.halfDay && r.start !== r.end) problems.push('a half day must start and end on the same date');
  const clash = datesOk && mine.find((row) => row.start <= r.end && row.end >= r.start);
  if (clash) problems.push(`it overlaps your request ${clash.requestId} (${clash.start} to ${clash.end})`);

  const duplicate = log.some((row) => row.requestId === r.requestId && row.status !== 'invalid');
  const flags = [];
  let remaining = null;
  let needsHr = false;
  if (!duplicate && !problems.length) {
    if (policy.needsBalance) {
      const used = mine.filter((row) => row.type === r.type && row.start.slice(0, 4) === r.start.slice(0, 4)).reduce((s, row) => s + Number(row.days), 0);
      remaining = Number(employee[`${r.type}Days`] ?? 0) - used;
      if (days > remaining) { flags.push(`needs ${days} day(s) but ${remaining} remain`); needsHr = true; }
    }
    if (policy.needsApproval) {
      const notice = (Date.parse(r.start) - Date.parse(today)) / DAY;
      if (notice < policy.noticeDays) flags.push(`${notice} day(s) of notice, the policy asks for ${policy.noticeDays}`);
      if (days > policy.maxDays) flags.push(`${days} working days in one block, above the usual ${policy.maxDays}`);
      const team = employees.filter((e) => e.team === employee.team);
      const short = working.filter((date) => {
        const away = team.filter((e) => e.employeeId !== r.employeeId && log.some((row) => row.employeeId === e.employeeId && (row.status === 'approved' || row.status === 'recorded') && covers(row, date)));
        return (away.length + 1) / team.length > settings.maxAwayShare;
      });
      if (short.length) flags.push(`more than ${Math.round(settings.maxAwayShare * 100)}% of ${employee.team} would be away on ${short.join(', ')}`);
      const black = blackouts.find((b) => (b.team === employee.team || b.team === '*') && b.start <= r.end && b.end >= r.start);
      if (black) { flags.push(`falls in a blackout period: ${black.reason}`); needsHr = true; }
    }
  }

  // The manager decides. If the manager is away today, their own manager does; with nobody, HR.
  const away = (id) => log.some((row) => row.employeeId === id && (row.status === 'approved' || row.status === 'recorded') && covers(row, today));
  let approver = employee ? employees.find((e) => e.employeeId === employee.managerId && e.employeeId !== r.employeeId) : null;
  if (approver && away(approver.employeeId)) approver = employees.find((e) => e.employeeId === approver.managerId && e.employeeId !== r.employeeId && !away(e.employeeId));
  const approverSlack = approver?.slack || settings.hrChannel;

  const status = duplicate ? 'duplicate' : problems.length ? 'invalid' : policy.needsApproval ? 'decide' : 'record';
  const name = employee ? employee.name : r.employeeId;
  const span = r.start === r.end ? r.start : `${r.start} to ${r.end}`;
  const summary = `${name}: ${r.type} leave, ${span} (${days} working day(s))`;
  return {
    status, requestId: r.requestId, employeeId: r.employeeId, type: r.type, start: r.start, end: r.end, days, remaining, needsHr, problems, flags,
    approver: approver ? approver.name : 'HR', approverSlack, email: employee?.email ?? null, name,
    endExclusive: datesOk ? new Date(Date.parse(r.end) + DAY).toISOString().slice(0, 10) : null,
    message: [summary, ...(remaining === null ? [] : [`Balance before this request: ${remaining} day(s)`]), ...(flags.length ? ['Check:', ...flags.map((f) => `- ${f}`)] : ['No policy checks were raised.'])].join('\n'),
    problemText: `Your leave request ${r.requestId} could not be processed:\n${problems.map((p) => `- ${p}`).join('\n')}`,
  };
};
