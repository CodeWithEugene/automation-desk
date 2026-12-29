'use strict';

const TABLE = { a: 'àáâãäåāăą', c: 'çćč', d: 'đď', e: 'èéêëēėęě', g: 'ğ', i: 'ìíîïīįı', l: 'ł', n: 'ñńň', o: 'òóôõöøōő', r: 'ř', s: 'šśş', t: 'ťţ', u: 'ùúûüūůűų', y: 'ýÿ', z: 'žźż' };
const slug = (v) => [...v.toLowerCase()].map((ch) => Object.keys(TABLE).find((k) => TABLE[k].includes(ch)) ?? ({ ß: 'ss', æ: 'ae', œ: 'oe' })[ch] ?? ch).join('').replace(/[ '’.]/g, '');

// Days from today to the start date, or null when it is not a real date.
function daysUntil(date, now) {
  const t = /^\d{4}-\d{2}-\d{2}$/.test(date) ? Date.parse(date) : NaN;
  if (Number.isNaN(t) || new Date(t).toISOString().slice(0, 10) !== date) return null;
  return Math.round((t - Date.parse(now.slice(0, 10))) / 86400000);
}

module.exports = function run({ now, joiners, roles, log, accounts, settings }) {
  const plans = [], waiting = [];
  let stillBlocked = 0;
  const taken = new Set([...accounts.map((a) => a.login), ...log.map((r) => r.login).filter(Boolean)]);
  const same = (a, b) => a.toLowerCase() === b.toLowerCase();

  for (const j of joiners) {
    const last = log.filter((r) => r.employeeId === j.employeeId).at(-1);
    const days = daysUntil(j.startDate, now);
    if (last?.status === 'activated' || (days !== null && days > settings.leadDays)) continue;
    const name = `${j.firstName} ${j.lastName}`.trim();
    const account = accounts.find((a) => same(a.employeeNumber, j.employeeId));
    const block = (reason) => {
      if (last?.status === 'blocked' && last.reason === reason) { stillBlocked += 1; return; }
      plans.push({ action: 'block', employeeId: j.employeeId, login: account?.login ?? '', reason, subject: `Joiner blocked: ${name || j.employeeId}`,
        text: `${name} (${j.employeeId}), starting ${j.startDate || 'unknown'}, cannot be provisioned: ${reason}. Fix the joiner record; the next run picks it up.` });
    };

    if (account) {
      if (['DEPROVISIONED', 'SUSPENDED'].includes(account.status)) block('an old account exists for this employee id, so a person must decide about the rehire');
      else if (account.status === 'STAGED' && days !== null && days <= 0) {
        plans.push({ action: 'activate', employeeId: j.employeeId, login: account.login, manager: j.managerEmail, url: `${settings.oktaUrl}/api/v1/users/${account.id}/lifecycle/activate?sendEmail=true`,
          subject: `${name} can sign in today`, text: `The account ${account.login} for ${name} is now active. The activation email went to their personal address.` });
      } else if (account.status === 'STAGED') waiting.push(`${account.login} activates on ${j.startDate}`);
      continue;
    }
    if (last?.status === 'declined') { waiting.push(`${name}: privileged access was declined`); continue; }

    const missing = [['firstName', j.firstName], ['lastName', j.lastName], ['personalEmail', /^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(j.personalEmail)], ['department', j.department], ['title', j.title], ['managerEmail', j.managerEmail]].filter(([, v]) => !v).map(([k]) => k);
    if (missing.length) { block(`missing or invalid ${missing.join(', ')}`); continue; }
    if (days === null) { block('the start date is not a date (use YYYY-MM-DD)'); continue; }
    if (days < -14) { block('the start date passed more than 14 days ago'); continue; }
    if (same(j.type, 'contractor') && daysUntil(j.endDate, now) === null) { block('a contractor needs an end date'); continue; }
    const inDept = roles.filter((r) => same(r.department, j.department));
    const role = inDept.find((r) => same(r.title, j.title)) ?? inDept.find((r) => r.title === '*');
    if (!role) { block(`no role matrix row for ${j.department} / ${j.title}`); continue; }
    if (!accounts.some((a) => same(a.login, j.managerEmail) && a.status === 'ACTIVE')) { block('the manager has no active account'); continue; }
    const parts = [slug(j.firstName), slug(j.lastName)];
    if (!parts.every((p) => /^[a-z0-9-]+$/.test(p))) { block('the name cannot be turned into a login automatically'); continue; }
    const base = parts.join('.');
    let login = `${base}@${settings.domain}`;
    for (let n = 2; taken.has(login); n += 1) login = `${base}${n}@${settings.domain}`;
    taken.add(login);

    const live = days <= 0;
    const groups = role.groups.split(';').map((g) => g.trim()).filter(Boolean);
    const profile = { firstName: j.firstName, lastName: j.lastName, login, email: login, secondEmail: j.personalEmail, employeeNumber: j.employeeId, department: j.department, title: j.title, manager: j.managerEmail };
    plans.push({ action: role.privileged ? 'approve' : 'create', employeeId: j.employeeId, login, manager: j.managerEmail, status: live ? 'activated' : 'staged',
      url: `${settings.oktaUrl}/api/v1/users?activate=${live}`, body: { profile, groupIds: groups },
      question: role.privileged ? `${name} starts ${j.startDate} as ${j.title} (${j.department}), a privileged role with ${groups.length} group(s). Create ${login}?` : '',
      subject: `Account for ${name}`, text: `${login} was created for ${name} with ${groups.length} group(s). ${live ? 'It is active now.' : `It stays inactive until ${j.startDate}.`}` });
  }
  const count = (a) => plans.filter((p) => p.action === a).length;
  const lines = plans.length || waiting.length || stillBlocked
    ? [`Joiners: ${count('create')} to create, ${count('approve')} awaiting approval, ${count('activate')} to activate, ${count('block')} newly blocked, ${stillBlocked} still blocked.`, ...waiting.map((w) => `- ${w}`)] : [];
  return { plans, summary: lines.join('\n') };
};
