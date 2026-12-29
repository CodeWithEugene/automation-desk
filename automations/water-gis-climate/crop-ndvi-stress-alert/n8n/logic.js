'use strict';

const round = (n, d) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const average = (list) => list.reduce((s, x) => s + x, 0) / list.length;
const daysBetween = (a, b) => (Date.parse(a) - Date.parse(b)) / 86400000;
const NEAR_DAYS = 8; // images this close in days after sowing describe the same growth stage
const OPENING = ['visit', 'grouped', 'worse', 'escalate'];
const LABELS = { visit: 'to visit', grouped: 'covered by a sample visit', worse: 'getting worse', escalate: 'without a visit', open: 'waiting for news', watch: 'low once, watching', muted: 'low but checked', cleared: 'bare all at once', recovered: 'recovered', ok: 'normal' };

// How far one image is below the same field in earlier seasons at the same age.
function score(image, seasons, s) {
  const values = seasons.map(({ images }) => images.filter((o) => o.clearPct >= s.minClearPct && Math.abs(o.day - image.day) <= NEAR_DAYS).map((o) => o.ndvi)).filter((v) => v.length).map(average);
  if (values.length < s.minSeasons) return null;
  const mean = average(values);
  const sd = Math.sqrt(values.reduce((t, v) => t + (v - mean) ** 2, 0) / (values.length - 1));
  const drop = round(mean - image.ndvi, 3), z = round((image.ndvi - mean) / Math.max(sd, s.sdFloor), 2);
  const level = z <= s.severeZ && drop >= s.severeDrop ? 'severe' : z <= s.stressZ && drop >= s.stressDrop ? 'stress' : 'ok';
  return { ndvi: image.ndvi, usual: round(mean, 2), drop, z, level, day: image.day, date: image.date };
}

function judge(f, now, s) {
  if (f.failed) return { status: null, reason: 'the image service did not answer' };
  const clear = f.current.filter((o) => o.clearPct >= s.minClearPct).sort((a, b) => a.day - b.day);
  if (!clear.length) return { status: null, reason: 'no clear image in 25 days' };
  const [last, before] = [score(clear.at(-1), f.seasons, s), clear.length > 1 ? score(clear.at(-2), f.seasons, s) : null];
  if (!last) return { status: null, reason: 'too few clear images in earlier seasons' };

  if (clear.length > 1 && last.ndvi <= 0.25 && round(clear.at(-2).ndvi - last.ndvi, 3) >= 0.3) return { ...last, status: f.events.some((e) => e.event === 'cleared') ? 'open' : 'cleared' };

  // The log is a list of events. Anything after the last recovery is still open, unless a scout found no problem.
  const opened = f.events.slice(f.events.findLastIndex((e) => e.event === 'recovered') + 1).filter((e) => OPENING.includes(e.event));
  const newest = opened.at(-1);
  const visits = [...f.visits].sort((a, b) => (a.visitedOn < b.visitedOn ? -1 : 1));
  const seen = visits.at(-1);
  const answered = newest && seen && seen.visitedOn >= newest.loggedAt.slice(0, 10);
  const dismissed = Boolean(answered && seen.outcome === 'no problem');
  const open = newest && !dismissed;

  if (last.level === 'ok') {
    if (open && last.z > -1 && before && before.z > -1) return { ...last, status: 'recovered' };
    return { ...last, status: open ? 'open' : 'ok' };
  }
  if (!open && (!before || before.level === 'ok')) return { ...last, status: 'watch' }; // one low image can be haze
  if (dismissed && daysBetween(now.slice(0, 10), seen.visitedOn) <= s.muteDays && last.drop < round(newest.drop + 0.05, 3)) return { ...last, status: 'muted' };
  if (!open) return { ...last, status: 'visit' };
  if (last.level === 'severe' && newest.level === 'stress' && before && before.level !== 'ok') return { ...last, status: 'worse' };
  const waiting = ['visit', 'worse'].includes(newest.event) && !answered && daysBetween(now, newest.loggedAt) >= s.answerDays;
  return { ...last, status: waiting ? 'escalate' : 'open' };
}

