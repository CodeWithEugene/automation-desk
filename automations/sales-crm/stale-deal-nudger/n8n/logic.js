'use strict';

const DAY = 86400000;
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const count = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;
const grouped = (n) => String(Math.round(n)).replace(/\B(?=(\d{3})+$)/g, ',');

module.exports = function run({ now, deals, stages, reps, nudges, snoozes, wonDays, listCut, settings: s }) {
  const localDay = (iso) => new Date(Date.parse(iso) + s.utcOffsetMinutes * 60000).toISOString().slice(0, 10);
  const today = localDay(now);
  const since = (day) => (Date.parse(today) - Date.parse(day)) / DAY; // whole days; negative for a day ahead
  const sorted = [...wonDays].sort((a, b) => a - b);
  const mid = sorted.length >> 1;
  const usualDays = sorted.length < s.minWon ? null : Math.floor(sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2);

  const due = [], notes = [];
  for (const d of deals) {
    const stage = stages.find((x) => x.id === d.stageId);
    const limit = stage?.limitDays || s.defaultLimitDays;
    const touched = [d.addedAt, d.stageChangedAt, d.lastMailAt, d.lastContactAt].filter(Boolean).reduce((a, b) => (Date.parse(a) >= Date.parse(b) ? a : b));
    const quietDays = since(localDay(touched));
    const planIn = d.nextActivityDate ? -since(d.nextActivityDate) : null;
    const planned = planIn !== null && planIn >= 0 && planIn <= s.parkDays;
    const quiet = quietDays > limit && !planned;
    const latePlan = d.closeDate !== null && since(d.closeDate) > 0;
    if (!quiet && !latePlan) continue;

    const snooze = snoozes.find((x) => x.dealId === d.id && since(x.until) <= 0);
    if (snooze && -since(snooze.until) > s.maxSnoozeDays) notes.push(`Snooze for deal ${d.id} until ${snooze.until} is ignored. The limit is ${s.maxSnoozeDays} days`);
    else if (snooze) continue;
    const log = nudges.filter((n) => n.dealId === d.id);
    if (log.some((n) => n.outcome === 'kept' && since(localDay(n.loggedAt)) < s.keepDays)) continue;

    // Reminders start again from the first step after any contact.
    let step;
    if (quiet) {
      const earlier = log.filter((n) => n.kind === 'quiet' && Date.parse(n.loggedAt) > Date.parse(touched));
      const last = Math.max(0, ...earlier.map((n) => n.step));
      const lastDays = Math.min(...earlier.filter((n) => n.step === last).map((n) => since(localDay(n.loggedAt))));
      if (last > 0 && lastDays < s.gapDays[Math.min(last, s.gapDays.length) - 1]) continue;
      step = Math.min(last + 1, 4);
    } else {
      if (log.some((n) => n.kind === 'date' && since(localDay(n.loggedAt)) < s.dateRepeatDays)) continue;
      step = 1;
    }
    const age = since(localDay(d.addedAt));
    const why = [
      ...(quiet ? [`no customer contact for ${count(quietDays, 'day')} (limit ${limit} in ${stage?.name ?? 'this stage'})`,
        planIn === null ? 'nothing is planned' : planIn < 0 ? `the planned activity of ${d.nextActivityDate} is overdue` : `the next activity is ${planIn} days away`] : []),
      ...(latePlan ? [`the expected close date ${d.closeDate} has passed`] : []),
      ...(usualDays !== null && age > usualDays * s.cycleFactor ? [`open for ${age} days, while won deals take ${usualDays}`] : []),
    ];
    const rate = s.rates[d.currency] ?? 0;
    if (!rate) notes.push(`No exchange rate for ${d.currency}, so deal ${d.id} is ranked last`);
    due.push({ deal: d, rep: reps.find((r) => r.ownerId === d.ownerId) ?? null, kind: quiet ? 'quiet' : 'date', step, quietDays, touched, why, weight: d.value * rate * Math.min(3, quietDays / limit),
      line: `- <${s.webUrl}/deal/${d.id}|${slackSafe(d.title)}> (${d.currency} ${grouped(d.value)}): ${slackSafe(why.join('; '))}` });
  }
  due.sort((a, b) => b.weight - a.weight || a.deal.id - b.deal.id);

  const messages = [], tasks = [], log = [];
  const record = (x) => log.push({ loggedAt: now, dealId: x.deal.id, kind: x.kind, step: x.step, ownerId: x.deal.ownerId, outcome: 'sent' });
  for (const rep of reps) {
    const mine = due.filter((x) => x.rep === rep && x.step <= 2);
    const now1 = mine.slice(0, s.maxPerRep);
    if (!now1.length) continue;
    now1.forEach(record);
    const away = rep.awayUntil !== null && since(rep.awayUntil) <= 0;
    const rest = mine.length - now1.length;
    const part = (title, list) => (list.length ? [title, ...list.map((x) => x.line)] : []);
    messages.push({ slackId: away ? rep.managerSlackId : rep.slackId, text: [
      away ? `${slackSafe(rep.name)} is away until ${rep.awayUntil}. Please find cover for ${count(now1.length, 'deal')}:` : `Hello ${slackSafe(rep.name)}, ${count(now1.length, 'deal')} ${now1.length === 1 ? 'needs' : 'need'} a next step.`,
      ...part('*First reminder*', now1.filter((x) => x.step === 1)), ...part('*Second reminder, your manager sees these next*', now1.filter((x) => x.step === 2)),
      ...(rest ? [`${count(rest, 'more deal')} will follow another day.`] : []),
      'Contact the customer, plan an activity, or add the deal to the Snooze tab with a reason.'].join('\n') });
    now1.filter((x) => x.kind === 'quiet' && x.step === 1).forEach((x) => tasks.push({ dealId: x.deal.id, ownerId: x.deal.ownerId, subject: `Plan the next step for ${x.deal.title}`, note: x.why.join('; '), dueDate: today }));
  }
  for (const manager of [...new Set(reps.map((r) => r.managerSlackId))]) {
    const late = due.filter((x) => x.rep?.managerSlackId === manager && x.step === 3);
    if (!late.length) continue;
    late.forEach(record);
    messages.push({ slackId: manager, text: [`${count(late.length, 'deal')} had two reminders and still no customer contact.`, ...late.map((x) => `${x.line} (${slackSafe(x.rep.name)})`), 'Without contact, you will be asked whether to close them.'].join('\n') });
  }

  const orphans = due.filter((x) => !x.rep);
  if (orphans.length) notes.push(`The owner is not on the Reps tab for deal ${orphans.map((x) => x.deal.id).join(', ')}`);
  if (listCut) notes.push(`More than ${s.pageSize} open deals. Only the ones updated longest ago were checked`);
  // One question at a time, for the deal that has been quiet longest.
  const close = due.filter((x) => x.rep && x.step === 4).sort((a, b) => b.quietDays - a.quietDays || a.deal.id - b.deal.id)[0] ?? null;
  return {
    messages, tasks, log,
    close: close ? { dealId: close.deal.id, ownerId: close.deal.ownerId, title: close.deal.title, stageChangedAt: close.deal.stageChangedAt, managerSlackId: close.rep.managerSlackId, repSlackId: close.rep.slackId,
      question: `Close this deal as lost? ${slackSafe(close.rep.name)} and you were reminded, and nothing happened.\n${close.line}` } : null,
    opsMessage: notes.length ? `Deal reminders need attention\n${notes.map((n) => `- ${slackSafe(n)}`).join('\n')}` : null,
  };
};
