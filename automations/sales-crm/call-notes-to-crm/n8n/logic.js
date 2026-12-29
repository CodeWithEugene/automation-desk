'use strict';

const DAY = 86400000;
const squash = (t) => String(t ?? '').toLowerCase().replace(/\s+/g, ' ').trim();
const isDate = (t) => /^\d{4}-\d{2}-\d{2}$/.test(t) && !Number.isNaN(Date.parse(t)) && new Date(Date.parse(t)).toISOString().slice(0, 10) === t;

// Two working days after the call, used when no usable date was agreed.
function workingDaysAfter(date, n) {
  let t = Date.parse(date);
  while (n > 0) {
    t += DAY;
    if (![0, 6].includes(new Date(t).getUTCDay())) n -= 1;
  }
  return new Date(t).toISOString().slice(0, 10);
}

// True when the quote states this figure, written as 64000, 64,000 or 64k.
function states(quote, amount) {
  const found = squash(quote).replace(/(\d),(?=\d{3})/g, '$1').matchAll(/(\d+(?:\.\d+)?)(k\b)?/g);
  return [...found].some((m) => Number(m[1]) * (m[2] ? 1000 : 1) === amount);
}

module.exports = function run({ call, contact, deals, stages, openTasks, ai, settings }) {
  const notes = squash(call.notes);
  const said = (quote) => squash(quote).length >= 10 && notes.includes(squash(quote));
  const callDate = call.startedAt.slice(0, 10);
  const deal = deals.length === 1 ? deals[0] : null;
  const changes = [], held = [], rejected = [], properties = {}, heldProperties = {};

  if (ai.error || !String(ai.summary ?? '').trim()) {
    return { outcome: 'manual', route: 2, dealId: deal?.id ?? null, task: null, properties, heldProperties, changes, held, rejected,
      note: `Call of ${callDate} with ${contact.name}. No summary was produced.\n\nOriginal notes:\n${call.notes.slice(0, 2000)}` };
  }
  const change = (ok, field, value, text) => {
    (ok ? properties : heldProperties)[field] = value;
    (ok ? changes : held).push(text);
  };

  if (deal && ai.amount > 0 && ai.amount !== deal.amount) {
    if (said(ai.amountQuote) && states(ai.amountQuote, ai.amount)) change(deal.amount === null, 'amount', String(ai.amount), `amount ${deal.amount ?? 'empty'} → ${ai.amount}`);
    else rejected.push(`amount ${ai.amount}`);
  }
  if (deal && ai.closeDate && ai.closeDate !== deal.closeDate) {
    if (said(ai.closeDateQuote) && isDate(ai.closeDate) && ai.closeDate >= callDate) {
      const moved = deal.closeDate ? Math.abs(Date.parse(ai.closeDate) - Date.parse(deal.closeDate)) / DAY : 0;
      change(moved <= settings.maxCloseDateMoveDays, 'closedate', ai.closeDate, `close date ${deal.closeDate ?? 'empty'} → ${ai.closeDate}`);
    } else rejected.push(`close date ${ai.closeDate}`);
  }
  if (deal && ai.stage && ai.stage !== deal.stage) {
    const pipeline = stages.filter((s) => s.pipeline === deal.pipeline).sort((a, b) => a.order - b.order);
    const from = pipeline.findIndex((s) => s.id === deal.stage);
    const to = pipeline.findIndex((s) => s.id === ai.stage);
    if (said(ai.stageQuote) && to >= 0) {
      // Only one step forward into an open stage is safe. Skips, steps back and closing are decisions.
      change(from >= 0 && to === from + 1 && !pipeline[to].closed, 'dealstage', ai.stage, `stage ${from >= 0 ? pipeline[from].label : deal.stage} → ${pipeline[to].label}`);
    } else rejected.push(`stage ${ai.stage}`);
  }

  let task = null, duplicate = false;
  const step = String(ai.nextStep ?? '').trim();
  if (step) {
    if (!said(ai.nextStepQuote)) rejected.push('next step');
    else if (openTasks.some((t) => squash(t) === squash(step))) duplicate = true;
    else {
      const agreed = isDate(ai.dueDate) && ai.dueDate >= callDate;
      task = { subject: [...step].slice(0, 120).join(''), due: agreed ? ai.dueDate : workingDaysAfter(callDate, 2), agreed };
    }
  }
  const objections = (ai.objections ?? []).filter((o) => said(o.quote) && o.text.trim()).map((o) => o.text.trim());

  const lines = [`Call of ${callDate} with ${contact.name} (summary written by AI)`, ai.summary.trim()];
  if (task) lines.push('', `Next step: ${task.subject} (due ${task.due}${task.agreed ? '' : ', default date'})`);
  if (duplicate) lines.push('', `Next step already has an open task: ${step}`);
  if (objections.length) lines.push('', 'Objections:', ...objections.map((o) => `• ${o}`));
  if (deals.length > 1) lines.push('', `Not linked to a deal. Open deals: ${deals.map((d) => d.name).join(', ')}`);
  if (!deals.length) lines.push('', 'Not linked to a deal. This contact has no open deal.');
  if (rejected.length) lines.push('', `Not applied, because the notes do not support it: ${rejected.join('; ')}`);
  lines.push('', 'Original notes:', call.notes.slice(0, 2000));
  const outcome = deal ? 'deal' : 'contact';
  return { outcome, route: deal ? 0 : 1, dealId: deal?.id ?? null, task, properties, heldProperties, changes, held, rejected, note: lines.join('\n') };
};
