'use strict';

const HOUR = 3600000;
// Upper PM2.5 limits (ug/m3) and AQI bounds of the six US AQI categories, 2024 table.
const BANDS = [[0, 9, 0, 50], [9.1, 35.4, 51, 100], [35.5, 55.4, 101, 150], [55.5, 125.4, 151, 200], [125.5, 225.4, 201, 300], [225.5, 325.4, 301, 500]];
const NAMES = ['Good', 'Moderate', 'Unhealthy for sensitive groups', 'Unhealthy', 'Very unhealthy', 'Hazardous'];
const ADVICE = ['', '', 'Keep sensitive people to light, short outdoor activity.', 'Move outdoor activity indoors where you can. Sensitive people stay in.',
  'Cancel outdoor activity. Close windows and run filtration.', 'Everyone stays indoors. Stop outdoor work that can wait.'];

const truncate = (v) => Math.floor(v * 10 + 1e-9) / 10;
const levelOf = (v) => { const i = BANDS.findIndex((b) => v <= b[1]); return i === -1 ? 5 : i; };
const aqiOf = (v) => { const [lo, hi, a, b] = BANDS[levelOf(v)]; return Math.round(((b - a) / (hi - lo)) * (v - lo) + a); };

// US EPA NowCast over hourly values; hours[0] is the newest complete hour, null where missing.
function nowcast(hours) {
  if (hours.slice(0, 3).filter((v) => v !== null).length < 2) return null;
  const known = hours.filter((v) => v !== null);
  const max = Math.max(...known), min = Math.min(...known);
  const weight = max > 0 ? Math.max(0.5, min / max) : 1;
  let factor = 1, top = 0, bottom = 0;
  for (const v of hours) {
    if (v !== null) { top += v * factor; bottom += factor; }
    factor *= weight;
  }
  return truncate(top / bottom);
}

// A sensor that repeats one figure for hours, or reports the impossible, is not evidence.
function clean(hours, stuckHours) {
  const values = hours.map((v) => (v === null || v < 0 || v > 1000 ? null : v));
  const recent = values.slice(0, stuckHours);
  const stuck = recent.length === stuckHours && recent.every((v) => v !== null && v === recent[0]) && recent[0] > 0;
  return { values: stuck ? values.map(() => null) : values, stuck };
}

module.exports = function run({ now, sites, settings }) {
  const at = Date.parse(now);
  const since = (t) => (t ? (at - Date.parse(t)) / HOUR : Infinity);
  const results = [], messages = [], states = [], sms = [];

  for (const site of sites) {
    const prev = site.previous ?? { alerted: 0, below: 0, sentAt: null, headsUpAt: null, dataDown: false };
    const next = { siteId: site.id, alerted: prev.alerted, below: prev.below, sentAt: prev.sentAt, headsUpAt: prev.headsUpAt, dataDown: false, updatedAt: now };
    const monitor = clean(site.monitor, settings.stuckHours);
    const measured = nowcast(monitor.values), modelled = nowcast(site.model);
    const value = measured ?? modelled;
    const source = measured !== null ? 'monitor' : 'model';
    const trigger = site.sensitive ? 2 : 3;
    const say = (route, kind, text) => messages.push({ route, kind, siteId: site.id, site: site.name, channel: site.channel, email: site.email, text });

    if (value === null) {
      next.dataDown = true;
      if (!prev.dataDown) say(3, 'nodata', `${site.name}: no usable air data from the monitor or the model. Judge conditions on site.`);
      results.push({ siteId: site.id, value: null, level: null, source: null });
      states.push(next);
      continue;
    }
    const level = levelOf(value);
    const notes = [];
    if (source === 'model') notes.push(monitor.stuck ? 'monitor stuck, model estimate' : 'model estimate, no recent monitor data');
    else if (modelled !== null && Math.abs(levelOf(modelled) - level) >= 2) notes.push(`model disagrees: ${NAMES[levelOf(modelled)]}`);
    const reading = `PM2.5 NowCast ${value} µg/m³, AQI ${aqiOf(value)}, ${NAMES[level]}${notes.length ? ` (${notes.join('; ')})` : ''}`;

    if (level >= trigger) {
      next.below = 0;
      const worse = level > prev.alerted;
      if (worse || since(prev.sentAt) >= settings.reminderHours) {
        next.alerted = Math.max(level, prev.alerted);
        next.sentAt = now;
        const route = level >= 4 && worse ? 1 : 0;
        say(route, worse ? 'alert' : 'reminder', `${worse ? '' : 'Still: '}${site.name}: ${reading}. ${ADVICE[level]}`);
        if (route === 1 && site.phone) sms.push({ phone: site.phone, text: `${site.name}: air is ${NAMES[level].toLowerCase()} (AQI ${aqiOf(value)}). ${ADVICE[level]}` });
      }
    } else if (prev.alerted > 0) {
      // Several calm hours in a row before standing down, so the message does not flap.
      next.below = prev.below + 1;
      if (next.below >= settings.clearHours) {
        next.alerted = 0;
        next.below = 0;
        say(2, 'clear', `${site.name}: air has stayed below the action level for ${settings.clearHours} checks. ${reading}. Normal activity can resume.`);
      }
    } else {
      const ahead = site.forecast.findIndex((v) => v !== null && levelOf(truncate(v)) >= trigger);
      if (ahead !== -1 && since(prev.headsUpAt) >= settings.headsUpHours) {
        next.headsUpAt = now;
        say(0, 'headsup', `${site.name}: now ${NAMES[level]}. The model expects ${NAMES[levelOf(truncate(site.forecast[ahead]))]} in about ${ahead + 1} hour(s). Plan an indoor option.`);
      }
    }
    results.push({ siteId: site.id, value, level, source });
    states.push(next);
  }
  messages.sort((a, b) => a.route - b.route);
  return { results, messages, states, sms };
};
