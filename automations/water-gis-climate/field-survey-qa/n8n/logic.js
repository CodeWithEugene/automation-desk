'use strict';

const round = (n, d = 0) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const minutes = (s) => (s.start && s.end ? (Date.parse(s.end) - Date.parse(s.start)) / 60000 : null);

function median(list) {
  const s = [...list].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

function metres(a, b) {
  const rad = Math.PI / 180;
  const h = Math.sin(((b.lat - a.lat) * rad) / 2) ** 2 + Math.cos(a.lat * rad) * Math.cos(b.lat * rad) * Math.sin(((b.lon - a.lon) * rad) / 2) ** 2;
  return 12742000 * Math.asin(Math.sqrt(h));
}

// FNV-1a. Gives every submission a fixed lot number, so the back-check sample cannot be influenced and a rerun draws the same one.
function lot(text) {
  let h = 2166136261;
  for (const byte of new TextEncoder().encode(text)) h = Math.imul(h ^ byte, 16777619) >>> 0;
  return h;
}

// What is normal in this survey: median duration, and median and spread of each number.
function norms(all, settings) {
  const spread = (values) => {
    if (values.length < settings.minValues) return null;
    const mid = median(values);
    return { mid, mad: median(values.map((v) => Math.abs(v - mid))) };
  };
  return { duration: spread(all.map(minutes).filter((m) => m !== null && m > 0)), numbers: Object.fromEntries(settings.numbers.map((n) => [n.field, spread(all.map((s) => s.numbers[n.field]).filter((v) => v !== null))])) };
}

// Serious findings put a submission on hold. Two minor ones do the same, and one asks the enumerator.
function inspect(s, all, clusters, normal, cfg) {
  const found = [];
  const add = (serious, text) => found.push({ serious, text });
  const others = all.filter((o) => o.id !== s.id && o.status !== 'not_approved');
  const mine = others.filter((o) => o.enumerator === s.enumerator);

  const twins = others.filter((o) => o.household === s.household).map((o) => o.id);
  if (!s.household) add(true, 'the household ID is empty');
  else if (twins.length) add(true, `household ${s.household} was also submitted as ${twins.join(', ')}`);
  const copy = mine.find((o) => o.household !== s.household && s.answers.length > 0 && s.answers.filter((a, i) => a === o.answers[i]).length / s.answers.length >= cfg.maxSameAnswers);
  if (copy) add(true, `${s.answers.filter((a, i) => a === copy.answers[i]).length} of ${s.answers.length} answers are the same as in ${copy.id}`);

  const cluster = clusters.find((c) => c.id === s.cluster);
  if (!cluster) add(true, `cluster ${s.cluster || '(empty)'} is not in the plan`);
  if (!s.gps) add(false, 'there is no GPS point');
  else if (s.gps.lat === 0 && s.gps.lon === 0) add(true, 'the GPS point is 0, 0');
  else {
    if (s.gps.accuracy > cfg.maxAccuracyM) add(false, `GPS accuracy is ${round(s.gps.accuracy)} m (limit ${cfg.maxAccuracyM} m)`);
    // The point may be off by its own accuracy, so only a clear miss counts.
    const away = cluster ? metres(cluster, s.gps) - s.gps.accuracy : 0;
    if (cluster && away > cluster.radiusM) add(true, `the GPS point is ${round(away / 1000, 1)} km or more from the centre of cluster ${cluster.id} (radius ${round(cluster.radiusM / 1000, 1)} km)`);
    const here = mine.filter((o) => o.gps && o.household !== s.household && metres(o.gps, s.gps) <= cfg.sameSpotM).length;
    if (here >= cfg.sameSpotOthers) add(false, `${here} other households were interviewed within ${cfg.sameSpotM} m of this point`);
  }

  const took = minutes(s);
  const shortest = normal.duration ? Math.max(cfg.minMinutes, normal.duration.mid * cfg.shortShare) : cfg.minMinutes;
  if (took === null || took <= 0) add(false, 'start and end time do not make sense');
  else {
    if (took < shortest) add(false, `it took ${round(took)} minutes (expected at least ${round(shortest)})`);
    const hour = Number(s.start.slice(11, 13));
    if (hour < cfg.dayStart || hour >= cfg.dayEnd) add(false, `it started at ${s.start.slice(11, 16)}`);
    const clash = mine.find((o) => minutes(o) !== null && Date.parse(o.start) < Date.parse(s.end) && Date.parse(s.start) < Date.parse(o.end));
    if (clash) add(false, `it overlaps in time with ${clash.id}`);
  }

  for (const n of cfg.numbers) {
    const v = s.numbers[n.field];
    const usual = normal.numbers[n.field];
    if (v === null) add(false, `${n.field} is empty`);
    else if (v < n.min || v > n.max) add(false, `${n.field} is ${v} (possible: ${n.min} to ${n.max})`);
    else if (usual && usual.mad > 0 && Math.abs((0.6745 * (v - usual.mid)) / usual.mad) > cfg.maxZ) add(false, `${n.field} is ${v}, while ${usual.mid} is usual`);
  }
  return found;
}

module.exports = function run({ now, submissions, clusters, enumerators, log, backchecks, more, settings }) {
  const normal = norms(submissions, settings);
  const rows = [], approve = [], hold = [], waiting = [];
  const note = (s, status, reasons) => rows.push({ submissionId: s.id, uuid: s.uuid, enumerator: s.enumerator, household: s.household, status, reasons, loggedAt: now });
  const fresh = [];
  for (const s of submissions.filter((x) => x.status !== 'approved' && x.status !== 'not_approved')) {
    // An edit in KoboToolbox gives a submission a new uuid, so it is checked again.
    const last = log.filter((l) => l.submissionId === s.id && l.uuid === s.uuid).at(-1);
    const result = backchecks.filter((b) => b.submissionId === s.id && b.uuid === s.uuid).at(-1)?.result ?? '';
    if (!last) fresh.push(s);
    else if (last.status === 'clean' || (last.status === 'backcheck' && result === 'ok')) approve.push(s);
    else if (last.status === 'backcheck' && result === 'mismatch') { hold.push(s); note(s, 'hold', 'the back-check did not match'); }
    else waiting.push({ s, last });
  }

  const clean = [], asked = [];
  for (const s of fresh) {
    const found = inspect(s, submissions, clusters, normal, settings);
    const text = found.map((f) => f.text).join('; ');
    if (!found.length) clean.push(s);
    else if (found.some((f) => f.serious) || found.length > 1) { hold.push(s); asked.push({ s, status: 'hold', text }); note(s, 'hold', text); }
    else { asked.push({ s, status: 'query', text }); note(s, 'query', text); }
  }

  // A tenth of each enumerator's clean interviews, and at least one, are repeated by a supervisor.
  const people = [...new Set(fresh.map((s) => s.enumerator))].sort();
  const sample = [];
  for (const code of people) {
    const mine = clean.filter((s) => s.enumerator === code).sort((a, b) => lot(a.uuid) - lot(b.uuid));
    const before = log.filter((l) => l.enumerator === code && (l.status === 'clean' || l.status === 'backcheck'));
    const need = Math.ceil((before.length + mine.length) * settings.backcheckShare) - before.filter((l) => l.status === 'backcheck').length;
    mine.forEach((s, i) => {
      if (i < need) { sample.push(s); note(s, 'backcheck', 'drawn for a back-check'); } else { approve.push(s); note(s, 'clean', ''); }
    });
  }

  const person = (code) => enumerators.find((e) => e.code === code);
  const messages = people.flatMap((code) => {
    const mine = asked.filter((a) => a.s.enumerator === code);
    const e = person(code);
    if (!mine.length || !e) return [];
    return [{ to: e.email, subject: `${mine.length} interview(s) need your attention`, text: [`Hello ${e.name},`, '', 'Please look at these interviews. Correct the form in KoboToolbox if something is wrong, or reply with an explanation if it is right.', '', ...mine.map((a) => `- ${a.s.id}, household ${a.s.household || '(empty)'}: ${a.text}`)].join('\n') }];
  });
  const patterns = people.flatMap((code) => {
    const total = fresh.filter((s) => s.enumerator === code).length;
    const bad = asked.filter((a) => a.s.enumerator === code).length;
    return total >= settings.patternMin && bad / total >= settings.patternShare ? [`- ${person(code)?.name ?? code}: ${bad} of ${total} interviews flagged today`] : [];
  });
  const days = (t) => Math.floor((Date.parse(now) - Date.parse(t)) / 86400000);
  const late = waiting.filter((w) => days(w.last.loggedAt) >= settings.answerDays);
  const approved = (id) => submissions.filter((s) => s.cluster === id && s.status === 'approved').length;
  const strangers = people.filter((code) => !person(code));

  return {
    rows, holdIds: hold.map((s) => s.id), approveIds: approve.map((s) => s.id), messages,
    backchecks: sample.map((s) => ({ submissionId: s.id, uuid: s.uuid, enumerator: s.enumerator, household: s.household, cluster: s.cluster, drawnAt: now, result: '' })),
    summary: [`Survey check: ${fresh.length} new, ${hold.length} on hold, ${asked.filter((a) => a.status === 'query').length} with a question, ${sample.length} for back-check, ${approve.length} ready to approve.`,
      ...clusters.map((c) => `- Cluster ${c.id}: ${approved(c.id)} of ${c.target} approved`),
      ...(strangers.length ? [`Unknown enumerator code: ${strangers.map((c) => c || '(empty)').join(', ')}. Add it to the Enumerators tab.`] : []),
      ...(more ? [`Only the latest ${submissions.length} submissions were compared. Older ones were not checked for duplicates.`] : [])].join('\n'),
    question: approve.length ? `${approve.length} interview(s) passed every check. Approve them in KoboToolbox?\n${approve.map((s) => s.id).join(', ')}` : '',
    managerText: [...(patterns.length ? ['Many flags for one person. Talk to them before you draw a conclusion, because terrain, phones and training also cause flags.', ...patterns] : []),
      ...(late.length ? [`Without an answer for ${settings.answerDays} days or more:`, ...late.map((w) => `- ${w.s.id}, ${person(w.s.enumerator)?.name ?? w.s.enumerator}, ${w.last.status === 'backcheck' ? 'back-check' : w.last.status}: ${days(w.last.loggedAt)} days`)] : [])].join('\n'),
    run: { runAt: now, submissions: submissions.length, checked: fresh.length, onHold: hold.length, queries: asked.filter((a) => a.status === 'query').length, backchecks: sample.length, readyToApprove: approve.length },
  };
};
