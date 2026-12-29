'use strict';

const DAY = 86400000;
const SAFETY = ['thunder', 'gust', 'heat'];
const THUNDER = [95, 96, 97, 99]; // WMO weather codes
const hh = (h) => `${String(h).padStart(2, '0')}:00`;
const round = (n) => Math.round((n + Number.EPSILON) * 10) / 10;
const addDays = (date, n) => new Date(Date.parse(date) + n * DAY).toISOString().slice(0, 10);

// Forecast values of one working hour. Gusts and rain are stamped at the end of the hour they cover; the rest are
// readings at a moment, so both ends of the hour count. Returns null when any value is missing.
function hourOf(model, i) {
  const pick = (key, at) => model[key][at] ?? null;
  const values = { gust: pick('gust', i + 1), rain: pick('rain', i + 1), temp: [pick('temp', i), pick('temp', i + 1)], feels: [pick('feels', i), pick('feels', i + 1)],
    dew: [pick('dew', i), pick('dew', i + 1)], code: [pick('code', i), pick('code', i + 1)] };
  return Object.values(values).flat().includes(null) ? null : values;
}

// Every limit that one working hour breaks, as [kind, value, limit]. A limit left blank is not checked.
function breaches(v, limits) {
  const out = [];
  const spread = round(Math.min(v.temp[0] - v.dew[0], v.temp[1] - v.dew[1]));
  if (v.code.some((c) => THUNDER.includes(c))) out.push(['thunder', 0, 0]);
  if (limits.maxGustMs !== null && v.gust > limits.maxGustMs) out.push(['gust', v.gust, limits.maxGustMs]);
  if (limits.maxFeelsC !== null && Math.max(...v.feels) > limits.maxFeelsC) out.push(['heat', Math.max(...v.feels), limits.maxFeelsC]);
  if (limits.maxRainMm !== null && v.rain > limits.maxRainMm) out.push(['rain', v.rain, limits.maxRainMm]);
  if (limits.minTempC !== null && Math.min(...v.temp) < limits.minTempC) out.push(['cold', Math.min(...v.temp), limits.minTempC]);
  if (limits.minDewSpreadC !== null && spread < limits.minDewSpreadC) out.push(['dew', spread, limits.minDewSpreadC]);
  return out;
}

// Does the job fit if it starts at hour `start` (counted from local midnight today)? Each forecast model answers separately.
function assess(job, start) {
  const end = start + job.durationHours;
  const results = job.models.map((model) => {
    const found = [];
    let [gust, rain, known] = [0, 0, true];
    for (let i = start; i < end; i += 1) {
      const v = hourOf(model, i);
      if (!v) { known = false; continue; }
      gust = Math.max(gust, v.gust);
      rain += v.rain;
      for (const [kind, value, limit] of breaches(v, job.limits)) found.push({ kind, value, limit, hour: i % 24, model: model.name });
    }
    if (job.limits.maxRainMm !== null) for (let i = end; i < end + job.limits.dryHoursAfter; i += 1) {
      const wet = model.rain[i + 1] ?? null;
      if (wet === null) known = false;
      else if (wet > job.limits.maxRainMm) found.push({ kind: 'drying', value: wet, limit: job.limits.dryHoursAfter, hour: i % 24, model: model.name });
    }
    return { known, found, gust, rain };
  });
  const clear = results.filter((r) => !r.found.length).length;
  const state = !results.length || results.some((r) => !r.known) ? 'unknown' : clear === results.length ? 'clear' : clear ? 'split' : 'bad';
  return { state, found: results.flatMap((r) => r.found), gust: Math.max(0, ...results.map((r) => r.gust)), rain: round(Math.max(0, ...results.map((r) => r.rain))) };
}

// The clear start nearest to the planned hour on one day. A tie goes to the earlier start.
function bestStart(job, day, from) {
  let best = null;
  for (let h = Math.max(job.earliest, from); h + job.durationHours <= job.latest; h += 1) {
    if (assess(job, day * 24 + h).state === 'clear' && (best === null || Math.abs(h - job.hour) < Math.abs(best - job.hour))) best = h;
  }
  return best;
}

