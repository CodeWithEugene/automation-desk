'use strict';

const LABELS = ['No flooding', 'Action stage', 'Minor flooding', 'Moderate flooding', 'Major flooding'];
const NOTICE = 'Automated notice from provisional gauge data. Follow official National Weather Service warnings.';
const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const minutes = (from, to) => (Date.parse(to) - Date.parse(from)) / 60000;
const utc = (t) => `${t.slice(0, 10)} ${t.slice(11, 16)} UTC`;

// Drops one-reading spikes. A jump in the newest reading cannot be judged yet, so it is held back and reported.
function clean(readings, spikeFt) {
  const kept = readings.filter((r, i) => {
    const [a, b] = [readings[i - 1], readings[i + 1]];
    if (!a || !b) return true;
    const [up, down] = [r.ft - a.ft, r.ft - b.ft];
    return !(Math.abs(up) > spikeFt && Math.abs(down) > spikeFt && up * down > 0 && Math.abs(a.ft - b.ft) <= spikeFt);
  });
  const [last, before] = [kept.at(-1), kept.at(-2)];
  if (!before || Math.abs(last.ft - before.ft) <= spikeFt || minutes(before.time, last.time) > 30) return { kept, jump: null };
  return { kept: kept.slice(0, -1), jump: { from: before.ft, to: last.ft } };
}

// Least-squares slope in ft per hour, so that waves and rounding do not look like a rise.
function riseRate(readings, windowHours) {
  if (!readings.length) return null;
  const end = readings.at(-1).time;
  const points = readings.map((r) => ({ x: -minutes(r.time, end) / 60, y: r.ft })).filter((p) => p.x >= -windowHours);
  if (points.length < 4 || -points[0].x < windowHours / 2) return null;
  const mean = (key) => points.reduce((s, p) => s + p[key], 0) / points.length;
  const [mx, my] = [mean('x'), mean('y')];
  return points.reduce((s, p) => s + (p.x - mx) * (p.y - my), 0) / points.reduce((s, p) => s + (p.x - mx) * (p.x - mx), 0);
}

