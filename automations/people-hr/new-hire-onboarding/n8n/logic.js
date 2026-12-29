'use strict';

const DAY = 86400000;
const list = (v) => String(v ?? '').split(',').map((s) => s.trim()).filter(Boolean);
const yes = (v) => v === true || String(v).toLowerCase() === 'yes';
const isDate = (s) => /^\d{4}-\d{2}-\d{2}$/.test(String(s)) && !Number.isNaN(Date.parse(s));
const shift = (date, days) => new Date(Date.parse(date) + days * DAY).toISOString().slice(0, 10);

module.exports = function run({ now, today, hires, tasks, log, holidays, settings }) {
  const working = (date) => {
    const weekday = new Date(Date.parse(date)).getUTCDay();
    return weekday !== 0 && weekday !== 6 && !holidays.includes(date);
  };
  // n working days after (or, when negative, before) a date.
  const addWorking = (date, n) => {
    let d = date;
    for (let left = Math.abs(n); left > 0;) {
      d = shift(d, Math.sign(n));
      if (working(d)) left -= 1;
    }
    return d;
  };
  const out = { status: 'closed_day', loggedAt: now, tickets: [], approvals: [], managerTasks: [], welcome: [], welcomeRows: [], reminders: [], escalations: [], cancel: [], revoke: [], problems: [] };
  const open = working(today);
  const state = {};
  for (const row of log) state[`${row.hireId}|${row.taskId}`] = row.status; // the latest row wins

  for (const hire of open ? hires : []) {
    const stateOf = (taskId) => state[`${hire.hireId}|${taskId}`];
    const entry = (t, due) => ({ hireId: hire.hireId, name: hire.name, taskId: t.taskId, title: t.title, owner: t.owner, due });
    if (hire.status === 'withdrawn') {
      for (const t of tasks) {
        const s = stateOf(t.taskId);
        if (yes(t.sensitive) && (s === 'open' || s === 'done')) out.revoke.push(entry(t, today));
        else if (s === 'open') out.cancel.push(entry(t, today));
      }
      continue;
    }
    if (hire.status !== 'active') continue;
    if (!isDate(hire.startDate)) { out.problems.push(`${hire.hireId}: start date "${hire.startDate}" is not a YYYY-MM-DD date`); continue; }
    const mine = tasks.filter((t) => t.appliesTo === '*' || list(t.appliesTo).some((a) => a === hire.role || a === hire.employment));
    const soon = today >= addWorking(hire.startDate, -settings.soonDays);
    const welcome = [];
    for (const t of mine) {
      const due = addWorking(hire.startDate, Number(t.offsetDays));
      const s = stateOf(t.taskId);
      if (s === 'done' || s === 'cancelled' || s === 'revoke_requested') continue;
      if (t.dependsOn && !tasks.some((x) => x.taskId === t.dependsOn)) { out.problems.push(`${t.taskId}: depends on unknown task ${t.dependsOn}`); continue; }
      const waiting = !!t.dependsOn && mine.some((x) => x.taskId === t.dependsOn) && stateOf(t.dependsOn) !== 'done';
      if (yes(t.blocking) && soon && due <= today) out.escalations.push({ ...entry(t, due), why: s === 'open' ? 'not done' : waiting ? `waiting for ${t.dependsOn}` : 'not started' });
      else if (s === 'open' && due < today) out.reminders.push(entry(t, due));
      if (s === 'open' || waiting || today < addWorking(due, -settings.leadDays)) continue;
      const item = entry(t, due);
      if (yes(t.sensitive)) out.approvals.push(item);
      else if (t.owner === 'hire') welcome.push(item);
      else if (t.owner === 'manager') out.managerTasks.push(item);
      else out.tickets.push(item);
    }
    if (welcome.length) {
      const email = String(hire.personalEmail ?? '').trim();
      if (!/^[^\s,;<>"]+@[^\s,;<>"]+\.[^\s,;<>"]+$/.test(email)) { out.problems.push(`${hire.hireId}: no usable personal email, so ${welcome.length} task(s) were not sent`); continue; }
      out.welcome.push({ hireId: hire.hireId, email, subject: `Before your first day on ${hire.startDate}`,
        text: [`Hello ${hire.name},`, '', 'Please do the following:', ...welcome.map((w) => `- ${w.title} (by ${w.due})`), '', 'Reply to this email if anything is unclear.'].join('\n') });
      out.welcomeRows.push(...welcome);
    }
  }
  const lines = (items, f) => items.map((i) => `- ${i.name} (${i.hireId}): ${i.title}${f(i)}`).join('\n');
  const acted = ['tickets', 'approvals', 'managerTasks', 'welcome', 'reminders', 'escalations', 'cancel', 'revoke', 'problems'].some((k) => out[k].length);
  out.status = !open ? 'closed_day' : acted ? 'work' : 'nothing';
  out.approvalText = `Access requests for new hires:\n${lines(out.approvals, (i) => `, needed by ${i.due}`)}\nOpen these tickets?`;
  out.managerText = `Manager tasks for new hires:\n${lines(out.managerTasks, (i) => `, by ${i.due}`)}`;
  out.reminderText = `Overdue onboarding tasks:\n${lines(out.reminders, (i) => ` (${i.owner}), was due ${i.due}`)}`;
  out.escalationText = `Blocking tasks for people who start now:\n${lines(out.escalations, (i) => `, ${i.why}, due ${i.due}`)}`;
  out.problemText = `Onboarding data problems:\n${out.problems.map((p) => `- ${p}`).join('\n')}`;
  return out;
};
