'use strict';

const DAY = 864e5;
const dayOf = (d) => Date.parse(`${d.slice(0, 10)}T00:00:00Z`) / DAY;
const dateOf = (n) => new Date(n * DAY).toISOString().slice(0, 10);
const safe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const month = (d) => `${MONTHS[Number(d.slice(5, 7)) - 1]} ${d.slice(0, 4)}`;
const words = (s) => s.toLowerCase().split(/\s+/).filter(Boolean).join(' ');
const newest = (list) => [...list].sort((a, b) => (a.on < b.on ? 1 : a.on > b.on ? -1 : 0))[0];
const NAMES = { budget: 'budget', timing: 'timing', champion_left: 'champion left', no_decision: 'no decision', competitor: 'competitor', product_gap: 'missing feature', bad_fit: 'bad fit' };

// A quote counts only if it really is in the notes.
const quoted = (quote, notes) => words(quote).length >= 8 && words(notes).includes(words(quote));

// The notes and the CRM field must not contradict each other.
function lossReason({ read, field, notes }, rules) {
  const known = rules.reasonMap[field.toLowerCase()] ?? null;
  if (read?.error) return { ask: `the notes could not be read (${read.error})` };
  const told = read && NAMES[read.reason] && quoted(read.quote, notes) ? read.reason : null;
  if (told && known && told !== known) return { ask: `the CRM says ${NAMES[known]}, but the notes say "${read.quote}"` };
  if (!told && !known) return { ask: 'no usable reason in the CRM or the notes' };
  return { reason: told ?? known };
}

// The day the buyer named, if it is a real date within two years of the loss and the notes prove it.
function revisitDay({ read, notes, lostOn }) {
  if (!read || !/^\d{4}-\d{2}-\d{2}$/.test(read.revisitOn) || !quoted(read.revisitQuote, notes)) return null;
  const n = dayOf(read.revisitOn);
  if (Number.isNaN(n) || dateOf(n) !== read.revisitOn) return null;
  return n > dayOf(lostOn) && n <= dayOf(lostOn) + 730 ? n : null;
}

// What has changed since the loss? Gives {why, line} when it is time, otherwise {until}.
function moment(deal, reason, today, { releases, signals, rules }) {
  const lost = dayOf(deal.lostOn);
  const spoke = month(deal.lostOn);
  const since = (on) => dayOf(on) > lost && dayOf(on) <= today;
  const signal = newest(signals.filter((s) => s.companyId === deal.company?.id && since(s.on) && today - dayOf(s.on) <= rules.signalDays));
  const event = signal ? `${signal.event} on ${signal.on}` : null;

  if (reason === 'product_gap') {
    const gap = words(`${deal.read?.missingFeature ?? ''} ${deal.notes}`);
    const release = newest(releases.filter((r) => since(r.on) && r.keywords.some((k) => gap.includes(k))));
    return release ? { why: `${release.title} went live on ${release.on}`, line: `When we spoke in ${spoke}, something you needed was missing. It is available now: ${release.title}.\n${release.url}\n\nWould a short look be useful?` } : { until: null };
  }
  if (reason === 'timing') {
    const named = revisitDay(deal);
    const start = named === null ? lost + 180 : named - 30;
    if (today < start) return { until: dateOf(start) };
    return named === null ? { why: '180 days have passed since the loss', line: `The timing was not right when we spoke in ${spoke}. Has that changed?` }
      : { why: `the buyer named ${dateOf(named)}`, line: `When we spoke in ${spoke}, you suggested talking again around ${month(dateOf(named))}. Is that still a good time?` };
  }
  if (reason === 'budget') {
    const line = `Budget was the obstacle when we spoke in ${spoke}. If you are planning the next one, I can send figures to plan with. Would that help?`;
    if (event) return { why: event, line };
    // Open from 90 to 60 days before the budget year, but not within 90 days of the loss.
    const from = Math.max(today, lost + 90);
    const start = (y) => Date.UTC(y, rules.yearStartMonth - 1, 1) / DAY;
    let year = Number(dateOf(from).slice(0, 4));
    while (start(year) - 60 < from) year += 1;
    const open = Math.max(start(year) - 90, lost + 90);
    return today >= open ? { why: `the budget year starts on ${dateOf(start(year))}`, line } : { until: dateOf(open) };
  }
  if (reason === 'competitor') {
    const line = `You chose another product when we spoke in ${spoke}. If you are reviewing it before it renews, I am happy to show what has changed on our side. Would that help?`;
    const age = today - lost;
    if (event && age >= 180) return { why: event, line };
    if (age >= 245 && age <= 275) return { why: 'a one-year contract with the competitor would renew in 90 to 120 days', line };
    return { until: age < 245 ? dateOf(lost + 245) : null };
  }
  const line = reason === 'champion_left' ? `Your team and ours looked at this together in ${spoke}. Would it be useful to pick it up again?` : `It was not the right moment to decide when we spoke in ${spoke}. Would it help to look at it again?`;
  return event ? { why: event, line } : { until: null };
}

