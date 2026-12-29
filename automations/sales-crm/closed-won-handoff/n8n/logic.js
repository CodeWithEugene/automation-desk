'use strict';

const dayOf = (d) => Date.parse(`${d.slice(0, 10)}T00:00:00Z`) / 864e5;
const dateOf = (n) => new Date(n * 864e5).toISOString().slice(0, 10);
const weekday = (n) => (n + 4) % 7; // 0 is Sunday
const safe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const words = (s) => s.toLowerCase().split(/\s+/).filter(Boolean).join(' ');
const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

const addWorkdays = (n, days) => { let d = n; for (let left = days; left > 0;) { d += 1; if (weekday(d) !== 0 && weekday(d) !== 6) left -= 1; } return d; };
const beforeWeekend = (n) => (weekday(n) === 6 ? n - 1 : weekday(n) === 0 ? n - 2 : n);

// The person with the largest free share who covers the country.
function chooseManager(team, load, country) {
  const free = team.filter((p) => p.role === 'csm' && (p.regions.includes('*') || p.regions.includes(country.toLowerCase())))
    .map((p) => ({ ...p, open: load.find((l) => l.email === p.email)?.open ?? 0 })).filter((p) => p.open < p.maxOpen);
  return free.sort((a, b) => a.open / a.maxOpen - b.open / b.maxOpen || a.open - b.open || byText(a.name, b.name))[0] ?? null;
}

