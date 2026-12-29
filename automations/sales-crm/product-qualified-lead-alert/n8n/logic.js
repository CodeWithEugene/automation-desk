'use strict';

const HOUR = 3600000;
const DAY = 86400000;

// Every point is named, so a rep can see why an account was raised.
function score(u, company) {
  const parts = [];
  const add = (points, why) => parts.push({ points, why });
  if (u.active7 >= 8) add(35, `${u.active7} people active this week`);
  else if (u.active7 >= 3) add(25, `${u.active7} people active this week`);
  if (u.active7 >= u.prev7 * 1.5 && u.active7 - u.prev7 >= 2) add(15, `up from ${u.prev7} people the week before`);
  if (u.invites >= 2) add(15, `${u.invites} invitations sent`);
  if (u.integrations >= 1) add(15, 'connected an integration');
  if (u.limits >= 1) add(20, 'hit a plan limit');
  if (u.pricing >= 2) add(10, `${u.pricing} visits to pricing`);
  if (company && company.employees >= 20 && company.employees <= 2000) add(10, `${company.employees} employees`);
  return { score: parts.reduce((s, p) => s + p.points, 0), reasons: parts.map((p) => p.why) };
}

module.exports = function run({ now, truncated, usage, companies, deals, owners, ledger, tasks, settings }) {
  const age = (at) => Math.floor((Date.parse(now) - Date.parse(at)) / DAY);
  const empty = { tasks: [], dealNotes: [], unknown: [], escalations: [], deferred: [], rows: [] };
  const newest = usage.reduce((m, u) => Math.max(m, Date.parse(u.lastSeen)), 0);
  if (!usage.length || (Date.parse(now) - newest) / HOUR > settings.staleHours) {
    return { status: 'stale', ...empty, message: `No product usage newer than ${settings.staleHours} hours. Check event tracking before trusting a quiet day.` };
  }

  const active = owners.filter((o) => o.active);
  const person = (id) => active.find((o) => o.id === id);
  const load = new Map(settings.reps.map((id) => [id, ledger.filter((r) => r.action === 'task' && r.ownerId === id && age(r.at) < 30).length]));
  const given = new Map();
  const out = { ...empty, tasks: [], dealNotes: [], unknown: [], escalations: [], deferred: [], rows: [] };
  const rank = (c) => [c.stage === 'customer' ? 0 : 1, person(c.ownerId) ? 0 : 1, Number(c.id)];

  const scored = usage
    .filter((u) => !settings.excluded.includes(u.domain) && u.active7 >= settings.minActive)
    .map((u) => {
      const company = companies.filter((c) => c.domain === u.domain).sort((a, b) => { const [x, y] = [rank(a), rank(b)]; return x[0] - y[0] || x[1] - y[1] || x[2] - y[2]; })[0];
      return { u, company, ...score(u, company) };
    })
    .filter((a) => a.score >= settings.minScore)
    .sort((a, b) => b.score - a.score || (a.u.domain < b.u.domain ? -1 : 1));

  for (const { u, company, score: points, reasons } of scored) {
    const last = ledger.filter((r) => r.domain === u.domain && ['task', 'deal', 'unknown'].includes(r.action)).sort((a, b) => Date.parse(b.at) - Date.parse(a.at))[0];
    if (last && age(last.at) < settings.cooldownDays && points - last.score < settings.rescoreJump) continue;
    const customer = company?.stage === 'customer';
    if (customer && !(u.limits >= 1 || (u.active7 >= u.prev7 * 1.5 && u.active7 - u.prev7 >= 2))) continue;
    const why = `${reasons.join(', ')}. Last active user: ${u.lastUser}.`;
    const row = (action, ownerId) => ({ domain: u.domain, action, score: points, ownerId, taskId: null, at: now });
    if (!company) {
      out.unknown.push({ domain: u.domain, score: points, text: `Not in the CRM: ${u.domain}, score ${points}. ${why} Create the company if it fits.` });
      out.rows.push(row('unknown', null));
      continue;
    }
    const deal = deals.find((d) => d.companyId === company.id && d.open);
    if (deal && !customer) {
      const owner = person(deal.ownerId);
      out.dealNotes.push({ domain: u.domain, score: points, text: `${owner ? owner.name : 'No active owner'}: usage is up on your open deal ${deal.name}. ${company.name}, score ${points}. ${why}` });
      out.rows.push(row('deal', owner?.id ?? null));
      continue;
    }
    let owner = person(customer ? settings.successOwner : company.ownerId);
    if (!owner) {
      const pool = settings.reps.filter((id) => person(id) && (given.get(id) ?? 0) < settings.maxPerRep);
      owner = person(pool.sort((a, b) => load.get(a) + (given.get(a) ?? 0) - load.get(b) - (given.get(b) ?? 0))[0]);
    }
    if (!owner || (given.get(owner.id) ?? 0) >= settings.maxPerRep) { out.deferred.push(u.domain); continue; }
    given.set(owner.id, (given.get(owner.id) ?? 0) + 1);
    const hot = points >= settings.hotScore;
    out.tasks.push({
      domain: u.domain, companyId: company.id, kind: customer ? 'expansion' : 'new', ownerId: owner.id, ownerName: owner.name, score: points,
      priority: hot ? 'HIGH' : 'MEDIUM', dueAt: new Date(Date.parse(now) + (hot ? 0 : DAY)).toISOString(),
      subject: `${customer ? 'Expansion' : 'Product qualified'}: ${company.name} (score ${points})`, body: why,
    });
  }

  for (const r of ledger.filter((x) => x.action === 'task' && x.taskId)) {
    const task = tasks.find((t) => t.id === r.taskId);
    if (!task || task.status === 'COMPLETED' || age(r.at) < settings.escalateDays) continue;
    if (ledger.some((x) => x.action === 'escalated' && x.taskId === r.taskId)) continue;
    out.escalations.push({ domain: r.domain, taskId: r.taskId, ownerId: r.ownerId, score: r.score, text: `Still open after ${age(r.at)} days: the follow-up for ${r.domain} (score ${r.score}), owner ${person(r.ownerId)?.name ?? 'no longer active'}.` });
  }

  const notes = [];
  if (truncated) notes.push('The usage query hit its row limit, so quieter accounts were not scored.');
  if (out.deferred.length) notes.push(`Waiting for a free rep: ${out.deferred.join(', ')}.`);
  return {
    status: 'ok', ...out,
    message: [`Product qualified accounts: ${out.tasks.length} task(s), ${out.dealNotes.length} on open deals, ${out.unknown.length} not in the CRM, ${out.escalations.length} overdue.`, ...notes].join('\n'),
  };
};
