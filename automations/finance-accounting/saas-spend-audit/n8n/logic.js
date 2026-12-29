'use strict';

const dayNumber = (d) => Date.parse(`${d}T00:00:00Z`) / 86400000;
const addDays = (d, n) => new Date((dayNumber(d) + n) * 86400000).toISOString().slice(0, 10);
const norm = (s) => s.trim().toLowerCase();
const sum = (list, f) => list.reduce((total, x) => total + f(x), 0);
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const show = (n) => Math.round(n).toLocaleString('en-US');

// Which vendor is behind each merchant name? The Merchants tab wins. A guess from Claude counts only if it holds up.
function nameMerchants({ charges, merchants, guesses, subscriptions, today }) {
  const known = new Map(merchants.map((m) => [norm(m.merchant), m.vendor]));
  const vendors = new Map(subscriptions.map((s) => [norm(s.vendor), s.vendor]));
  const guess = new Map(guesses.map((g) => [norm(g.merchant), g]));
  const paid = [], learned = [], unclear = [];
  for (const merchant of [...new Set(charges.map((c) => c.merchant))].sort(order)) {
    const own = charges.filter((c) => c.merchant === merchant), g = guess.get(norm(merchant));
    let vendor = known.get(norm(merchant));
    if (vendor === undefined && g) {
      const listed = vendors.get(norm(g.vendor));
      if (g.kind === 'notSoftware') vendor = '-';
      else if (['known', 'new'].includes(g.kind) && listed) vendor = listed;
      if (vendor !== undefined) learned.push({ merchant, vendor, source: 'claude', addedOn: today });
      else if (g.kind === 'new' && g.vendor.trim()) vendor = g.vendor.trim();
    }
    if (vendor === undefined) unclear.push({ merchant, paid: Math.round(sum(own, (c) => c.amount)) });
    else if (vendor !== '-') paid.push(...own.map((c) => ({ ...c, vendor })));
  }
  return { paid, learned, unclear };
}