// One line for each kind of problem, with its worst hour and the models that show it.
function explain(found, models) {
  const worse = { cold: (a, b) => a < b, dew: (a, b) => a < b };
  return ['thunder', 'gust', 'heat', 'rain', 'cold', 'dew', 'drying'].flatMap((kind) => {
    const all = found.filter((f) => f.kind === kind);
    if (!all.length) return [];
    const w = all.reduce((a, b) => ((worse[kind] ?? ((x, y) => x > y))(b.value, a.value) ? b : a));
    const names = models.map((m) => m.name).filter((n) => all.some((f) => f.model === n));
    const text = { thunder: `thunder around ${hh(w.hour)}`, gust: `gusts of ${w.value} m/s from ${hh(w.hour)} (limit ${w.limit})`, heat: `feels like ${w.value} °C around ${hh(w.hour)} (limit ${w.limit})`,
      rain: `${w.value} mm of rain from ${hh(w.hour)} (limit ${w.limit} mm an hour)`, cold: `${w.value} °C around ${hh(w.hour)} (needs ${w.limit})`,
      dew: `only ${w.value} °C above the dew point around ${hh(w.hour)} (needs ${w.limit})`, drying: `${w.value} mm of rain from ${hh(w.hour)}, inside the ${w.limit} dry hours needed after finishing` }[kind];
    return [`${text}, ${names.length === models.length ? 'in every forecast' : `only in ${names.join(' and ')}`}`];
  });
}

function decide(job, settings) {
  const day = Math.round((Date.parse(job.date) - Date.parse(job.localNow.slice(0, 10))) / DAY);
  const nowHour = Number(job.localNow.slice(11, 13)) + Number(job.localNow.slice(14, 16)) / 60;
  const start = day * 24 + job.hour;
  if (start <= nowHour) return null; // already under way
  const base = { toDate: job.date, toHour: job.hour, reasons: [], gust: null, rain: null };
  if (!job.limits) return { ...base, outcome: 'check', reasons: [`no weather limits are set for ${job.task}`] };
  const plan = assess(job, start);
  const seen = { ...base, gust: plan.gust, rain: plan.rain, reasons: explain(plan.found, job.models), safety: plan.found.some((f) => SAFETY.includes(f.kind)) };
  if (plan.state === 'unknown') return { ...base, outcome: 'check', reasons: ['the forecast has gaps in the hours of this job'] };
  if (plan.state === 'clear') return { ...seen, outcome: 'go' };
  if (plan.state === 'split' && start - nowHour > settings.finalHours) return { ...seen, outcome: 'watch' };

  const sameDay = bestStart(job, day, Math.ceil(nowHour + settings.noticeHours) - day * 24);
  if (sameDay !== null) return { ...seen, outcome: 'move', toHour: sameDay };
  const days = Math.floor(Math.min(...job.models.map((m) => m.gust.length)) / 24);
  for (let d = day + 1; d < days; d += 1) {
    const date = addDays(job.date, d - day);
    if (!settings.workDays.includes(new Date(date).getUTCDay()) || job.crewBusy.includes(date)) continue;
    const hour = bestStart(job, d, 0);
    if (hour !== null) return { ...seen, outcome: 'postpone', toDate: date, toHour: hour };
  }
  return { ...seen, outcome: 'postpone', toDate: null, toHour: null };
}