function assess(g, now, openPages, cfg) {
  const { state } = g;
  const faults = [];
  const known = g.stages.filter((s) => s !== null);
  const ordered = known.every((s, i) => i === 0 || s > known[i - 1]);
  const stages = ordered ? g.stages : [null, null, null, null];
  const usable = ordered && known.length > 0;
  const category = (ft) => stages.reduce((level, s, i) => (s !== null && ft >= s ? i + 1 : level), 0);

  const { kept, jump } = clean(g.readings, cfg.spikeFt);
  const newest = kept.at(-1) ?? null;
  const age = newest ? minutes(newest.time, now) : null;
  const stage = newest && age <= cfg.staleMinutes ? newest.ft : null;
  const rate = stage === null ? null : riseRate(kept, cfg.rateWindowHours);

  if (!newest) faults.push({ code: 'no-data', text: 'no usable reading in the last 6 hours' });
  else if (stage === null) faults.push({ code: 'stale', text: `the last reading, ${newest.ft} ft, is ${round(age / 60)} h old` });
  if (jump) faults.push({ code: 'jump', text: `jumped from ${jump.from} to ${jump.to} ft in one reading, waiting for the next reading to confirm it` });
  if (!ordered) faults.push({ code: 'order', text: 'flood stages are out of order' });
  else if (!usable) faults.push({ code: 'stages', text: 'no flood stages in the gauge list or from the National Weather Service' });
  if (!g.contact) faults.push({ code: 'contact', text: 'no contact email in the gauge list' });
  // The two services should show the same water. If not, the stages may belong to another datum or sensor.
  if (g.nws && kept.length) {
    const near = kept.reduce((best, r) => (Math.abs(minutes(r.time, g.nws.time)) < Math.abs(minutes(best.time, g.nws.time)) ? r : best));
    if (Math.abs(minutes(near.time, g.nws.time)) <= 30 && Math.abs(round(near.ft - g.nws.ft, 2)) > cfg.datumToleranceFt) {
      faults.push({ code: 'datum', text: `USGS reads ${near.ft} ft where the National Weather Service shows ${g.nws.ft} ft, so the flood stages may not apply` });
    }
  }

  const observed = stage === null ? 0 : category(stage);
  const next = stages.findIndex((s, i) => i + 1 > observed && s !== null) + 1; // 0 when there is none
  let [projected, fastOnly] = [0, false];
  if (rate !== null && rate >= g.riseLimit) {
    const ahead = category(stage + rate * cfg.projectionHours);
    projected = Math.max(1, Math.min(ahead, next || observed)); // a straight line is trusted for one category only
    fastOnly = ahead === 0;
  }
  let [crest, forecast] = [null, 0];
  if (g.forecast && minutes(g.forecast.issued, now) <= cfg.forecastMaxAgeHours * 60) {
    const points = g.forecast.points.filter((p) => minutes(now, p.time) > 0 && minutes(now, p.time) <= cfg.lookaheadHours * 60);
    crest = points.reduce((best, p) => (best === null || p.ft > best.ft ? p : best), null);
    forecast = crest ? category(crest.ft) : 0;
    if (forecast > 1 && minutes(now, points.find((p) => p.ft >= stages[forecast - 1]).time) > cfg.forecastFirmHours * 60) forecast = 1;
  }

  let level = Math.max(observed, projected, forecast);
  let basis = level === 0 ? 'none' : observed === level ? 'observed' : projected === level ? (fastOnly ? 'rise' : 'projected') : 'forecast';
  if (state.level > level) {
    const line = stages[state.level - 1];
    const blind = stage === null || (!usable && state.level >= 2);
    if (blind || (line !== null && stage > line - cfg.hysteresisFt) || minutes(state.notifiedAt, now) < cfg.holdMinutes) [level, basis] = [state.level, 'held'];
  }

  const same = level === state.level;
  let kind = 'none';
  if (level > state.level) kind = state.level === 0 ? 'new' : 'raise';
  else if (level < state.level) kind = level === 0 ? 'clear' : 'lower';
  else if (level >= 2 && minutes(state.notifiedAt, now) >= cfg.updateHours * 60) kind = 'update';

  const openedAt = level === 0 ? null : state.level === 0 ? now : state.openedAt;
  const peaks = [state.peakFt, stage].filter((x) => x !== null);
  const peak = peaks.length ? Math.max(...peaks) : null;
  const severe = level >= 3 && (kind === 'new' || kind === 'raise');
  const pageKey = level === 0 ? null : severe ? `flood-${g.id}-${openedAt}-${level}` : state.pageKey;

  let change = null;
  if (kind !== 'none') {
    const label = LABELS[level];
    const title = kind === 'clear' ? `Back below action stage at ${g.name}` : kind === 'lower' ? `Down to ${label.toLowerCase()} at ${g.name}` : kind === 'update' ? `Still ${label.toLowerCase()} at ${g.name}`
      : basis === 'rise' ? `Fast rise at ${g.name}` : `${label} ${{ observed: 'reached', projected: 'expected soon', forecast: 'forecast' }[basis]} at ${g.name}`;
    const lines = [];
    if (stage === null) lines.push('No current reading from this gauge.');
    else {
      const r = rate === null ? null : round(rate);
      const trend = r === null ? 'trend unknown' : r >= 0.1 ? `rising ${r} ft/h` : r <= -0.1 ? `falling ${Math.abs(r)} ft/h` : 'steady';
      lines.push(`Stage ${stage} ft at ${utc(newest.time)}, ${trend}.`);
      if (next && kind !== 'clear') {
        const hours = r !== null && r >= 0.1 ? round((stages[next - 1] - stage) / rate) : null;
        lines.push(`${LABELS[next]} starts at ${stages[next - 1]} ft${hours !== null && hours <= 24 ? `, about ${hours} h away at this rate` : ''}.`);
      }
    }
    if (crest && category(crest.ft) > 0) lines.push(`Forecast crest ${crest.ft} ft (${LABELS[category(crest.ft)].toLowerCase()}) at ${utc(crest.time)}.`);
    if (kind === 'clear' && peak !== null) lines.push(`The highest stage seen was ${peak} ft.`);
    const route = kind === 'clear' ? 'clear' : severe ? 'severe' : Math.max(level, state.level) >= 2 ? 'flood' : 'watch';
    change = { gaugeId: g.id, name: g.name, kind, route, level, previousLevel: state.level, basis, contact: g.contact, email: Boolean(g.contact) && Math.max(level, state.level) >= 2, pageKey: severe ? pageKey : null, title, text: [...lines, NOTICE].join('\n') };
  }

  const codes = faults.map((f) => f.code);
  const tell = codes.some((c) => !state.faults.includes(c)) || (codes.length > 0 && minutes(state.faultsAt, now) >= 1440);
  const blindInFlood = state.level >= 2 && (codes.includes('stale') || codes.includes('no-data'));
  const fault = tell ? {
    gaugeId: g.id, name: g.name, codes: codes.join(','), page: blindInFlood || (jump !== null && jump.to > jump.from && category(jump.to) >= 2), ticket: codes.some((c) => c !== 'jump'),
    key: `gauge-${g.id}-${now}`, title: `Gauge problem at ${g.name}${blindInFlood ? ' during high water' : ''}`, text: faults.map((f) => `- ${f.text}`).join('\n'),
  } : null;

  const page = openPages.find((p) => p.key === state.pageKey);
  const waited = page ? Math.floor(minutes(page.createdAt, now)) : 0;
  const late = state.pageKey !== null && pageKey === state.pageKey && page !== undefined && state.escalatedAt === null && waited >= cfg.ackMinutes;
  const escalation = late ? { gaugeId: g.id, name: g.name, title: `Unanswered flood page for ${g.name}`, text: `Nobody has acknowledged the page after ${waited} minutes. Current level: ${LABELS[level].toLowerCase()}${stage === null ? ', no current reading' : `, ${stage} ft`}. Please call the duty officer.` } : null;

  const row = {
    decidedAt: now, gaugeId: g.id, level, basis, action: kind, stageFt: stage, rateFtPerHour: rate === null ? null : round(rate, 2), crestFt: crest ? crest.ft : null,
    openedAt, notifiedAt: kind === 'none' ? (same && level > 0 ? state.notifiedAt : null) : now, peakFt: level === 0 ? null : peak, pageKey,
    escalatedAt: late ? now : pageKey === state.pageKey ? state.escalatedAt : null, faults: codes.join(','), faultsAt: tell ? now : codes.length ? state.faultsAt : null, stages: usable ? g.stages : null,
  };
  return { change, fault, escalation, row };
}

module.exports = function run({ now, gauges, openPages, settings }) {
  const results = gauges.map((g) => assess(g, now, openPages, settings));
  const pick = (key) => results.map((r) => r[key]).filter((x) => x !== null);
  const [changes, faults, escalations] = [pick('change'), pick('fault'), pick('escalation')];
  return { highestLevel: Math.max(0, ...results.map((r) => r.row.level)), changes, faults, escalations, rows: pick('row') };
};
