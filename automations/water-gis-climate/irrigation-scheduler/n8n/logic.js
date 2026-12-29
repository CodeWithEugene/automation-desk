'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const clamp = (n, low, high) => Math.min(high, Math.max(low, n));
const DAY = 86400000;
const plus = (day, n) => new Date(Date.parse(day) + n * DAY).toISOString().slice(0, 10);
const daysBetween = (a, b) => (Date.parse(a) - Date.parse(b)) / DAY;
const totalWater = (b) => round((b.fieldCapacity - b.wiltingPoint) * b.rootDepthM * 1000, 6);
const M3_PER_MM_HA = 10; // 1 mm of water on 1 hectare

// Crop coefficient from the four growth stages of FAO-56. Null before sowing and after harvest.
function cropFactor(b, day) {
  const age = daysBetween(day, b.sownOn);
  const [dev, mid, late, end] = [b.daysIni, b.daysIni + b.daysDev, b.daysIni + b.daysDev + b.daysMid, b.daysIni + b.daysDev + b.daysMid + b.daysLate];
  if (age < 0 || age > end) return null;
  if (age < dev) return b.kcIni;
  if (age < mid) return b.kcIni + ((age - dev) / b.daysDev) * (b.kcMid - b.kcIni);
  if (age < late) return b.kcMid;
  return b.kcMid + ((age - late) / b.daysLate) * (b.kcEnd - b.kcMid);
}

// How far the root zone may dry out before the crop suffers. Less on days with high demand.
const allowed = (b, demand) => clamp(b.depletionFraction + 0.04 * (5 - demand), 0.1, 0.8) * totalWater(b);

// What the meter says happened since the last run, compared with what was ordered.
function checkDelivery(b, leakM3) {
  const flow = b.meterM3 === null || b.lastMeterM3 === null ? null : round(b.meterM3 - b.lastMeterM3);
  if (flow === null || flow < 0) return { delivered: b.orderedM3, fault: `gave no usable meter reading. The ordered ${b.orderedM3} m3 are assumed`, urgent: false };
  if (b.orderedM3 === 0) return flow > leakM3 ? { delivered: flow, fault: `used ${flow} m3 without an order. A valve may be stuck open or a pipe broken`, urgent: true } : { delivered: flow };
  if (flow > b.orderedM3 * 1.25) return { delivered: flow, fault: `used ${flow} m3 although ${b.orderedM3} m3 were ordered. The valve may not close`, urgent: true };
  if (flow < b.orderedM3 * 0.8) return { delivered: flow, fault: `got ${flow} m3 of the ${b.orderedM3} m3 ordered. Check the pump, filter and valve`, urgent: false };
  return { delivered: flow };
}