function hint(w) {
  if (!w) return 'No weather data.';
  const facts = `${w.rainMm} mm of rain against ${w.demandMm} mm of water demand in 21 days`;
  if (w.rainMm < w.demandMm * 0.3) return `Dry: ${facts}. Check soil moisture and irrigation first.`;
  if (w.rainMm > w.demandMm * 2) return `Very wet: ${facts}. Check for standing water first.`;
  return `Weather does not explain it: ${facts}. Check pests, disease and nutrients first.`;
}

module.exports = function run({ now, fields, skipped, settings }) {
  const judged = fields.map((f) => ({ f, ...judge(f, now, settings) }));
  const known = judged.filter((j) => j.status);
  const shared = [];
  for (const crop of [...new Set(known.map((j) => j.f.crop))].sort()) {
    const group = known.filter((j) => j.f.crop === crop);
    const low = group.filter((j) => ['stress', 'severe'].includes(j.level) && j.status !== 'watch');
    const fresh = group.filter((j) => j.status === 'visit').sort((a, b) => a.z - b.z || (a.f.id < b.f.id ? -1 : 1));
    if (group.length < 4 || low.length * 2 < group.length || fresh.length < 3) continue;
    for (const j of fresh.slice(2)) j.status = 'grouped';
    const list = low.map((j) => `- ${j.f.name}: ${j.ndvi} now, ${j.usual} usual, z ${j.z}. ${hint(j.f.weather)}`).join('\n');
    shared.push({ crop, subject: `${low.length} of ${group.length} ${crop} fields are below normal`,
      text: `${low.length} of ${group.length} ${crop} fields are less green than in earlier seasons at the same age. A shared cause such as weather, seed or fertiliser is likely.\n\n${list}\n\nScouts were sent only to the two worst new ones: ${fresh.slice(0, 2).map((j) => j.f.name).join(' and ')}.` });
  }

  const actions = [], rows = [];
  for (const { f, status, level, ndvi, usual, drop, z, day } of known) {
    if (['open', 'watch', 'muted', 'ok'].includes(status)) continue;
    const numbers = `NDVI ${ndvi} on day ${day}, usually ${usual}`;
    rows.push({ fieldId: f.id, sownOn: f.sownOn, event: status, level, ndvi, usual, drop, z });
    if (status === 'grouped') continue;
    const form = `Report: ${settings.visitFormUrl}`;
    const [text, sms] = {
      visit: [`${f.name} (${f.crop}) needs a visit. ${numbers} (${level}). ${hint(f.weather)}`, `Please visit ${f.name}. ${numbers}. ${hint(f.weather)} ${form}`],
      worse: [`${f.name} (${f.crop}) went from stress to severe. ${numbers}. ${hint(f.weather)}`, `${f.name} is getting worse. ${numbers}. Please go today. ${form}`],
      escalate: [`Nobody has reported a visit to ${f.name} (${f.crop}), which was asked for more than ${settings.answerDays} days ago. ${numbers} (${level}). Scout: ${f.scoutPhone}. ${hint(f.weather)}`, ''],
      recovered: [`${f.name} (${f.crop}) is back to normal. ${numbers}.`, ''],
      cleared: [`${f.name} (${f.crop}) turned bare between two images. ${numbers}.`, `${f.name} looks bare since the last image. Was it harvested or cut? If not, please go and look. ${form}`],
    }[status];
    actions.push({ action: status, fieldId: f.id, name: f.name, phone: f.scoutPhone, text, sms });
  }
  const counts = Object.keys(LABELS).map((k) => [known.filter((j) => j.status === k).length, LABELS[k]]).filter(([n]) => n > 0).map(([n, label]) => `${n} ${label}`);
  const missed = [...skipped, ...judged.filter((j) => !j.status).map((j) => ({ name: j.f.name, reason: j.reason }))];
  return {
    fields: judged.map((j) => ({ id: j.f.id, status: j.status ?? 'not judged', level: j.level ?? null, usual: j.usual ?? null, drop: j.drop ?? null, z: j.z ?? null })),
    actions, shared, rows,
    summary: `Field check ${now.slice(0, 10)}: ${counts.join(', ') || 'no field could be judged'}.${missed.length ? `\nNot judged:\n${missed.map((m) => `- ${m.name}: ${m.reason}`).join('\n')}` : ''}`,
  };
};