function judge(deal, today, { input, names, used, load }) {
  const { history, rules } = input;
  const { company } = deal;
  const skip = (why, reason) => ({ decision: 'skip', reason, why });
  const wait = (why, until, reason) => ({ decision: 'wait', reason, why, until });
  if (company?.customer) return skip('already a customer');
  if (company?.openDeals > 0) return skip('the company has an open deal');
  const past = history.filter((h) => h.dealId === deal.id || (company && h.companyId === company.id));
  const tries = past.filter((h) => h.outcome === 'sent to rep').length;
  if (tries >= rules.maxAttempts) return skip(`${tries} attempts made`);
  const rested = Math.max(0, ...past.filter((h) => rules.restDays[h.outcome]).map((h) => dayOf(h.on) + rules.restDays[h.outcome]));
  if (today < rested) return wait('resting after the last attempt', dateOf(rested));

  const { reason, ask } = lossReason(deal, rules);
  if (ask) {
    const asked = history.some((h) => h.dealId === deal.id && h.outcome === 'reason asked' && today - dayOf(h.on) < rules.reviewRepeatDays);
    return asked ? wait('the owner was asked for the reason') : { decision: 'review', why: ask };
  }
  if (reason === 'bad_fit') return skip('bad fit', reason);
  const contact = [...deal.contacts].filter((c) => c.email && !c.optedOut).sort((a, b) => { const [x, y] = [a.lastContactedOn ?? '', b.lastContactedOn ?? '']; return x < y ? 1 : x > y ? -1 : 0; })[0];
  if (!contact) return skip('no contact who accepts email', reason);
  const when = moment(deal, reason, today, input);
  if (!when.why) return wait(when.until ? 'too early' : 'nothing has changed yet', when.until, reason);
  if (contact.lastContactedOn && today - dayOf(contact.lastContactedOn) < rules.recentContactDays) return wait('contacted recently', dateOf(dayOf(contact.lastContactedOn) + rules.recentContactDays), reason);
  if (company && used.has(company.id)) return skip('a larger deal of the same company was chosen', reason);
  const owner = names.has(deal.ownerId) ? deal.ownerId : null;
  if ((load.get(owner) ?? 0) >= rules.perRep) return wait(`the owner already has ${rules.perRep} this week`, null, reason);
  return { decision: 'ready', reason, ...when, contact, owner };
}

module.exports = function run(input) {
  const { now, deals, owners, rules } = input;
  const today = dayOf(now);
  const state = { input, names: new Map(owners.map((o) => [o.id, o.name])), used: new Set(), load: new Map() };
  const { names, used, load } = state;
  const [ready, reviews] = [[], []];

  const decisions = [...deals].sort((a, b) => b.amount - a.amount || (a.id < b.id ? -1 : 1)).map((deal) => {
    const d = judge(deal, today, state);
    const base = { dealId: deal.id, companyId: deal.company?.id ?? '', name: deal.name, why: d.why };
    if (d.decision === 'review') reviews.push({ ...base, ownerId: names.has(deal.ownerId) ? deal.ownerId : null });
    if (d.decision === 'ready') {
      if (deal.company) used.add(deal.company.id);
      load.set(d.owner, (load.get(d.owner) ?? 0) + 1);
      ready.push({
        ...base, ownerId: d.owner, amount: deal.amount, lostOn: deal.lostOn, reason: d.reason, to: d.contact.email, dueAt: `${dateOf(today + 4)}T09:00:00.000Z`,
        taskBody: `Lost on ${deal.lostOn}: ${NAMES[d.reason]}. Now: ${d.why}.\n\nDraft for ${d.contact.email}. Edit it before you send it.\n\nHi ${d.contact.firstName || 'there'},\n\n${d.line}`,
      });
    }
    return { dealId: deal.id, decision: d.decision, reason: d.reason ?? null, why: d.why, until: d.until ?? null };
  });

  const who = (id) => (id === null ? 'no active owner' : safe(names.get(id)));
  const money = (n) => `${rules.currency} ${Math.round(n + Number.EPSILON)}`;
  const line = (r) => `• *${safe(r.name)}* (${money(r.amount)}, lost ${r.lostOn}, ${NAMES[r.reason]}): ${safe(r.why)}.`;
  const reps = [...new Set(ready.map((r) => r.ownerId))].sort((a, b) => (a === null) - (b === null) || (a < b ? -1 : 1));
  return {
    decisions, ready, reviews,
    approval: ready.length ? [`*Lost deals worth another try this week: ${ready.length}* (${money(ready.reduce((s, r) => s + r.amount, 0))})`, ...ready.map((r) => `${line(r)} Owner: ${who(r.ownerId)}. Write to ${safe(r.to)}.`), '', 'Give them to the reps as email tasks with a draft?'].join('\n') : '',
    repMessages: reps.map((id) => ({ ownerId: id, text: [`*${id === null ? 'Sales manager' : who(id)}*: win-back emails to edit and send`, ...ready.filter((r) => r.ownerId === id).map(line), 'The drafts are in your HubSpot tasks.'].join('\n') })),
    reviewText: reviews.length ? ['*Please correct the loss reason in HubSpot*', ...reviews.map((r) => `• *${safe(r.name)}* (${who(r.ownerId)}): ${safe(r.why)}`)].join('\n') : '',
  };
};
