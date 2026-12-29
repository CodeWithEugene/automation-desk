'use strict';

const HOUR = 3600000;
const SEVERITY = { microbial: 0, acute: 0, health: 1, operational: 2 };
const NAMES = ['urgent', 'health', 'operational', 'clean'];
const round = (n) => Math.round((n + Number.EPSILON) * 100) / 100;
const low = (t) => String(t ?? '').trim().toLowerCase().replaceAll('µ', 'u').replaceAll('μ', 'u');

// The value in the limit's unit, or null when the units cannot be compared.
function convert(value, from, to) {
  const [a, b] = [low(from), low(to)];
  if (a === b) return value;
  if (a === 'ug/l' && b === 'mg/l') return value / 1000;
  if (a === 'mg/l' && b === 'ug/l') return value * 1000;
  return null;
}

module.exports = function run({ now, report, point, limits, history, incidents, settings }) {
  const empty = { severity: 'clean', route: 3, findings: [], rows: [], toOpen: [], repeats: [], toClose: [], questions: [], advisory: null };
  if (settings.processed) return { ...empty, duplicate: true, summary: `Report ${report.id} was already processed.` };

  const limitFor = (name) => limits.find((l) => [l.parameter, ...l.aliases].some((a) => low(a) === low(name)));
  const age = (Date.parse(report.receivedAt) - Date.parse(report.sampledAt)) / HOUR;
  const findings = [], questions = [], groups = new Map();
  const add = (limit, parameter, status, value, unit, text) => findings.push({ parameter, status, severity: limit ? limit.severity : null, value, unit, text });

  for (const r of report.results) {
    const limit = limitFor(r.parameter);
    if (!limit) { add(null, r.parameter, 'unknown', r.value, r.unit, `${r.parameter}: no limit is configured`); continue; }
    const name = limit.parameter;
    if (typeof r.value !== 'number' || r.value < 0) { add(limit, name, 'invalid', r.value, r.unit, `${name}: the value is missing or negative`); continue; }
    const value = convert(r.value, r.unit, limit.unit);
    if (value === null) { add(limit, name, 'unit', r.value, r.unit, `${name}: unit ${r.unit} cannot be compared with ${limit.unit}`); continue; }
    const shown = `${name}: ${r.below ? '<' : ''}${value} ${limit.unit}`;
    const tooOld = limit.maxAgeHours > 0 && age > limit.maxAgeHours;
    if (r.below) {
      // A non-detect only clears a sample if the method could have seen the limit.
      if (limit.max !== null && value > limit.max) add(limit, name, 'inconclusive', value, limit.unit, `${shown}, but the detection limit is above the limit of ${limit.max}`);
      else if (tooOld) add(limit, name, 'stale', value, limit.unit, `${shown}, analysed ${Math.floor(age)} hours after sampling; a clean result this old does not count`);
      else add(limit, name, 'ok', value, limit.unit, shown);
      continue;
    }
    const over = limit.max !== null && value > limit.max;
    const under = limit.min !== null && value < limit.min;
    if (limit.group) groups.set(limit.group, [...(groups.get(limit.group) ?? []), { limit, value }]);
    if (over || under) {
      // A detection in an old sample is still a warning. Only a clean result expires.
      const odd = over && limit.max > 0 && value > limit.max * 1000 ? '. Check the units with the lab' : '';
      add(limit, name, 'exceed', value, limit.unit, `${shown} is ${over ? `above the limit of ${limit.max}` : `below the minimum of ${limit.min}`}${odd}`);
    } else if (tooOld) add(limit, name, 'stale', value, limit.unit, `${shown}, analysed ${Math.floor(age)} hours after sampling; a clean result this old does not count`);
    else add(limit, name, 'ok', value, limit.unit, shown);
  }

  // Substances that add up: the ratios to their own limits must not total more than 1.
  for (const [group, members] of groups) {
    const total = members.reduce((s, m) => s + m.value / m.limit.max, 0);
    if (members.length > 1 && total > 1 && members.every((m) => m.value <= m.limit.max)) {
      const worst = Math.min(...members.map((m) => SEVERITY[m.limit.severity]));
      findings.push({ parameter: group, status: 'exceed', severity: NAMES[worst] === 'urgent' ? 'acute' : NAMES[worst], value: round(total), unit: 'ratio', text: `${group}: the ratios to the limits add to ${round(total)}, above 1` });
    }
  }

  if (!point) questions.push(`Sampling point ${report.pointId} is not in the register`);
  questions.push(...findings.filter((f) => ['unknown', 'unit', 'invalid', 'stale', 'inconclusive'].includes(f.status)).map((f) => f.text));
  const exceeded = findings.filter((f) => f.status === 'exceed');
  const route = exceeded.length ? Math.min(...exceeded.map((f) => SEVERITY[f.severity])) : 3;
  const where = point ? point.name : report.pointId;

  const toOpen = [], repeats = [], toClose = [];
  for (const f of exceeded) {
    const open = incidents.find((i) => i.parameter === f.parameter);
    if (open) repeats.push({ incidentId: open.incidentId, parameter: f.parameter, text: f.text });
    else {
      const hours = SEVERITY[f.severity] === 0 ? settings.urgentResampleHours : settings.resampleHours;
      toOpen.push({ incidentId: `${report.pointId}:${f.parameter}:${report.id}`, pointId: report.pointId, parameter: f.parameter, severity: f.severity,
        dueAt: new Date(Date.parse(now) + hours * HOUR).toISOString(), detail: f.text });
    }
  }
  // An incident closes only after enough clean samples in a row, this one included.
  for (const i of incidents) {
    const mine = findings.filter((f) => f.parameter === i.parameter);
    if (!mine.length || mine.some((f) => f.status !== 'ok')) continue;
    const earlier = history.filter((h) => h.parameter === i.parameter && Date.parse(h.sampledAt) > Date.parse(i.openedAt) && Date.parse(h.sampledAt) < Date.parse(report.sampledAt))
      .sort((a, b) => Date.parse(b.sampledAt) - Date.parse(a.sampledAt)).slice(0, settings.cleanToClose - 1);
    if (earlier.length === settings.cleanToClose - 1 && earlier.every((h) => h.status === 'ok')) toClose.push({ incidentId: i.incidentId, pointId: report.pointId, parameter: i.parameter });
  }

  // A notice to the public is drafted only for water people drink, never for a raw source.
  const urgent = exceeded.filter((f) => SEVERITY[f.severity] === 0);
  const advisory = urgent.length && point && point.type !== 'source'
    ? `Water advisory for ${where}: a test on ${report.sampledAt.slice(0, 10)} found a problem (${urgent.map((f) => f.parameter).join(', ')}). Until we confirm it is safe, do not drink this water or use it for infant feed. Boiling does not remove nitrate. We will send an update after resampling.`
    : null;
  const rows = findings.filter((f) => f.unit !== 'ratio').map((f) => ({ reportId: report.id, pointId: report.pointId, parameter: f.parameter, value: f.value, unit: f.unit, status: f.status, sampledAt: report.sampledAt, loggedAt: now }));
  const summary = [`${where}, report ${report.id}: ${NAMES[route]}`, ...exceeded.map((f) => `• ${f.text}`), ...(repeats.length ? [`Already open: ${repeats.map((r) => r.parameter).join(', ')}`] : [])].join('\n');
  return { severity: NAMES[route], route, duplicate: false, findings, rows, toOpen, repeats, toClose, questions, advisory, summary };
};
