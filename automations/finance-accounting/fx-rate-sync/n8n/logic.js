'use strict';

const round = (n, d) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const dayNumber = (d) => Date.parse(`${d}T00:00:00Z`) / 86400000;
const addDays = (d, n) => new Date((dayNumber(d) + n) * 86400000).toISOString().slice(0, 10);
const pct = (n) => `${round(n, 1).toFixed(1)}%`;

// QuickBooks wants home currency per 1 unit of foreign currency. Publishers quoted against the home currency give the inverse.
const toHome = (perHome) => round(1 / perHome, 8);

function inspect(c, today, settings) {
  const published = c.published.filter((p) => p.rate > 0 && p.date <= today).sort((a, b) => (a.date < b.date ? -1 : 1));
  if (!published.length) return { problem: `${c.provider} has no rate in the last ${settings.lookbackDays} days` };

  const rows = [];
  for (let day = c.from; day <= today; day = addDays(day, 1)) {
    const p = published.filter((x) => x.date <= day).at(-1);
    if (!p) return { problem: `${c.provider} has no rate on or before ${day}` };
    const age = dayNumber(day) - dayNumber(p.date);
    if (age > settings.maxAgeDays) return { problem: `the last ${c.provider} rate is from ${p.date}, ${age} days before ${day} (limit ${settings.maxAgeDays})` };
    rows.push({ asOf: day, currency: c.code, rate: toHome(p.rate), publishedOn: p.date, provider: c.provider, monthEnd: addDays(day, 1).slice(8) === '01' });
  }

  const reasons = [];
  let before = c.lastRate;
  for (const r of rows) {
    if (before) {
      // Near 1 a flipped quote cannot be told from a normal one, so only the movement limit applies there.
      const flipped = Math.abs(r.rate * before - 1) < 0.05 && Math.abs(r.rate / before - 1) > 0.25;
      if (flipped) return { problem: `the rate for ${r.asOf} looks inverted (${r.rate.toFixed(8)} after ${before.toFixed(8)})` };
      const move = Math.abs(r.rate / before - 1) * 100;
      if (round(move, 1) > c.maxMovePct) reasons.push(`moved ${pct(move)} on ${r.asOf} (limit ${pct(c.maxMovePct)})`);
    }
    before = r.rate;
  }
  const latest = published.at(-1);
  if (c.pegRate) {
    const drift = Math.abs(latest.rate / c.pegRate - 1) * 100;
    if (round(drift, 1) > settings.maxPegDriftPct) reasons.push(`is ${pct(drift)} away from its peg of ${c.pegRate} (limit ${pct(settings.maxPegDriftPct)})`);
  }
  if (!c.secondRate) reasons.push('has no second source to compare with');
  else {
    const gap = Math.abs(latest.rate / c.secondRate - 1) * 100;
    if (round(gap, 1) > settings.maxSourceGapPct) reasons.push(`differs ${pct(gap)} from the second source (limit ${pct(settings.maxSourceGapPct)})`);
  }
  return { rows, reasons, publishedOn: latest.date };
}

module.exports = function run({ today, homeCurrency, currencies, settings }) {
  const out = { ready: [], review: [], blocked: [], waiting: [] };
  const lines = [];
  for (const c of currencies) {
    const r = inspect(c, today, settings);
    if (r.problem) { out.blocked.push({ currency: c.code, problem: r.problem }); continue; }
    const last = r.rows.at(-1);
    const answer = c.answer && c.answer.publishedOn === r.publishedOn ? c.answer.decision : null;
    if (r.reasons.length && answer !== 'approved') {
      if (answer) out.waiting.push(c.code); // asked already, or refused: wait for a new publication
      else out.review.push({ currency: c.code, publishedOn: r.publishedOn, rate: last.rate, reasons: r.reasons.join('; ') });
      continue;
    }
    out.ready.push(...r.rows);
    lines.push(`${c.code}: ${last.rate.toFixed(8)} ${homeCurrency}, ${r.rows.length} day(s) to ${last.asOf}, ${c.provider} rate of ${last.publishedOn}${r.reasons.length ? ' (approved by a person)' : ''}`);
  }
  return {
    ...out,
    closing: out.ready.filter((r) => r.monthEnd),
    readyText: `Exchange rates sent to QuickBooks (${homeCurrency} per 1 unit)\n${lines.join('\n')}`,
    reviewText: `These exchange rates are held:\n${out.review.map((r) => `- ${r.currency} at ${r.rate.toFixed(8)} ${homeCurrency}, published ${r.publishedOn}: ${r.reasons}`).join('\n')}\n\nUse them in QuickBooks?`,
    blockedText: `Exchange rates that could not be used:\n${out.blocked.map((b) => `- ${b.currency}: ${b.problem}`).join('\n')}\nQuickBooks keeps its own rate for these days until this is fixed.`,
  };
};
