'use strict';

const STAGES = ['normal', 'watch', 'warning', 'emergency'];
const WELL = { low: 'much below normal', below: 'below normal', ok: 'normal or higher' };
const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const monthIndex = (m) => Number(m.slice(0, 4)) * 12 + Number(m.slice(5, 7)) - 1;
const monthName = (i) => `${Math.floor(i / 12)}-${String((i % 12) + 1).padStart(2, '0')}`;

// Log of the gamma function (Lanczos, g = 7).
function lnGamma(z) {
  const c = [0.99999999999980993, 676.5203681218851, -1259.1392167224028, 771.32342877765313, -176.61502916214059, 12.507343278686905, -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7];
  const t = z + 6.5;
  const s = c.slice(1).reduce((sum, v, i) => sum + v / (z + i), c[0]);
  return 0.5 * Math.log(2 * Math.PI) + (z - 0.5) * Math.log(t) - t + Math.log(s);
}

// Share of a gamma distribution with shape a and scale 1 that lies below x: a series for small x, a continued fraction (Lentz) for large x.
function gammaCdf(a, x) {
  const front = Math.exp(a * Math.log(x) - x - lnGamma(a));
  if (x < a + 1) {
    let [term, sum] = [1 / a, 1 / a];
    for (let n = 1; n < 1000 && term > sum * 1e-15; n += 1) { term *= x / (a + n); sum += term; }
    return sum * front;
  }
  let b = x + 1 - a;
  let [c, d] = [1e300, 1 / b];
  let h = d;
  for (let i = 1; i < 1000; i += 1) {
    const an = -i * (i - a);
    b += 2;
    d = 1 / (an * d + b);
    c = b + an / c;
    h *= d * c;
    if (Math.abs(d * c - 1) < 1e-15) break;
  }
  return 1 - front * h;
}

// Inverse of the standard normal distribution (Acklam). The relative error is below 1.2e-9.
function normalQuantile(p) {
  const poly = (cs, x) => cs.reduce((s, c) => s * x + c, 0);
  const tail = (q) => poly([-7.784894002430293e-3, -3.223964580411365e-1, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783], q)
    / poly([7.784695709041462e-3, 3.224671290700398e-1, 2.445134137142996, 3.754408661907416, 1], q);
  if (p < 0.02425) return tail(Math.sqrt(-2 * Math.log(p)));
  if (p > 1 - 0.02425) return -tail(Math.sqrt(-2 * Math.log(1 - p)));
  const [q, r] = [p - 0.5, (p - 0.5) * (p - 0.5)];
  return poly([-39.69683028665376, 220.9460984245205, -275.9285104469687, 138.357751867269, -30.66479806614716, 2.506628277459239], r) * q
    / poly([-54.47609879822406, 161.5858368580409, -155.6989798598866, 66.80131188771972, -13.28068155288572, 1], r);
}

// Rain over the k months that end at month i. Null when a month is missing.
function total(series, k, i) {
  const at = i - monthIndex(series.start);
  if (at - k + 1 < 0 || at >= series.mm.length) return null;
  const part = series.mm.slice(at - k + 1, at + 1);
  return part.includes(null) ? null : part.reduce((s, v) => s + v, 0);
}

// Gamma fit (Thom's maximum likelihood estimate) for one calendar month over the baseline years. Dry totals are counted apart, because a gamma has no zero.
function fitMonth(series, k, month, cfg) {
  const sums = [];
  for (let y = cfg.baselineStart; y <= cfg.baselineEnd; y += 1) sums.push(total(series, k, y * 12 + month));
  const all = sums.filter((v) => v !== null);
  const wet = all.filter((v) => v >= cfg.dryMm);
  const [n, dry] = [all.length, all.length - wet.length];
  if (n < cfg.minYears) return { problem: `only ${n} complete baseline years, need ${cfg.minYears}` };
  const floor = (dry + 1) / (2 * (n + 1));
  const mean = wet.reduce((s, v) => s + v, 0) / (wet.length || 1);
  if (normalQuantile(floor) > -1 || (mean * wet.length) / n < cfg.minMeanMmPerMonth * k) return { dryTime: true };
  const spread = Math.log(mean) - wet.reduce((s, v) => s + Math.log(v), 0) / wet.length;
  if (!(spread > 1e-9)) return { problem: 'every baseline year has the same rain, so the record looks wrong' };
  const shape = (1 + Math.sqrt(1 + (4 * spread) / 3)) / (4 * spread);
  return { shape, scale: mean / shape, dryShare: dry / (n + 1), floor };
}

function indexFor(series, k, cfg) {
  const fits = new Map();
  return (i) => {
    const month = i % 12;
    if (!fits.has(month)) fits.set(month, fitMonth(series, k, month, cfg));
    const fit = fits.get(month);
    const mm = total(series, k, i);
    if (fit.shape === undefined || mm === null) return { spi: null, mm, ...fit };
    const p = mm < cfg.dryMm ? fit.floor : fit.dryShare + (1 - fit.dryShare) * gammaCdf(fit.shape, mm / fit.scale);
    return { spi: Math.max(-3, Math.min(3, round(normalQuantile(Math.max(1e-6, Math.min(1 - 1e-6, p))), 2))), mm };
  };
}