module.exports = function run({ today, blocks, weather, gauge, usedM3, settings }) {
  const yesterday = plus(today, -1);
  const sky = new Map(weather.map((w) => [w.day, { ...w, rainMm: gauge.find((g) => g.day === w.day)?.rainMm ?? w.rainMm }]));
  const known = (day) => { const w = sky.get(day); return Boolean(w) && w.et0Mm !== null && w.rainMm !== null; };
  const missing = new Set(), faults = [], ledger = [], soilChecks = [], needs = [], lines = [];
  let used = usedM3;

  const plans = blocks.map((b) => {
    const kc = cropFactor(b, today);
    const gap = b.ledgerDay === null ? null : daysBetween(yesterday, b.ledgerDay);
    return { b, kc, stale: gap === null || gap > 7, gap };
  });
  for (const { b, kc, stale, gap } of plans) if (kc !== null && !stale) for (let i = 0; i <= gap; i += 1) if (!known(plus(today, -i))) missing.add(plus(today, -i));
  if (missing.size) {
    return { problem: `No irrigation plan for ${today}. Weather is missing for ${[...missing].sort().join(', ')}.`, mode: 'none', orders: [], faults, ledger, soilCheckText: '', question: '', report: '', blocks: [] };
  }

  const { et0Mm: et0Today, rainMm: rainToday, rainChancePct: chance } = { et0Mm: 0, rainMm: 0, ...sky.get(today), rainChancePct: sky.get(today)?.rainChancePct ?? 0 };
  const wetAhead = [0, 1, 2, 3].some((i) => (sky.get(plus(today, i))?.rainChancePct ?? 0) >= 50);
  const table = plans.map(({ b, kc, stale, gap }) => {
    const row = (status, more = {}) => ({ id: b.id, status, depletionMm: null, limitMm: null, ...more });
    const say = (text) => lines.push(`- ${b.name} (${b.crop}): ${text}`);
    if (kc === null) { say('no crop in the ground.'); return row('idle'); }
    if (stale) {
      soilChecks.push(`${b.name}: ${gap === null ? 'no soil balance yet' : `the last soil balance is ${gap} days old`}`);
      say('needs a soil check first.');
      return row('measure');
    }

    const water = gap > 0 ? checkDelivery(b, settings.leakM3) : { delivered: 0 };
    if (yesterday.slice(0, 7) === today.slice(0, 7)) used += water.delivered; // the permit counts per month
    if (water.fault) faults.push({ blockId: b.id, urgent: water.urgent, title: `Irrigation fault in ${b.name}`, text: `${b.name} ${water.fault}.` });

    const total = totalWater(b);
    let dry = b.depletionMm;
    for (let i = gap; i >= 1; i -= 1) {
      const w = sky.get(plus(today, -i));
      const demand = (cropFactor(b, w.day) ?? b.kcIni) * w.et0Mm;
      const limit = allowed(b, demand);
      const stress = dry > limit ? (total - dry) / (total - limit) : 1;
      const rain = w.rainMm < 0.2 * w.et0Mm ? 0 : w.rainMm; // a light shower evaporates
      const irrigation = i === gap ? (water.delivered / (b.areaHa * M3_PER_MM_HA)) * b.efficiency : 0;
      dry = clamp(dry + stress * demand - rain - irrigation, 0, total);
    }
    dry = round(dry);
    if (gap > 0) ledger.push({ blockId: b.id, day: yesterday, depletionMm: dry, deliveredM3: water.delivered, meterM3: b.meterM3 ?? b.lastMeterM3 });

    const demand = kc * et0Today, limit = round(allowed(b, demand)), sums = { depletionMm: dry, limitMm: limit };
    const facts = `${dry} mm below full, limit ${limit} mm`;
    const sensed = b.moisturePct === null ? null : round(clamp((b.fieldCapacity - b.moisturePct / 100) * b.rootDepthM * 1000, 0, total));
    if (sensed !== null && Math.abs(sensed - dry) > total * 0.25) {
      soilChecks.push(`${b.name}: the balance says ${dry} mm below full, the sensor says ${sensed} mm`);
      say(`${facts}. The soil sensor disagrees, so it is not watered.`);
      return row('measure', sums);
    }
    if (water.urgent) { say(`${facts}. On hold until the valve is checked.`); return row('hold', sums); }
    if (dry + demand <= limit) { say(`${facts}. Enough water.`); return row('ok', sums); }
    const rain = chance >= 70 && rainToday >= 0.2 * et0Today ? rainToday * 0.5 : 0; // half, because forecasts overshoot
    if (rain > 0 && dry + demand - rain <= limit && dry <= limit * 1.1) { say(`${facts}. Rain is likely today, so it waits a day.`); return row('wait', sums); }
    const net = dry - (wetAhead ? total * 0.1 : 0); // room for rain
    if (net <= 0) { say(`${facts}. Too little room for water.`); return row('ok', sums); }
    const perHour = b.rateMmPerHour * b.areaHa * M3_PER_MM_HA;
    const minutes = Math.ceil(round((net / b.efficiency / b.rateMmPerHour) * 60, 6));
    needs.push({ b, minutes, perHour, facts, urgency: dry / limit });
    return row('water', sums);
  });

  // One pump, one permit. Blocks in a sensitive stage come first, then the driest.
  needs.sort((x, y) => Number(y.b.critical) - Number(x.b.critical) || y.urgency - x.urgency || (x.b.id < y.b.id ? -1 : 1));
  const orders = [], shortages = [];
  let pump = settings.pumpHours * 60, permit = settings.monthlyPermitM3 - used, startAfter = 0;
  for (const { b, minutes, perHour, facts } of needs) {
    const possible = Math.min(minutes, pump, Math.max(0, Math.floor((permit / perHour) * 60)));
    const given = possible === minutes || possible >= settings.minRunMinutes ? possible : 0;
    const volumeM3 = round((given / 60) * perHour);
    if (given < minutes) {
      table.find((r) => r.id === b.id).status = given ? 'partial' : 'postponed';
      shortages.push(`${b.name} gets ${given} of ${minutes} minutes, because the ${pump <= (permit / perHour) * 60 ? 'pump has no time left' : 'monthly permit is nearly used'}`);
    }
    lines.push(`- ${b.name} (${b.crop}): ${facts}. ${given ? `Water for ${given} minutes, ${volumeM3} m3.` : 'Postponed.'}`);
    if (!given) continue;
    orders.push({ blockId: b.id, day: today, name: b.name, script: b.script, meterEntity: b.meterEntity, meterM3: b.meterM3, minutes: given, startAfter, volumeM3, expectedM3: round(perHour / 4) });
    pump -= given; permit -= volumeM3; startAfter += given;
  }
  const volume = round(orders.reduce((s, o) => s + o.volumeM3, 0));
  const mode = !orders.length ? 'none' : shortages.length || volume > settings.autoM3 ? 'ask' : 'auto';
  const report = [`Irrigation ${today}. Water demand ${et0Today ?? 0} mm, rain chance ${chance}%.`, ...lines, `Permit: ${round(used)} of ${settings.monthlyPermitM3} m3 used this month before today.`, ...shortages.map((t) => `Short: ${t}.`)].join('\n');
  return { problem: '', mode, orders, faults, ledger, blocks: table, report,
    soilCheckText: soilChecks.length ? `:test_tube: Please measure soil moisture and enter it in the ledger.\n${soilChecks.map((t) => `- ${t}`).join('\n')}` : '',
    question: mode === 'ask' ? `${report}\n\nStart ${orders.length} block(s) with ${volume} m3 in total?` : '' };
};