function describe(job, d) {
  const [plan, end] = [`${job.date} ${hh(job.hour)}`, hh(job.hour + job.durationHours)];
  const target = d.toDate ? `${d.toDate} ${hh(d.toHour)}` : null;
  const why = d.reasons.map((r) => `- ${r}`).join('\n');
  const stop = 'This is a forecast, not a measurement. Stop if conditions on site pass your limits, and for 30 minutes after any thunder.';
  const title = `${job.task} at ${job.site}`;
  if (d.outcome === 'go') return { subject: `Go: ${title}, ${plan}`, board: `GO ${title}, ${plan}`,
    text: `Hello ${job.crew},\n\nBoth forecasts are clear for ${title} on ${plan} to ${end}.\nHighest gust ${d.gust} m/s, total rain ${d.rain} mm in the worse forecast.\n\n${stop}` };
  if (d.outcome === 'watch') return { subject: `Not confirmed: ${title}, ${plan}`, board: `WAIT ${title}, ${plan}: ${d.reasons.join('; ')}`,
    text: `Hello ${job.crew},\n\nThe forecasts disagree about ${title} on ${plan} to ${end}:\n${why}\n\nPrepare, but do not travel until the next check confirms it.` };
  if (d.outcome === 'check') return { subject: '', board: `CHECK ${title}, ${plan}: ${d.reasons.join('; ')}`, text: `${title} on ${plan} has no weather call, because ${d.reasons.join(' and ')}. Please decide by hand.` };
  return { subject: target ? `New time: ${title}, ${target}` : `On hold: ${title}`, board: `CHANGE ${title}, ${plan} to ${target ?? 'on hold'}: ${d.reasons.join('; ')}`,
    text: `Hello ${job.crew},\n\n${title} on ${plan} is off:\n${why}\n\n${target ? `The new start is ${target}. You will get a weather call for it.` : 'No later slot in the forecast works. The office will call you with a new date.'}` };
}

module.exports = function run({ jobs, settings }) {
  const calls = jobs.flatMap((job) => {
    const d = decide(job, settings);
    if (!d) return [];
    const change = d.outcome === 'move' || d.outcome === 'postpone';
    const samePlan = (p) => p !== null && p.date === job.date && p.hour === job.hour;
    const told = samePlan(job.lastTold) ? job.lastTold.outcome : null;
    const refused = change && samePlan(job.refused) && job.refused.toDate === d.toDate && job.refused.toHour === d.toHour;
    const route = refused || (!change && d.outcome !== 'check' && told === d.outcome) ? 'quiet' : change ? 'change' : d.outcome;
    const hold = route === 'change' && ['go', 'watch'].includes(told);
    const words = describe(job, d);
    return [{ jobId: job.id, crew: job.crew, crewEmail: job.crewEmail, crewPhone: job.crewPhone, supplierEmail: job.supplierEmail, site: job.site, task: job.task, route, outcome: d.outcome,
      date: job.date, hour: job.hour, toDate: d.toDate, toHour: d.toHour, safety: d.safety ?? false, hold, reasons: d.reasons, subject: words.subject, text: words.text, board: words.board,
      sms: hold ? `HOLD: ${job.task} at ${job.site}, ${job.date} ${hh(job.hour)}. ${d.reasons[0]}. Do not start until the office calls.` : '',
      supplierText: change && job.supplierEmail ? `Please ${d.toDate ? `move the delivery for ${job.site} from ${job.date} to ${d.toDate}, for a start at ${hh(d.toHour)}` : `hold the delivery for ${job.site} on ${job.date}. We will call with a new date`}. The weather does not allow the work as planned.` : '' }];
  });
  const changes = calls.filter((c) => c.route === 'change');
  const question = changes.length ? [`${changes.length} job(s) cannot run as planned. Approve all of these changes?`,
    ...changes.map((c) => `\n*${c.site}*, ${c.task}, ${c.crew}${c.safety ? ' (safety)' : ''}\n${c.date} ${hh(c.hour)} to ${c.toDate ? `${c.toDate} ${hh(c.toHour)}` : 'on hold, no slot in the forecast'}${c.supplierEmail ? ', supplier will be told' : ''}\n${c.reasons.map((r) => `- ${r}`).join('\n')}`)].join('\n') : '';
  return { calls, changes: changes.length, question, board: calls.length ? ['Weather calls', ...calls.map((c) => `- ${c.board}`)].join('\n') : 'Weather calls: every job in the list has already started.' };
};
