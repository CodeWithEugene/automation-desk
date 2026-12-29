'use strict';

const DAY = 86400000;
const RANK = { ok: 0, watch: 1, warning: 2, critical: 3 };
const ICON = { ok: ':white_check_mark:', watch: ':eyes:', warning: ':warning:', critical: ':red_circle:' };
const days = (from, to) => (Date.parse(to) - Date.parse(from)) / DAY;
const covers = (names, host) => names.some((n) => n === host || (n.startsWith('*.') && host.slice(host.indexOf('.') + 1) === n.slice(2)));

// Limits follow the certificate's lifetime. A fixed 30 days is far too late for a yearly purchase and constant noise on a 47-day certificate.
function limits(life, manual) {
  if (life === null) return [30, 7];
  return manual ? [Math.min(45, life / 3), Math.min(14, life / 6)] : [Math.min(30, life / 4), Math.min(10, life / 10)];
}

const ADVICE = {
  unreachable: () => 'No probe could read a certificate. Check the endpoint, or remove it from the list if it is retired.',
  'wrong name': (f) => `The certificate served in ${f.where} is for ${f.names}. Browsers reject it. Install the right certificate.`,
  chain: (f) => `The certificate itself is valid until ${f.leafExpires}, but an intermediate in the chain ends first. Install the current chain from the issuer.`,
  'not deployed': (f) => `A new certificate was issued on ${f.issued} but the old one is still served. Reload or restart the server and check its deploy hook.`,
  'manual renewal': () => 'This certificate is renewed by hand. Order the new one now.',
  'renewal failed': () => 'Automatic renewal should have happened by now and no new certificate is in the public logs. Read the ACME client log.',
  'renewal unconfirmed': () => 'The public logs could not be used, so it is unknown whether a new certificate exists. Check the renewal by hand.',
  split: (f) => `Probes see different certificates (${f.where}). At least one server still has an old one.`,
};

function inspect(e, { now, probes, logs, settings }) {
  const served = probes.filter((p) => p.endpoint === e.id && p.up && p.expires);
  if (!served.length) return { stage: 'warning', cause: 'unreachable', daysLeft: null, expires: null };
  const worst = served.reduce((a, b) => (b.expires < a.expires ? b : a));
  const log = logs.find((l) => l.domain === e.domain && l.ok);
  const issued = (log?.certs ?? []).filter((c) => covers(c.names, e.host));
  const leaf = issued.find((c) => c.serial === worst.serial);
  const left = days(now, worst.expires);
  const [warn, critical] = limits(leaf ? days(leaf.notBefore, leaf.notAfter) : null, e.renewal === 'manual');
  const settled = (c) => days(c.notBefore, now) * 24 >= settings.deployHours;
  // A renewal repeats a name of the old certificate. A wildcard bought for another service only happens to match.
  const newer = issued.filter((c) => settled(c) && c.names.some((n) => worst.names.includes(n)) && c.notAfter > (leaf?.notAfter ?? worst.expires) && days(worst.expires, c.notAfter) > 1).sort((a, b) => (a.notBefore > b.notBefore ? -1 : 1))[0];
  const base = { daysLeft: Math.floor(left), expires: worst.expires.slice(0, 10) };

  const wrong = served.find((p) => p.names.length && !covers(p.names, e.host));
  if (wrong && left > 0) return { ...base, stage: 'critical', cause: 'wrong name', where: wrong.region, names: wrong.names.slice(0, 3).join(', ') };
  if (left < warn) {
    const stage = left < critical ? 'critical' : 'warning';
    if (leaf && days(worst.expires, leaf.notAfter) > 1) return { ...base, stage, cause: 'chain', leafExpires: leaf.notAfter.slice(0, 10) };
    if (newer) return { ...base, stage, cause: 'not deployed', issued: newer.notBefore.slice(0, 10) };
    return { ...base, stage, cause: e.renewal === 'manual' ? 'manual renewal' : log ? 'renewal failed' : 'renewal unconfirmed' };
  }
  const serials = [...new Set(served.map((p) => p.serial))];
  // Two certificates side by side are normal while a new one is being rolled out.
  const rolling = issued.some((c) => serials.includes(c.serial) && !settled(c));
  if (serials.length > 1 && !rolling) return { ...base, stage: 'warning', cause: 'split', where: served.map((p) => `${p.region}: ${p.expires.slice(0, 10)}`).join(', ') };
  if (newer) return { ...base, stage: 'watch', cause: 'not deployed', issued: newer.notBefore.slice(0, 10) };
  return { ...base, stage: 'ok', cause: '' };
}

const when = (f) => (f.daysLeft === null ? 'could not be checked' : f.daysLeft < 0 ? `expired on ${f.expires}` : `expires in ${f.daysLeft} day${f.daysLeft === 1 ? '' : 's'} (${f.expires})`);

