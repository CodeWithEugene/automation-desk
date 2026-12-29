'use strict';

const clean = (s) => String(s ?? '').toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
const person = (p) => {
  const digits = String(p.phone ?? '').replace(/[^0-9]/g, '');
  return { id: p.id, given: clean(p.given), family: clean(p.family), email: String(p.email ?? '').trim().toLowerCase(),
    phone: digits.length >= 9 ? digits.slice(-9) : '', birthDate: String(p.birthDate ?? ''), postcode: clean(p.postcode) };
};

// One typo: a single letter added, dropped, changed or swapped with its neighbour.
function oneTypo(a, b) {
  const [x, y] = [[...a], [...b]];
  if (Math.min(x.length, y.length) < 4 || Math.abs(x.length - y.length) > 1) return false;
  let i = 0;
  while (i < x.length && x[i] === y[i]) i++;
  const rest = (p, q) => x.slice(p).join('') === y.slice(q).join('');
  return rest(i + 1, i + 1) || rest(i + 1, i) || rest(i, i + 1) || (x[i] === y[i + 1] && x[i + 1] === y[i] && rest(i + 2, i + 2));
}
const initial = (a, b) => [...a].length === 1 && b.startsWith(a);
// A mistyped date: day and month swapped, or one digit wrong.
function nearDate(a, b) {
  if (a.length !== 10 || b.length !== 10) return false;
  if (a.slice(0, 4) === b.slice(0, 4) && a.slice(5, 7) === b.slice(8) && a.slice(8) === b.slice(5, 7)) return true;
  return [...a].filter((c, i) => c !== b[i]).length === 1;
}

// Points are log2 likelihood ratios, rounded to whole numbers. Missing values count neither way.
function score(a, b, shared) {
  let points = 0;
  const agree = [], differ = [];
  const weigh = (field, same, close, yes, near, no) => {
    if (!a[field] || !b[field] || shared.has(`${field}:${a[field]}`) || shared.has(`${field}:${b[field]}`)) return;
    if (same) { points += yes; agree.push(field); } else if (close) { points += near; } else { points += no; differ.push(field); }
  };
  weigh('email', a.email === b.email, false, 10, 0, -2);
  weigh('phone', a.phone === b.phone, false, 7, 0, -1);
  weigh('family', a.family === b.family, oneTypo(a.family, b.family), 5, 3, -4);
  weigh('given', a.given === b.given, oneTypo(a.given, b.given) || initial(a.given, b.given) || initial(b.given, a.given), 3, 2, -5);
  weigh('birthDate', a.birthDate === b.birthDate, nearDate(a.birthDate, b.birthDate), 8, 3, -8);
  weigh('postcode', a.postcode === b.postcode, false, 3, 0, -1);
  return { points, agree, differ };
}

// Things that stop an automatic link whatever the score.
function blockers({ agree, differ }) {
  const out = [];
  if (differ.includes('birthDate')) out.push('birth dates differ');
  if (differ.includes('given')) out.push('first names differ');
  if (!agree.some((f) => f === 'email' || f === 'phone' || f === 'birthDate')) out.push('no email, phone or birth date in common');
  return out;
}

module.exports = function run({ now, records, candidates, rejected, decisions, waiting, settings }) {
  const masters = candidates.map(person);
  const seen = new Map();
  for (const m of masters) for (const f of ['email', 'phone']) if (m[f]) seen.set(`${f}:${m[f]}`, (seen.get(`${f}:${m[f]}`) ?? 0) + 1);
  const shared = new Set([...seen].filter(([, n]) => n >= settings.sharedAt).map(([k]) => k));
  const no = new Set(rejected.map((r) => `${r.recordId}|${r.masterId}`));

  const links = [], created = [], reviews = [], held = [], duplicates = [], closed = [], fresh = [];
  const settled = new Set(waiting.map((w) => w.recordId));
  for (const d of decisions) {
    closed.push({ reviewId: d.reviewId, outcome: d.approved ? 'linked' : 'rejected' });
    if (d.approved) { links.push({ recordId: d.recordId, masterId: d.masterId, score: d.score, method: 'steward' }); settled.add(d.recordId); }
  }

  for (const raw of records) {
    if (settled.has(raw.id)) continue;
    settled.add(raw.id);
    const r = person(raw);
    if (!r.family || !(r.email || r.phone || r.birthDate)) { held.push({ recordId: r.id, why: 'too little to match: needs a family name and an email, phone or birth date' }); continue; }
    const ranked = masters.filter((m) => !no.has(`${r.id}|${m.id}`)).map((m) => ({ id: m.id, ...score(r, m, shared) }))
      .sort((a, b) => b.points - a.points || (a.id < b.id ? -1 : 1));
    const [best, next] = ranked;
    if (best && best.points >= settings.reviewScore) {
      const why = blockers(best);
      if (next && next.points >= settings.reviewScore && best.points - next.points < settings.margin) why.push(`${next.id} scores almost as high (${next.points})`);
      if (next && next.points >= settings.autoScore && best.points >= settings.autoScore) duplicates.push({ first: best.id, second: next.id, recordId: r.id });
      if (best.points < settings.autoScore) why.unshift(`score ${best.points} is below ${settings.autoScore}`);
      if (why.length) reviews.push({ recordId: r.id, masterId: best.id, score: best.points, why: why.join('; ') });
      else links.push({ recordId: r.id, masterId: best.id, score: best.points, method: 'auto' });
      continue;
    }
    const twin = fresh.find((o) => score(r, o, shared).points >= settings.reviewScore);
    if (twin) { held.push({ recordId: r.id, why: `looks like ${twin.id}, which is being created in this run` }); continue; }
    fresh.push(r);
    created.push({ recordId: r.id, given: raw.given ?? '', family: raw.family ?? '', email: r.email, phone: raw.phone ?? '', birthDate: raw.birthDate ?? '', postcode: raw.postcode ?? '' });
  }

  const overdue = waiting.map((w) => ({ reviewId: w.reviewId, recordId: w.recordId, days: Math.floor((Date.parse(now) - Date.parse(w.createdAt)) / 86400000) }))
    .filter((w) => w.days >= settings.remindDays);
  const counts = { linked: links.length, created: created.length, review: reviews.length, held: held.length };
  const lines = [...reviews.map((x) => `- review ${x.recordId} against ${x.masterId} (score ${x.score}): ${x.why}`),
    ...held.map((x) => `- held ${x.recordId}: ${x.why}`), ...duplicates.map((x) => `- ${x.first} and ${x.second} may be the same customer`)];
  const message = `Customer matching: ${counts.linked} linked, ${counts.created} new, ${counts.review} for review, ${counts.held} held.`;
  return { links, created, reviews, held, duplicates, closed, overdue, counts, needsStewards: lines.length > 0, stewardText: [message, ...lines].join('\n'), message };
};
