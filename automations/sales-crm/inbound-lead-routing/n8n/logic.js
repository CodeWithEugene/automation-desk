'use strict';

const HOUR = 3600000;
const DAY = 24 * HOUR;
const ms = (iso) => Date.parse(iso);
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

// Counts response minutes only while the office is open, Monday to Friday, in a fixed offset from UTC.
function dueAt(now, minutes, { utcOffsetMinutes, openHour, closeHour }) {
  const opening = (t) => {
    for (;;) {
      const day = Math.floor(t / DAY);
      const weekday = (day + 4) % 7; // 1970-01-01 was a Thursday, and 0 is Sunday
      if (weekday !== 0 && weekday !== 6 && t < day * DAY + closeHour * HOUR) return Math.max(t, day * DAY + openHour * HOUR);
      t = (day + 1) * DAY;
    }
  };
  let t = opening(ms(now) + utcOffsetMinutes * 60000);
  let left = minutes * 60000;
  for (;;) {
    const close = Math.floor(t / DAY) * DAY + closeHour * HOUR;
    if (t + left <= close) return new Date(t + left - utcOffsetMinutes * 60000).toISOString();
    left -= close - t;
    t = opening(close);
  }
}

module.exports = function run({ now, lead, contact, company, reps, activeOwnerIds, assignments, settings }) {
  const age = (a) => ms(now) - ms(a.assignedAt);
  const free = (r) => r.active && !r.away;
  const byId = (id) => reps.find((r) => r.ownerId === id);
  const known = lead.freeMail ? null : company; // gmail.com is not an employer
  const employees = lead.employees ?? known?.employees ?? null;
  const segment = employees !== null && employees >= settings.enterpriseEmployees ? 'enterprise' : 'smb';

  // Least loaded first. Equal load goes to whoever has waited longest.
  const load = (r) => assignments.filter((a) => a.ownerId === r.ownerId && age(a) >= 0 && age(a) <= settings.windowDays * DAY).length;
  const last = (r) => Math.max(0, ...assignments.filter((a) => a.ownerId === r.ownerId).map((a) => ms(a.assignedAt)));
  const suited = reps.filter((r) => r.active && r.weight > 0 && ['all', segment].includes(r.segment) && (r.countries.includes('*') || r.countries.includes(lead.country)));
  const pool = suited.filter((r) => !r.away && load(r) < r.maxLeads)
    .sort((a, b) => (load(a) + 1) / a.weight - (load(b) + 1) / b.weight || last(a) - last(b) || (a.ownerId < b.ownerId ? -1 : 1));

  // A moved lead has two rows with the same time, and the later row names who has it now.
  const repeat = assignments.filter((a) => a.email === lead.email && age(a) >= 0 && age(a) <= settings.repeatHours * HOUR && byId(a.ownerId) && free(byId(a.ownerId)))
    .reverse().sort((a, b) => ms(b.assignedAt) - ms(a.assignedAt))[0];
  const ownerId = contact?.ownerId ?? known?.ownerId ?? null;
  const owned = contact?.ownerId ? 'contact' : 'company';
  const owner = ownerId ? byId(ownerId) : undefined;

  let route = 'assign', keepOwner = false, recordOwner = null, worker = null, reason;
  const nobody = `no free ${segment} rep for ${lead.country || 'an unknown country'} (${suited.filter((r) => r.away).length} away, ${suited.filter((r) => !r.away && load(r) >= r.maxLeads).length} at their limit)`;
  if (repeat) {
    [route, worker, recordOwner, reason] = ['repeat', byId(repeat.ownerId), repeat.ownerId, 'the same person wrote again'];
  } else if (owner?.active) {
    [keepOwner, recordOwner] = [true, ownerId];
    const cover = pool.find((r) => r.ownerId !== ownerId) ?? null;
    if (!owner.away) [worker, reason] = [owner, `${owner.name} already owns this ${owned}`];
    else if (cover) [worker, reason] = [cover, `${owner.name} owns this ${owned} but is away, so ${cover.name} covers and ${owner.name} stays the owner`];
    else [route, reason] = ['manager', `${owner.name} owns this ${owned} but is away, and there is ${nobody}`];
  } else if (ownerId && activeOwnerIds.includes(ownerId)) {
    [route, keepOwner, recordOwner, reason] = ['manager', true, ownerId, `HubSpot owner ${ownerId} has this ${owned} but is not on the Reps tab`];
  } else {
    const left = ownerId ? 'the previous owner has left, and ' : '';
    if (pool.length) {
      worker = pool[0];
      [recordOwner, reason] = [worker.ownerId, `${left}${worker.name} is the least loaded ${segment} rep for ${lead.country || 'any country'} (${load(worker)} of ${worker.maxLeads} leads in ${settings.windowDays} days)`];
    } else [route, reason] = ['manager', `${left}there is ${nobody}`];
  }

  const backup = route === 'assign' ? pool.find((r) => r !== worker && r.ownerId !== recordOwner) ?? null : null;
  const hot = settings.hotInterests.includes(lead.interest);
  const due = dueAt(now, hot ? settings.hotMinutes : settings.normalMinutes, settings);
  const name = [lead.firstName, lead.lastName].filter(Boolean).join(' ') || lead.email;
  const customer = [contact?.stage, known?.stage].includes('customer');
  const facts = [lead.email, lead.country || 'country unknown', employees === null ? 'size unknown' : `${employees} employees`, ...(customer ? ['existing customer'] : [])];
  const about = [`${slackSafe(name)}${lead.company ? ` at ${slackSafe(lead.company)}` : ''} (${slackSafe(facts.join(', '))})`, ...(lead.message ? [`> ${slackSafe([...lead.message.replace(/\s+/g, ' ').trim()].slice(0, 300).join(''))}`] : [])].join('\n');
  const until = `${due.slice(0, 16).replace('T', ' ')} UTC`;
  const at = (r) => `<@${r.slackId}>`;
  return {
    route, segment, reason, ownerId: recordOwner, workerId: worker?.ownerId ?? null, backupId: backup?.ownerId ?? null, keepOwner,
    contactId: contact?.id ?? repeat?.contactId ?? null, companyId: known?.id ?? null, dueAt: due, priority: hot ? 'HIGH' : 'MEDIUM',
    taskSubject: `Contact ${name}${lead.company ? ` (${lead.company})` : ''} about ${lead.interest}`,
    message: route === 'repeat' ? `${at(worker)} your lead wrote again: ${about}`
      : route === 'manager' ? `:raising_hand: This ${lead.interest} request has no rep: ${about}\nWhy: ${slackSafe(reason)}`
      : `${at(worker)} new ${lead.interest} request: ${about}\nWhy you: ${slackSafe(reason)}\nPlease make contact before ${until}`,
    lateMessage: worker ? `${slackSafe(worker.name)} has not finished the first contact that was due ${until}: ${about}` : null,
    backupMessage: backup ? `${at(backup)} please take over this ${lead.interest} request from ${slackSafe(worker.name)}: ${about}` : null,
    backupName: backup?.name ?? null,
  };
};
