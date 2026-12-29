'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const monthIndex = (m) => Number(m.slice(0, 4)) * 12 + Number(m.slice(5, 7));
const sum = (list, f) => list.reduce((s, x) => s + f(x), 0);

// Saxton and Rawls (2006): water held at field capacity and wilting point, from soil texture.
function waterContent({ clayPct, sandPct, organicCarbonPct }) {
  const [s, c, om] = [sandPct / 100, clayPct / 100, organicCarbonPct * 1.724];
  const w = -0.024 * s + 0.487 * c + 0.006 * om + 0.005 * s * om - 0.013 * c * om + 0.068 * s * c + 0.031;
  const f = -0.251 * s + 0.195 * c + 0.011 * om + 0.006 * s * om - 0.027 * c * om + 0.452 * s * c + 0.299;
  return { fieldCapacity: f + 1.283 * f * f - 0.374 * f - 0.015, wiltingPoint: w + 0.14 * w - 0.02 };
}

// Values from the zone table win. SoilGrids fills the gaps.
function soilOf(zone) {
  if (zone.fieldCapacity !== null && zone.wiltingPoint !== null) return { fieldCapacity: zone.fieldCapacity, wiltingPoint: zone.wiltingPoint, soilSource: 'zone table' };
  return zone.soil ? { ...waterContent(zone.soil), soilSource: 'SoilGrids' } : null;
}

function checkZone(zone, soil, rows) {
  const issues = [];
  if (!(zone.areaKm2 > 0)) issues.push('area must be above 0');
  if (!(zone.rootDepthM > 0)) issues.push('root depth must be above 0');
  if (!soil) issues.push('no soil values in the zone table or SoilGrids');
  else if (!(soil.fieldCapacity > soil.wiltingPoint)) issues.push('field capacity must exceed wilting point');
  if (rows.length < 12) issues.push(`only ${rows.length} months of climate data, need 12`);
  rows.forEach((r, i) => {
    if (i > 0 && monthIndex(r.month) !== monthIndex(rows[i - 1].month) + 1) issues.push(`gap or duplicate before ${r.month}`);
    if (r.precipMm === null || r.precipMm < 0) issues.push(`invalid rainfall in ${r.month}`);
    if (r.petMm === null || r.petMm < 0 || r.petMm > 500) issues.push(`evapotranspiration outside 0-500 mm in ${r.month}`);
  });
  return issues.map((problem) => ({ zoneId: zone.id, problem }));
}

// Thornthwaite-Mather monthly soil water balance. Returns recharge in mm per year.
function recharge(capacity, rows, start, petFactor = 1) {
  let storage = capacity * start;
  let total = 0;
  for (const { precipMm, petMm } of rows) {
    const surplus = precipMm - petMm * petFactor;
    if (surplus >= 0) {
      total += Math.max(0, storage + surplus - capacity);
      storage = Math.min(capacity, storage + surplus);
    } else storage *= Math.exp(surplus / capacity);
  }
  return (total / rows.length) * 12;
}

module.exports = function run({ period, previous, zones, climate, settings }) {
  const parts = zones.map((zone) => ({ zone, soil: soilOf(zone), rows: climate.filter((r) => r.zoneId === zone.id).sort((a, b) => (a.month < b.month ? -1 : 1)) }));
  const issues = zones.length ? parts.flatMap((p) => checkZone(p.zone, p.soil, p.rows)) : [{ zoneId: null, problem: 'no zones supplied' }];
  if (issues.length) {
    return { status: 'blocked', period, meanAnnualRechargeMm: null, lowMm: null, highMm: null, rows: [], reasons: [], issues,
      message: `Recharge run for ${period} is blocked. ${issues.map((i) => `${i.zoneId ?? 'input'}: ${i.problem}`).join('; ')}` };
  }

  const reasons = [];
  const start = settings.initialStorageFraction;
  const results = parts.map(({ zone, soil, rows }) => {
    const capacity = (soil.fieldCapacity - soil.wiltingPoint) * zone.rootDepthM * 1000;
    const rain = sum(rows, (r) => r.precipMm);
    if (rows.some((r) => r.nasaPrecipMm === null)) reasons.push(`${zone.id}: NASA rainfall is incomplete, so rainfall has no cross-check`);
    else if (rain > 0) {
      const gap = round((sum(rows, (r) => r.nasaPrecipMm) / rain - 1) * 100, 0);
      if (Math.abs(gap) > settings.maxSourceGapPct) reasons.push(`${zone.id}: NASA rainfall differs from Open-Meteo by ${gap}% (limit ${settings.maxSourceGapPct}%)`);
    }
    return { zone, soil, capacity, rain, main: recharge(capacity, rows, start), low: recharge(capacity, rows, start, 1.1), high: recharge(capacity, rows, start, 0.9) };
  });
  const area = sum(results, (r) => r.zone.areaKm2);
  const mean = (key) => round(sum(results, (r) => r[key] * r.zone.areaKm2) / area);
  const [meanAnnualRechargeMm, lowMm, highMm] = [mean('main'), mean('low'), mean('high')];

  if (previous && previous.meanAnnualRechargeMm > 0) {
    const change = round((meanAnnualRechargeMm / previous.meanAnnualRechargeMm - 1) * 100, 0);
    if (Math.abs(change) > settings.maxChangePct) reasons.push(`The mean moved ${change}% since ${previous.period} (limit ${settings.maxChangePct}%)`);
  }
  return {
    status: reasons.length ? 'review' : 'ok', period, meanAnnualRechargeMm, lowMm, highMm,
    rows: results.map((r) => ({ period, zone: r.zone.id, areaKm2: r.zone.areaKm2, rainfallMm: round(r.rain), capacityMm: round(r.capacity), soilSource: r.soil.soilSource, annualRechargeMm: round(r.main), basinMeanMm: meanAnnualRechargeMm })),
    reasons, issues: [],
    message: `Mean annual recharge for ${period} is ${meanAnnualRechargeMm} mm (${lowMm} to ${highMm} mm if evapotranspiration is off by 10%), over ${round(area)} km2 in ${results.length} zone(s).`,
  };
};
