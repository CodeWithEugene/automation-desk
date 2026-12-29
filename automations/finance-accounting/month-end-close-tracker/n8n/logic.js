'use strict';

const round = (n) => Math.round((n + Number.EPSILON) * 100) / 100;

// What the ledger says about a task that somebody calls done. Null means that nothing speaks against it.
const CHECKS = {
  suspense: (e) => (Math.abs(e.suspense) >= 0.005 ? `the suspense account still holds ${e.suspense.toFixed(2)}` : null),
  drafts: (e) => (e.drafts > 0 ? `${e.drafts} invoice(s) or bill(s) dated in the period are still draft or awaiting approval` : null),
  bank: (e) => (e.unreconciled > 0 ? `${e.unreconciled} bank transaction(s) in the period are not reconciled` : null),
  balance: (e) => (Math.abs(e.difference) >= 0.005 ? `the trial balance is out by ${e.difference.toFixed(2)}` : null),
};

// Orders tasks so that each comes after everything it depends on. Tasks in a loop never get a place.
function inOrder(tasks) {
  const placed = [];
  const has = new Set();
  for (let grew = true; grew;) {
    grew = false;
    for (const t of tasks) {
      if (!has.has(t.id) && t.dependsOn.every((d) => has.has(d))) { placed.push(t); has.add(t.id); grew = true; }
    }
  }
  return placed;
}

function planErrors(tasks) {
  if (!tasks.length) return ['the Tasks tab is empty'];
  const errors = [];
  const ids = tasks.map((t) => t.id);
  tasks.forEach((t, i) => {
    if (ids.indexOf(t.id) !== i) errors.push(`${t.id} is listed twice`);
    if (!t.owner) errors.push(`${t.id} has no owner`);
    if (!(t.days > 0) || !(t.dueWorkday >= 1)) errors.push(`${t.id} needs a duration above 0 and a due workday from 1`);
    if (t.check && !(t.check in CHECKS)) errors.push(`${t.id} names the unknown check "${t.check}"`);
    t.dependsOn.filter((d) => !ids.includes(d)).forEach((d) => errors.push(`${t.id} waits for ${d}, which does not exist`));
  });
  if (!errors.length) {
    const placed = inOrder(tasks);
    if (placed.length < tasks.length) errors.push(`these tasks wait for each other: ${tasks.filter((t) => !placed.includes(t)).map((t) => t.id).join(', ')}`);
  }
  return errors;
}

module.exports = function run({ period, periodEnd, workday, targetWorkday, tasks, evidence, lockDate, previous }) {
  const errors = planErrors(tasks);
  const head = `Close of ${period}, workday ${workday} (target ${targetWorkday})`;
  const none = { doneCount: 0, taskCount: tasks.length, forecast: null, critical: [], reopened: [], owners: [], escalate: false, escalation: '' };
  if (errors.length) return { stage: 'plan', ...none, board: `${head}: the task list cannot be used.\n${errors.map((e) => `- ${e}`).join('\n')}` };

  const order = inOrder(tasks);
  const byId = new Map(tasks.map((t) => [t.id, t]));
  const finished = new Set();
  const reopened = [];
  for (const t of order) {
    if (t.status !== 'done') continue;
    const early = t.dependsOn.filter((d) => !finished.has(d));
    const problem = (t.check ? CHECKS[t.check](evidence) : null) ?? (early.length ? `it was signed off before ${early.join(', ')}` : null);
    if (problem) reopened.push({ taskId: t.id, name: t.name, owner: t.owner, reason: problem });
    else finished.add(t.id);
  }

  // Forward pass: the earliest end of each open task, in workdays. Backward pass: how much work still follows it.
  const open = order.filter((t) => !finished.has(t.id));
  const end = new Map();
  for (const t of open) end.set(t.id, round(Math.max(workday - 1, ...t.dependsOn.map((d) => end.get(d) ?? 0)) + t.days));
  const after = new Map(open.map((t) => [t.id, 0]));
  for (const t of [...open].reverse()) for (const d of t.dependsOn) if (after.has(d)) after.set(d, Math.max(after.get(d), round(after.get(t.id) + t.days)));
  const last = Math.max(0, ...end.values());
  const forecast = open.length ? Math.ceil(last) : null;
  const critical = open.filter((t) => round(end.get(t.id) + after.get(t.id)) >= last).map((t) => t.id);

  const locked = lockDate !== null && lockDate >= periodEnd;
  const signed = previous !== null && ['signed off', 'waiting for lock'].includes(previous.outcome);
  const stage = open.length ? 'working' : locked ? 'closed' : signed ? 'lock' : 'signoff';

  const why = (t) => reopened.find((r) => r.taskId === t.id)?.reason;
  const lateBy = (t) => Math.max(0, workday - t.dueWorkday);
  const ready = open.filter((t) => t.dependsOn.every((d) => finished.has(d)));
  const describe = (t) => {
    const marks = [`due workday ${t.dueWorkday}`, ...(lateBy(t) ? [`${lateBy(t)} day(s) late`] : []), ...(critical.includes(t.id) ? ['sets the closing date'] : []), ...(why(t) ? [`reopened: ${why(t)}`] : [])];
    return `- ${t.id} ${t.name}: ${marks.join(', ')}`;
  };
  const owners = [...new Set(ready.map((t) => t.owner))].map((owner) => {
    const mine = ready.filter((t) => t.owner === owner);
    const blocked = open.filter((t) => t.owner !== owner && t.dependsOn.some((d) => mine.some((m) => m.id === d)));
    return { owner, taskIds: mine.map((t) => t.id), text: [`You can work on these tasks now for the close of ${period}:`, ...mine.map(describe),
      ...(blocked.length ? ['', `Waiting for you: ${blocked.map((t) => `${t.name} (${t.owner})`).join(', ')}.`] : []), '', 'Add a row with status "done" in the Status tab when you finish one.'].join('\n') };
  });

  const stuck = ready.filter((t) => critical.includes(t.id) && lateBy(t) >= 2);
  const slipped = forecast !== null && forecast > targetWorkday && forecast !== (previous?.forecast ?? null);
  const escalate = slipped || stuck.length > 0;
  const chain = critical.map((id) => `- ${id} ${byId.get(id).name}, ${byId.get(id).owner}, ${byId.get(id).days} day(s)`).join('\n');
  const waiting = open.filter((t) => !ready.includes(t));
  const board = [`${head}: ${finished.size} of ${tasks.length} tasks done.${open.length ? ` Forecast: workday ${forecast}.` : ''}`,
    ...(locked && open.length ? [`The books are already locked to ${lockDate}, but tasks are open.`] : []),
    ...(ready.length ? ['Can be done now:', ...ready.map((t) => `${describe(t)} (${t.owner})`)] : []),
    ...(waiting.length ? ['Waiting:', ...waiting.map((t) => `- ${t.id} ${t.name}: needs ${t.dependsOn.filter((d) => !finished.has(d)).join(', ')}`)] : [])].join('\n');
  return {
    stage, doneCount: finished.size, taskCount: tasks.length, forecast, critical, reopened, owners, escalate, board,
    escalation: escalate ? [`The close of ${period} is heading for workday ${forecast}. The target is ${targetWorkday}.`, 'These tasks set the date:', chain,
      ...(stuck.length ? [`Late by 2 days or more: ${stuck.map((t) => t.id).join(', ')}.`] : [])].join('\n') : '',
  };
};