module.exports = function run(input) {
  const { today, currency, subscriptions, logins, people, earlier, claudeError, settings: cfg } = input;
  const { paid, learned, unclear } = nameMerchants(input);
  const active = subscriptions.filter((s) => s.status !== 'cancelled');
  const usersOf = (s) => new Set(logins.filter((l) => s.signIn && norm(l.app) === norm(s.signIn)).map((l) => norm(l.user))).size;
  const hasOwner = (s) => people.length === 0 || people.includes(norm(s.owner));
  const money = (n) => `${currency} ${show(n)}`;
  const all = [];
  const add = (kind, subject, owner, saving, text, detail = '') => all.push({ key: `${kind}:${subject}${detail}`, kind, subject, owner, saving: Math.round(saving), text });

  for (const s of active) {
    const owner = hasOwner(s) ? norm(s.owner) : '';
    const spent = sum(paid.filter((c) => c.vendor === s.vendor), (c) => c.amount);
    if (!owner) add('ownerless', s.vendor, '', 0, `${s.vendor} has no owner with an active account (${s.owner || 'empty'})`);
    if (logins.length && s.signIn && s.seats > 0) {
      const users = usersOf(s), unused = s.seats - users, saving = (s.yearlyCost * unused) / s.seats;
      if (users === 0 && saving >= cfg.minSaving) add('idle', s.vendor, owner, saving, `${s.vendor}: nobody signed in through Google in ${cfg.loginDays} days, ${s.seats} seats are paid`);
      else if (unused * 100 >= s.seats * cfg.unusedPct && saving >= cfg.minSaving) add('unused', s.vendor, owner, saving, `${s.vendor}: ${users} of ${s.seats} seats were used in ${cfg.loginDays} days`);
    }
    if (s.yearlyCost > 0 && spent * 100 > s.yearlyCost * (100 + cfg.overspendPct)) add('overspend', s.vendor, owner, spent - s.yearlyCost, `${s.vendor}: cards paid ${money(spent)} in 12 months, the contract says ${money(s.yearlyCost)}`);
    if (s.renewalDate && s.renewalDate >= today) {
      const last = addDays(s.renewalDate, -s.noticeDays), left = dayNumber(last) - dayNumber(today);
      if (left < 0) add('renewal', s.vendor, owner, 0, `${s.vendor} renews on ${s.renewalDate} for ${money(s.yearlyCost)}. Notice was due by ${last}`, `:${s.renewalDate}`);
      else if (left <= cfg.renewalDays) add('renewal', s.vendor, owner, 0, `${s.vendor} renews on ${s.renewalDate} for ${money(s.yearlyCost)}. Last day to give notice: ${last}`, `:${s.renewalDate}`);
    }
  }
  for (const s of subscriptions.filter((x) => x.status === 'cancelled' && x.cancelledOn)) {
    const after = paid.filter((c) => c.vendor === s.vendor && c.date > s.cancelledOn);
    if (after.length) add('zombie', s.vendor, '', sum(after, (c) => c.amount), `${s.vendor} was cancelled on ${s.cancelledOn} but charged ${after.length} time(s) since, ${money(sum(after, (c) => c.amount))} in total`);
  }
  const functions = [...new Set(active.map((s) => norm(s.function)).filter(Boolean))];
  for (const f of functions) {
    const same = active.filter((s) => norm(s.function) === f).sort((a, b) => usersOf(b) - usersOf(a) || b.yearlyCost - a.yearlyCost || order(a.vendor, b.vendor));
    const saving = sum(same.slice(1), (s) => s.yearlyCost);
    if (same.length > 1 && saving >= cfg.minSaving) add('duplicate', f, '', saving, `${same.length} tools for ${f}: ${same.map((s) => `${s.vendor} (${usersOf(s)} users, ${money(s.yearlyCost)})`).join(', ')}`);
  }
  const listed = new Set(subscriptions.map((s) => s.vendor));
  for (const vendor of [...new Set(paid.map((c) => c.vendor))].filter((v) => !listed.has(v))) {
    const own = paid.filter((c) => c.vendor === vendor), total = sum(own, (c) => c.amount);
    if (total >= cfg.minSaving) add('unlisted', vendor, '', 0, `${vendor} is not in the register. Cards paid ${money(total)} in 12 months, by ${[...new Set(own.map((c) => c.holder))].sort(order).join(', ')}`);
  }

  const recent = new Set(earlier.filter((e) => dayNumber(today) - dayNumber(e.reportedOn) < cfg.repeatDays).map((e) => e.key));
  const findings = all.filter((f) => !recent.has(f.key)).sort((a, b) => b.saving - a.saving || order(a.key, b.key));
  const proposals = findings.filter((f) => ['idle', 'unused', 'duplicate', 'zombie'].includes(f.kind));
  const problems = [];
  if (claudeError) problems.push(`Claude could not name the merchants: ${claudeError}`);
  if (!logins.length) problems.push('Google returned no sign-ins, so unused seats were not checked');
  if (!people.length) problems.push('Google returned no active people, so owners were not checked');
  if (!input.charges.length) problems.push('Ramp returned no software payments, so card spending was not checked');

  const line = (f) => `- ${f.text}${f.saving ? `. Worth ${money(f.saving)} a year` : ''}`;
  const emails = [...new Set(findings.map((f) => f.owner).filter(Boolean))].sort(order).map((to) => {
    const own = findings.filter((f) => f.owner === to);
    return { to, subject: `Your software subscriptions: ${own.length} point(s) to check`, body: `You are the owner of these subscriptions.\n\n${own.map(line).join('\n')}\n\nPlease reply with what should happen to each one. Nothing is cancelled automatically.` };
  });
  const parts = [`Software audit ${today}: ${findings.length} new finding(s), up to ${money(sum(proposals, (f) => f.saving))} a year to decide on`, ...findings.map(line)];
  if (unclear.length) parts.push(`Merchants nobody could name: ${unclear.map((u) => `${u.merchant} (${money(u.paid)})`).join(', ')}`);
  parts.push(...problems.map((p) => `Not complete: ${p}`));
  return {
    status: findings.length || unclear.length || problems.length ? 'report' : 'quiet', findings: findings.map((f) => ({ ...f, reportedOn: today })), proposals, emails, learned, unclear, problems,
    dueOn: addDays(today, 14), report: parts.join('\n'), askText: `Open a task for each of these?\n${proposals.map(line).join('\n')}\n\nSavings overlap when a tool appears twice.`,
    unclearText: unclear.map((u) => `- ${u.merchant}: ${money(u.paid)} in 12 months`).join('\n'),
  };
};