// WMO: a drought starts when the index, staying negative, reaches -1 and ends when it turns positive.
function assessScale(area, k, now, cfg) {
  const main = indexFor(area.era5, k, cfg);
  const { spi, mm, dryTime, problem } = main(now);
  const nasa = indexFor(area.nasa, k, cfg)(now).spi;
  // A dry season without a usable index inside the event does not end it.
  let [sum, worst, first] = [0, 0, now];
  for (let i = now; spi !== null; i -= 1) {
    const past = main(i);
    if (past.mm === null || (past.spi === null && !past.dryTime) || past.spi > 0) break;
    if (past.spi !== null) [sum, worst, first] = [sum - past.spi, Math.min(worst, past.spi), i];
  }
  const active = worst <= -1;
  return {
    months: k, spi, nasaSpi: nasa, totalMm: mm === null ? null : round(mm), dryTime: Boolean(dryTime), problem: problem ?? null, inDrought: active,
    severity: spi === null ? 0 : spi <= -2 ? 3 : spi <= -1.5 ? 2 : spi <= -1 ? 1 : 0,
    since: active ? monthName(first) : null, magnitude: active ? round(sum, 2) : null,
  };
}

// Percentile as in the NIST handbook, the method that USGS uses for well levels.
function percentile(sorted, p) {
  const at = p * (sorted.length + 1);
  const k = Math.floor(at);
  if (k < 1) return sorted[0];
  if (k >= sorted.length) return sorted.at(-1);
  return sorted[k - 1] + (at - k) * (sorted[k] - sorted[k - 1]);
}

// The newest reading against the same calendar month in other years. Depth grows downwards, so levels are negative depths.
function wellClass(wells, now, cfg) {
  const recent = wells.filter((w) => monthIndex(w.month) <= now).sort((a, b) => (a.month < b.month ? -1 : 1)).at(-1);
  if (!recent || now - monthIndex(recent.month) > cfg.wellMaxAgeMonths) return null;
  const others = wells.filter((w) => w.month < recent.month && w.month.slice(5) === recent.month.slice(5)).map((w) => -w.depthM).sort((a, b) => a - b);
  if (others.length < cfg.wellMinYears) return null;
  return -recent.depthM < percentile(others, 0.1) ? 'low' : -recent.depthM < percentile(others, 0.25) ? 'below' : 'ok';
}

function assess(area, now, cfg) {
  const base = { areaId: area.id, name: area.name, contact: area.contact, previousStage: area.previousStage };
  const scales = [3, 6, 12].map((k) => assessScale(area, k, now, cfg));
  const problems = [...new Set(scales.map((s) => (s.totalMm === null ? 'rain is missing in the last 12 months' : s.problem)).filter((p) => p !== null))];
  if (problems.length) {
    return { ...base, stage: area.previousStage, decision: 'blocked', well: null, wellRequest: false, reasons: problems, scales, line: `${area.name}: not assessed, ${problems.join('; ')}. The stage stays at ${STAGES[area.previousStage]}.` };
  }

  const [s3, s6, s12] = scales;
  const well = wellClass(area.wells, now, cfg);
  let stage = scales.some((s) => s.inDrought) ? 1 : 0;
  if (s12.inDrought || (s3.severity >= 2 && s6.severity >= 2)) stage = 2;
  if (s12.inDrought && s12.severity >= 2 && well === 'low') stage = 3;

  const reasons = [];
  for (const s of scales) {
    if (s.inDrought) reasons.push(`${s.months}-month rain has been in drought since ${s.since} (SPI ${s.spi}, magnitude ${s.magnitude})`);
    if (s.dryTime) reasons.push(`${s.months}-month rain is always low at this time of year, so its SPI is not used`);
  }
  const apart = scales.filter((s) => s.spi !== null && s.nasaSpi !== null && Math.abs(round(s.spi - s.nasaSpi, 2)) >= cfg.maxSourceGap);
  for (const s of apart) reasons.push(`the sources disagree on ${s.months}-month rain: SPI ${s.spi} from ERA5, ${s.nasaSpi} from NASA POWER`);
  if (stage > 0 && scales.every((s) => s.nasaSpi === null)) reasons.push('NASA POWER has no value, so the rain has no second source');
  if (well !== null && stage > 0) reasons.push(`the well is ${WELL[well]} for the month`);
  if (well === 'low' && !s12.inDrought) reasons.push('the well is much below normal without a 12-month rain drought, so check pumping before blaming the weather');

  const changed = stage !== area.previousStage;
  const decision = !changed ? 'hold' : Math.max(stage, area.previousStage) >= 2 || apart.length ? 'ask' : 'auto';
  const wellRequest = stage >= 2 && area.wellId !== '' && well === null;
  const spis = scales.map((s) => `SPI-${s.months} ${s.spi === null ? 'not used' : s.spi}`).join(', ');
  return { ...base, stage, decision, well, wellRequest, reasons, scales, line: `${area.name}: ${STAGES[stage]}${changed ? ` (was ${STAGES[area.previousStage]})` : ''}. ${spis}${well === null ? '' : `, well ${WELL[well]}`}.` };
}

module.exports = function run({ month, areas, settings }) {
  const results = areas.map((a) => assess(a, monthIndex(month), settings));
  const asks = results.filter((r) => r.decision === 'ask');
  return {
    month, areas: results,
    blocked: results.filter((r) => r.decision === 'blocked').map((r) => ({ areaId: r.areaId, name: r.name, title: `Drought data problem in ${r.name}, ${month}`, text: r.line })),
    wellRequests: results.filter((r) => r.wellRequest).map((r) => ({ areaId: r.areaId, name: r.name, title: `Measure the monitoring well in ${r.name}`, text: `${r.name} is at drought stage ${STAGES[r.stage]} and has no usable well reading for ${month}. Please measure depth to water and add it to the Wells tab.` })),
    question: asks.length ? `Drought stages for ${month} need your decision.\n\n${asks.map((r) => [r.line, ...r.reasons.map((x) => `- ${x}`)].join('\n')).join('\n\n')}\n\nPublish these changes?` : null,
  };
};
