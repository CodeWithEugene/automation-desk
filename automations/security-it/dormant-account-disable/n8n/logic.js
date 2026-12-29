'use strict';

const lower = (s) => String(s ?? '').toLowerCase();
const DAY = 86400000;
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const days = (from, to) => Math.floor((Date.parse(to) - Date.parse(from)) / DAY);
const date = (t) => new Date(t).toISOString().slice(0, 10);

// A successful sign-in if Graph has one, else any recorded attempt, else the day the account was made.
function lastSeen(u) {
  const attempts = [u.lastNonInteractive, u.lastInteractive].filter(Boolean).sort();
  return u.lastSuccess || attempts.at(-1) || u.created;
}

module.exports = function run(data) {
  const { now, users, exemptIds, privilegedIds, exemptions, log, settings } = data;
  const out = { stop: '', warn: [], disable: [], records: [], report: '', approvalText: '', summary: '' };
  const enabled = users.filter((u) => u.enabled);
  const settled = enabled.filter((u) => days(u.created, now) >= settings.newAccountDays);
  const covered = settled.filter((u) => u.lastSuccess || u.lastInteractive || u.lastNonInteractive).length;
  // Missing sign-in data looks exactly like everybody being dormant.
  if (!settled.length || covered * 100 < settled.length * settings.minSignInCoverage) {
    const stop = `Sign-in data covers ${covered} of ${settled.length} accounts, under ${settings.minSignInCoverage}%. Nothing was changed. Check the licence and the AuditLog.Read.All permission.`;
    return { ...out, stop, summary: stop };
  }

  const latest = new Map();
  for (const entry of [...log].sort((a, b) => order(a.at, b.at))) latest.set(entry.userId, entry);
  const notes = [];
  const record = (u, stage) => out.records.push({ userId: u.id, userPrincipalName: u.upn, stage, at: now });
  for (const u of [...users].sort((a, b) => order(a.upn, b.upn))) {
    const last = latest.get(u.id);
    const stage = last?.stage;
    if (!u.enabled) {
      if (stage === 'disabled' && days(last.at, now) >= settings.deleteReviewDays) {
        record(u, 'flagged');
        notes.push(`Review for deletion: ${u.upn}, disabled ${days(last.at, now)} days ago.`);
      }
      continue;
    }
    if (stage === 'disabled' || stage === 'flagged') {
      record(u, 'restored');
      notes.push(`Re-enabled by someone: ${u.upn}. Left alone for ${settings.restoreGraceDays} days.`);
      continue;
    }
    if (stage === 'restored' && days(last.at, now) < settings.restoreGraceDays) continue;
    const exempt = exemptIds.includes(u.id)
      || exemptions.some((e) => lower(e.userPrincipalName) === lower(u.upn) && e.until >= date(now))
      || settings.servicePrefixes.some((p) => lower(u.upn).startsWith(p));
    if (exempt) continue;
    const idle = days(lastSeen(u), now);
    const limit = u.guest ? settings.guestDays : settings.memberDays;
    if (idle < limit) {
      if (stage === 'warned') record(u, 'active');
      continue;
    }
    if (privilegedIds.includes(u.id)) notes.push(`Privileged and idle ${idle} days, not touched: ${u.upn}.`);
    else if (u.synced) notes.push(`Idle ${idle} days but synced from on-premises, disable it there: ${u.upn}.`);
    else if (stage !== 'warned') {
      const disableOn = date(Date.parse(now) + settings.graceDays * DAY);
      out.warn.push({ id: u.id, userPrincipalName: u.upn, mail: u.mail || u.upn, idle,
        text: `The account ${u.upn} has not been used for ${idle} days. Sign in before ${disableOn} to keep it. After that it is disabled, not deleted, and IT can turn it back on.` });
    } else if (days(last.at, now) >= settings.graceDays) out.disable.push({ id: u.id, userPrincipalName: u.upn, idle });
  }

  // A large batch is more likely a data fault than a sudden wave of dormancy.
  const count = out.disable.length;
  if (count > settings.maxDisableFloor && count * 100 > enabled.length * settings.maxDisablePct) {
    notes.push(`Held: ${count} of ${enabled.length} enabled accounts would be disabled, over ${settings.maxDisablePct}%. None were. Check the data, then raise the limit for one run if it is right.`);
    out.disable = [];
  }
  if (out.disable.length) {
    out.approvalText = [`Disable ${out.disable.length} account(s) warned at least ${settings.graceDays} days ago and still unused?`, ...out.disable.map((d) => `- ${d.userPrincipalName} (idle ${d.idle} days)`)].join('\n');
  }
  out.report = notes.join('\n');
  out.summary = `${enabled.length} enabled account(s): ${out.warn.length} to warn, ${out.disable.length} to disable, ${notes.length} note(s).`;
  return out;
};
