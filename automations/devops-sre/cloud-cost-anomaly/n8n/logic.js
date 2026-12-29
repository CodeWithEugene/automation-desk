'use strict';

const DAY = 86400000;
const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const shift = (day, n) => new Date(Date.parse(`${day}T00:00:00Z`) + n * DAY).toISOString().slice(0, 10);
const money = (n, currency) => `${n.toFixed(2)} ${currency}`;
const percent = (now, before) => { const p = round((now / before - 1) * 100, 0); return `${p < 0 ? '' : '+'}${p}%`; };

function median(list) {
  const s = [...list].sort((a, b) => a - b), m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

// The same date one month earlier, or null for a date that month does not have.
function monthBefore(day) {
  const [y, m, d] = day.split('-').map(Number);
  const back = new Date(Date.UTC(y, m - 2, d));
  return back.getUTCDate() === d ? back.toISOString().slice(0, 10) : null;
}

// Compares a day with the same weekday in earlier weeks. Median and MAD are not moved by one earlier spike.
function judge(series, i, start, settings) {
  const { costs } = series;
  const cost = costs[i];
  const first = costs.findIndex((c) => c > 0);
  if (first < 0 || i < first) return null;
  if (i - first < 14) return cost >= settings.newServiceLimit ? { kind: 'new', cost, expected: 0, excess: cost } : null;
  let peers = [];
  for (let j = i - 7; j >= first && peers.length < 8; j -= 7) peers.push(costs[j]);
  if (peers.length < 4) peers = costs.slice(i - 14, i);
  const expected = median(peers);
  const spread = Math.max(1.4826 * median(peers.map((p) => Math.abs(p - expected))), 0.05 * expected, 1);
  const found = { cost, expected: round(expected), excess: round(cost - expected) };
  const limit = expected + settings.sensitivity * spread;
  if (cost > limit && found.excess >= settings.minExcess) {
    // Support plans, licences and commitments are charged on one day of each month.
    const last = monthBefore(shift(start, i));
    const j = last ? Math.round((Date.parse(last) - Date.parse(start)) / DAY) : -1;
    return j >= 0 && costs[j] > limit && costs[j] >= 0.8 * cost ? { ...found, kind: 'monthly' } : { ...found, kind: 'spike' };
  }
  if (cost < expected - settings.sensitivity * spread && cost < expected / 2 && -found.excess >= settings.dropLimit) return { ...found, kind: 'drop' };
  return null;
}

// Says whether the increase comes from more usage, a higher price or something new.
function explain(skus, currency) {
  if (!skus.length) return 'No single SKU explains it.';
  const [top] = skus;
  const lines = skus.slice(0, 3).map((s) => `- ${s.sku}: ${money(s.costBefore, currency)} a week earlier, now ${money(s.cost, currency)}`);
  let why = `${top.sku} was not used a week earlier.`;
  if (top.costBefore > 0 && top.unitsBefore > 0 && top.units > 0) {
    const [usage, price] = [top.units / top.unitsBefore - 1, (top.cost / top.units) / (top.costBefore / top.unitsBefore) - 1];
    why = Math.abs(price) > 0.05 && Math.abs(usage) < 0.1 ? `The price per unit of ${top.sku} changed by ${percent(1 + price, 1)}, usage hardly moved.` : `Usage of ${top.sku} changed by ${percent(1 + usage, 1)}.`;
  }
  return [why, ...lines].join('\n');
}

module.exports = function run({ now, start, series, skus, owners, expected, history, settings }) {
  const last = series.length ? series[0].costs.length - 1 : -1;
  const out = { status: 'quiet', message: '', alerts: [], closings: [], rows: [] };
  if (last < 0 || !series.some((s) => s.costs[last] > 0 || s.costs[last - 1] > 0)) return { ...out, status: 'stale', message: `No cost data for the two days before ${now.slice(0, 10)}. The billing export may have stopped, so nothing was checked.` };
  const dayOf = (i) => shift(start, i);
  let [monthly, accepted] = [0, 0];

  for (const s of series) {
    const { project, service, currency } = s;
    const owner = owners.find((o) => o.project === project) ?? owners.find((o) => o.project === '*') ?? { team: 'nobody', channel: settings.defaultChannel, email: settings.financeEmail };
    const told = history.filter((h) => h.project === project && h.service === service);
    const fresh = [];
    // A day that is still incomplete can only show too little, so an increase is real at once. A drop is trusted only on the third day.
    for (const i of [last - 2, last - 1, last]) {
      const f = judge(s, i, start, settings);
      if (!f || (f.kind === 'drop' && i !== last - 2) || told.some((h) => h.day === dayOf(i))) continue;
      if (f.kind === 'monthly') { monthly += 1; continue; }
      if (f.kind !== 'drop' && expected.some((e) => e.project === project && (e.service === '*' || e.service === service) && dayOf(i) <= e.until)) { accepted += 1; continue; }
      if (f.kind === 'drop' && told.some((h) => h.kind === 'drop' && h.day >= dayOf(i - 7))) continue;
      fresh.push({ day: dayOf(i), project, service, ...f });
    }
    const names = { project, service, team: owner.team, channel: owner.channel, email: owner.email };
    const where = `*${service}* in *${project}*`;
    for (const f of fresh) out.rows.push({ day: f.day, project, service, kind: f.kind, cost: f.cost, expected: f.expected, excess: f.excess, alertedOn: now.slice(0, 10) });

    const drop = fresh.find((f) => f.kind === 'drop');
    if (drop) out.alerts.push({ ...names, day: drop.day, kind: 'drop', excess: drop.excess, days: 1, ask: false, text: `:chart_with_downwards_trend: ${where} cost ${money(drop.cost, currency)} on ${drop.day}, usually about ${money(drop.expected, currency)}. If nobody switched it off, check that it still runs.` });

    // An episode is a run of high days with gaps of at most one day.
    const high = [...told.filter((h) => h.kind !== 'drop'), ...fresh.filter((f) => f.kind !== 'drop')].sort((a, b) => (a.day < b.day ? -1 : 1));
    const episode = [];
    for (const h of high.reverse()) if (!episode.length || shift(h.day, 2) >= episode[0].day) episode.unshift(h);
    if (!episode.length) continue;
    const total = round(episode.reduce((t, h) => t + h.excess, 0));
    const before = episode.filter((h) => !fresh.includes(h));
    const newest = episode.at(-1);
    if (before.length === episode.length) {
      if (newest.day === dayOf(last - 3)) out.closings.push({ channel: owner.channel, text: `:white_check_mark: ${where} is back to normal. The extra cost was ${money(total, currency)} over ${episode.length} day(s), the last on ${newest.day}.` });
      continue;
    }
    // Speak on the first day, on the third, and when it doubles. Other days are only recorded.
    const peak = Math.max(0, ...before.map((h) => h.excess));
    if (before.length && !(before.length < 3 && episode.length >= 3) && newest.excess < 2 * peak) continue;
    const found = skus.filter((k) => k.project === project && k.service === service && k.day === newest.day).sort((a, b) => (b.cost - b.costBefore) - (a.cost - a.costBefore));
    const lead = newest.kind === 'new' ? `:new: ${where} is new and cost ${money(newest.cost, currency)} on ${newest.day}.` : `:chart_with_upwards_trend: ${where} cost ${money(newest.cost, currency)} on ${newest.day}, usually about ${money(newest.expected, currency)}.`;
    const story = episode.length > 1 ? ` Day ${episode.length} of high cost, ${money(total, currency)} extra so far.` : '';
    out.alerts.push({ ...names, day: newest.day, kind: newest.kind, excess: newest.excess, days: episode.length, ask: false, text: `${lead}${story}\n${explain(found, currency)}` });
  }

  out.alerts.sort((a, b) => b.excess - a.excess);
  // One question a day, for the most expensive case.
  const top = out.alerts[0];
  if (top && top.kind !== 'drop' && (top.excess >= settings.askLimit || top.days >= 3)) top.ask = true;
  if (out.alerts.length || out.closings.length || out.rows.length) out.status = 'report';
  out.message = `${series.length} series checked: ${out.alerts.length} alert(s), ${out.closings.length} back to normal, ${monthly} monthly charge(s), ${accepted} accepted.`;
  return out;
};