module.exports = function run(input) {
  const { now, deal, company, contacts, lines, rep, notes, read, plan, team, load, rules } = input;
  const today = dayOf(now);
  const money = (n) => `${deal.currency} ${Math.round(n)}`;

  // Claude's findings count only if the quote is really in a note.
  const found = read && !read.error ? read : { promises: [], concerns: [], goal: { text: '', quote: '' } };
  const proven = (x) => words(x.quote).length >= 8 && notes.some((n) => words(n.text).includes(words(x.quote)));
  const promises = found.promises.filter(proven);
  const unproven = found.promises.filter((p) => !proven(p));
  const concerns = found.concerns.filter(proven);
  const goal = deal.goal || (found.goal.text && proven(found.goal) ? found.goal.text : '');

  const missing = [];
  const withRole = (role) => contacts.find((c) => c.roles.includes(role) && c.email);
  const [sponsor, technical] = [withRole(rules.sponsorLabel), withRole(rules.technicalLabel)];
  if (!deal.won) missing.push('the deal is not in a won stage any more');
  if (!company) missing.push('a company on the deal');
  if (!sponsor) missing.push(`a contact with an email and the label "${rules.sponsorLabel}"`);
  if (!technical) missing.push(`a contact with an email and the label "${rules.technicalLabel}"`);
  if (!deal.goLive) missing.push('the go-live date');
  else if (dayOf(deal.goLive) <= today) missing.push(`a go-live date in the future, not ${deal.goLive}`);
  if (!goal) missing.push('the goal of the customer, in the deal or in a note');
  const sum = lines.reduce((n, l) => n + l.amount, 0);
  if (!lines.length) missing.push('the products');
  else if (Math.abs(sum - deal.amount) > deal.amount * 0.01) missing.push(`products that add up to the deal amount: they give ${money(sum)}, the deal says ${money(deal.amount)}`);

  const mention = rep?.slackId ? `<@${rep.slackId}>` : safe(rep?.name ?? 'No active owner');
  const empty = { tasks: [], channelName: '', invite: '', project: null, brief: '', introduction: '', csmEmail: null, question: '' };
  if (missing.length) {
    const overdue = today - dayOf(deal.closedOn) >= rules.overdueDays;
    return { ready: false, missing, overdue, ...empty, message: [`${mention} *${safe(deal.name)}* is won, but onboarding cannot start. Please add in HubSpot:`, ...missing.map((m) => `• ${safe(m)}`)].join('\n'),
      escalation: overdue ? `*${safe(deal.name)}* (${money(deal.amount)}) was won on ${deal.closedOn}, and the handoff is still not complete. Owner: ${mention}. Missing: ${safe(missing.join('; '))}.` : '', taskBody: `Onboarding waits for: ${missing.join('; ')}.` };
  }

  const kickoff = addWorkdays(today, deal.amount >= rules.highTouchAmount ? rules.kickoffDays.high : rules.kickoffDays.normal);
  const goLive = dayOf(deal.goLive);
  const warnings = [];
  const mine = plan.filter((s) => s.sku === '*' || lines.some((l) => l.sku === s.sku));
  for (const l of lines.filter((x) => !plan.some((s) => s.sku === x.sku))) warnings.push(`There is no onboarding plan for ${l.name}.`);
  const slowest = mine.reduce((a, b) => (a && a.days >= b.days ? a : b), null);
  if (slowest && kickoff + slowest.days > goLive) warnings.push(`Go-live is ${kickoff + slowest.days - goLive} days too soon: ${slowest.product} usually takes ${slowest.days} days, so ${dateOf(kickoff + slowest.days)} is realistic.`);
  if (read?.error) warnings.push(`The notes could not be read (${read.error}), so promises were not checked.`);
  const csm = chooseManager(team, load, company.country);
  if (!csm) warnings.push('Nobody in customer success has room for this region, so the tasks have no owner.');

  const people = { csm: csm?.email ?? null, rep: rep?.email ?? null };
  const steps = mine.map((s) => {
    const due = s.anchor === 'start' ? Math.min(kickoff + s.offset, goLive) : Math.max(goLive + s.offset, kickoff);
    return { name: s.task, dueOn: dateOf(Math.max(beforeWeekend(due), kickoff)), assignee: people[s.role] ?? null, notes: `Role: ${s.role}` };
  });
  // A promise without an owner and a date is forgotten, so each one becomes a task.
  const kept = promises.map((p) => ({ name: `Keep the promise: ${p.text}`, dueOn: dateOf(Math.max(beforeWeekend(goLive), kickoff)), assignee: people.csm, notes: `From the sales notes: "${p.quote}"` }));
  const tasks = [...steps, ...kept].filter((t, i, all) => all.findIndex((x) => x.name === t.name) === i).sort((a, b) => byText(a.dueOn, b.dueOn) || byText(a.name, b.name));

  const list = (title, rows) => (rows.length ? ['', title, ...rows.map((r) => `• ${r}`)] : []);
  const brief = [
    `${deal.name}: ${company.name}, ${company.country}`, `${money(deal.amount)}, won on ${deal.closedOn} by ${rep?.name ?? 'nobody who is active'}`,
    `Goal: ${goal}`, `Kickoff by ${dateOf(kickoff)}, go-live on ${deal.goLive}`, `Customer success: ${csm?.name ?? 'not assigned'}`,
    ...list('People', [`${sponsor.name}, ${sponsor.email} (${rules.sponsorLabel})`, `${technical.name}, ${technical.email} (${rules.technicalLabel})`]),
    ...list('Products', lines.map((l) => `${l.quantity} x ${l.name}`)), ...list('Promises outside the order', promises.map((p) => p.text)),
    ...list('Concerns', concerns.map((c) => c.text)), ...list('Attention', warnings)].join('\n');
  const first = (c) => c.name.split(' ')[0];
  const slug = company.name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+/, '').slice(0, 50).replace(/-+$/, '');
  return {
    ready: true, missing: [], overdue: false, message: '', escalation: '', taskBody: '', tasks, csmEmail: people.csm, brief,
    channelName: ['onb', slug, deal.id].filter(Boolean).join('-'), invite: [...new Set([rep?.slackId, csm?.slackId].filter(Boolean))].join(','),
    project: { name: `Onboarding ${company.name}`, startOn: dateOf(kickoff), dueOn: deal.goLive },
    introduction: [`To: ${[...new Set([sponsor.email, technical.email])].join(', ')}`, '', `Hi ${[...new Set([first(sponsor), first(technical)])].join(' and ')},`, '',
      `Thank you for choosing us. ${csm ? `${csm.name} (${csm.email}) will lead your onboarding` : 'Our customer success team will lead your onboarding'}. Our goal is: ${goal}.`,
      `We would like to hold the kickoff call by ${dateOf(kickoff)}. Which time suits you?`].join('\n'),
    question: [`${mention} *${safe(deal.name)}* is ready for onboarding. Please check what the team will be told:`, `Goal: ${safe(goal)}`, `Go-live: ${deal.goLive}`,
      ...(promises.length ? ['Promises outside the order:', ...promises.map((p) => `• ${safe(p.text)} ("${safe(p.quote)}")`)] : ['No promises outside the order were found in the notes.']),
      ...(unproven.length ? [`Left out, because the notes do not prove it: ${safe(unproven.map((p) => p.text).join('; '))}.`] : []), ...warnings.map((w) => `:warning: ${safe(w)}`),
      '', 'Is this complete and correct? If not, add a note in HubSpot and choose No.'].join('\n'),
  };
};