module.exports = function run(input) {
  const { now, endpoints, problems, probes, logs, history, settings } = input;
  const out = { status: 'quiet', message: '', pages: [], tickets: [], comments: [], posts: [], emails: [], rows: [], counts: { ok: 0, watch: 0, warning: 0, critical: 0 } };
  // Without any probe data every endpoint would look unreachable. That is one monitoring fault, not many certificate faults.
  if (!endpoints.length || !probes.some((p) => p.up)) {
    return { ...out, status: 'blocked', message: endpoints.length ? 'Prometheus returned no successful TLS probe, so no certificate was checked.' : 'The endpoint list is empty, so no certificate was checked.' };
  }
  const today = now.slice(0, 10);
  const lines = [];
  const say = (channel, rank, daysLeft, text) => lines.push({ channel, rank, daysLeft: daysLeft ?? 0, text });

  for (const e of endpoints) {
    const f = inspect(e, input);
    const last = history.filter((h) => h.key === e.id).at(-1) ?? { stage: 'ok', cause: '', ticket: '', since: today, notifiedOn: '' };
    // Losing sight of a critical certificate is not an improvement.
    if (f.cause === 'unreachable' && last.stage === 'critical') f.stage = 'critical';
    out.counts[f.stage] += 1;
    const [rank, before] = [RANK[f.stage], RANK[last.stage]];
    const age = last.notifiedOn ? days(last.notifiedOn, today) : 0;
    const due = rank === before && ((f.stage === 'critical' && age >= 1) || (f.stage === 'warning' && age >= settings.remindDays));
    if (rank === before && f.cause === last.cause && !due) continue;

    const since = before ? last.since : today;
    const what = f.stage === 'ok' ? `is fine again, ${when(f)}` : when(f);
    const advice = f.stage === 'ok' ? '' : ` ${ADVICE[f.cause](f)}`;
    const text = `${ICON[f.stage]} *${e.id}* ${what}.${advice}`;
    say(e.channel || settings.platformChannel, rank, f.daysLeft, `${text} Owner: ${e.owner}.`);
    if (due) say(settings.escalationChannel, rank, f.daysLeft, `${text} Open since ${since}. Owner: ${e.owner}.`);
    if (f.stage === 'critical' && before < 3) out.pages.push({ event_action: 'trigger', dedup_key: `tls-${e.id}`, payload: { summary: `TLS certificate ${e.id} ${when(f)}`, source: e.id, severity: 'critical', component: e.owner, class: f.cause, custom_details: { advice: advice.trim() } } });
    if (f.stage !== 'critical' && before === 3) out.pages.push({ event_action: 'resolve', dedup_key: `tls-${e.id}` });
    const newTicket = rank >= 2 && !last.ticket;
    if (newTicket) out.tickets.push({ key: e.id, summary: `TLS certificate ${e.id} ${when(f)}`, description: `${advice.trim()}\nOwner: ${e.owner}` });
    else if (last.ticket) out.comments.push({ ticket: last.ticket, text: `${e.id} ${what}.${advice}` });
    if (e.renewal === 'manual' && e.ownerEmail && rank > before && rank >= 2) out.emails.push({ to: e.ownerEmail, subject: `Renew the TLS certificate for ${e.host}`, text: `${e.id} ${when(f)}.${advice}\n\nA ticket tracks this until the new certificate is served.` });
    out.rows.push({ key: e.id, stage: f.stage, cause: f.cause, ticket: f.stage === 'ok' ? '' : last.ticket, since, notifiedOn: today, newTicket });
  }

  // Names with a valid certificate that nobody listed. Each one is reported once.
  const known = new Set([...endpoints.map((e) => e.host), ...history.map((h) => h.key.replace(/^name:/, ''))]);
  const found = [...new Set(logs.filter((l) => l.ok).flatMap((l) => l.certs.filter((c) => c.notAfter > now).flatMap((c) => c.names.filter((n) => !n.startsWith('*.') && !known.has(n)))))].sort().slice(0, settings.maxNames);
  if (found.length) say(settings.platformChannel, 1, 0, `:mag: Certificates exist for names that are not in the list: ${found.join(', ')}. Add them, or find out who requested them.`);
  for (const n of found) out.rows.push({ key: `name:${n}`, stage: 'listed', cause: '', ticket: '', since: today, notifiedOn: today, newTicket: false });
  for (const p of problems) say(settings.platformChannel, 1, 1, `:pencil2: Endpoint list: ${p}`);

  lines.sort((a, b) => b.rank - a.rank || a.daysLeft - b.daysLeft);
  for (const channel of [...new Set(lines.map((l) => l.channel))]) out.posts.push({ channel, text: ['*TLS certificates*', ...lines.filter((l) => l.channel === channel).map((l) => l.text)].join('\n') });
  const failed = logs.filter((l) => !l.ok).map((l) => l.domain);
  out.status = lines.length ? 'changes' : 'quiet';
  out.message = `${endpoints.length} endpoint(s): ${out.counts.critical} critical, ${out.counts.warning} warning, ${out.counts.watch} to watch, ${out.counts.ok} fine.${failed.length ? ` No public log data for ${failed.join(', ')}.` : ''}`;
  return out;
};
