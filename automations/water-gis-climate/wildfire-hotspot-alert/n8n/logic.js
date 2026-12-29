'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const rad = (deg) => (deg * Math.PI) / 180;
const HOUR = 3600000;
const LEVELS = ['clear', 'watch', 'warning', 'critical'];
const rank = (level) => LEVELS.indexOf(level);

function distanceKm(a, b) {
  const h = Math.sin(rad(b.latitude - a.latitude) / 2) ** 2 + Math.cos(rad(a.latitude)) * Math.cos(rad(b.latitude)) * Math.sin(rad(b.longitude - a.longitude) / 2) ** 2;
  return 2 * 6371 * Math.asin(Math.sqrt(h));
}

// Compass bearing from a to b in degrees.
function bearing(a, b) {
  const [p, q, d] = [rad(a.latitude), rad(b.latitude), rad(b.longitude - a.longitude)];
  return ((Math.atan2(Math.sin(d) * Math.cos(q), Math.cos(p) * Math.sin(q) - Math.sin(p) * Math.cos(q) * Math.cos(d)) * 180) / Math.PI + 360) % 360;
}
const compass = (deg) => ['north', 'north-east', 'east', 'south-east', 'south', 'south-west', 'west', 'north-west'][Math.round(deg / 45) % 8];

// Detections that touch each other within `reach` km are one fire.
function cluster(detections, reach) {
  const left = [...detections], fires = [];
  while (left.length) {
    const fire = [left.shift()];
    for (let i = 0; i < fire.length; i += 1) {
      for (let j = 0; j < left.length;) if (distanceKm(fire[i], left[j]) <= reach) fire.push(...left.splice(j, 1)); else j += 1;
    }
    fires.push(fire);
  }
  return fires;
}

// Hours from now until the front may arrive: it moves at 10% of the wind speed, only as far as the wind blows towards the site.
function arrival(spot, site, km, wind, now) {
  if (km === 0) return 0;
  const course = bearing(spot, site), start = Math.floor(Date.parse(spot.at) / HOUR) * HOUR;
  let gone = 0;
  for (const w of wind) {
    if (Date.parse(w.at) < start || w.speedKmh === null || w.directionDeg === null) continue;
    gone += 0.1 * w.speedKmh * Math.max(0, Math.cos(rad(w.directionDeg + 180 - course)));
    if (gone >= km) return Math.max(0, round((Date.parse(w.at) + HOUR - now) / HOUR));
  }
  return null;
}

module.exports = function run({ now, sites, rejected, feeds, detections, wind, heatSources, open, settings }) {
  const time = Date.parse(now), hoursOld = (at) => (time - Date.parse(at)) / HOUR;
  // Each satellite passes about twice a day and its file follows within 3 hours.
  const silent = feeds.filter((f) => f.newestAt === null || hoursOld(f.newestAt) > 18).map((f) => f.name);
  const events = [], rows = [], assessed = [];
  const last = new Map(open.map((o) => [o.siteId, o]));
  const emit = (action, site, level, title, text, spot = {}) => {
    const before = last.get(site.id);
    const peak = action !== 'over' && before && rank(before.level) > rank(level) ? before.level : level;
    events.push({ siteId: site.id, action, level, route: action === 'over' ? 'over' : { critical: 'page', warning: 'email', watch: 'post' }[level],
      icon: action === 'over' ? ':white_check_mark:' : { critical: ':rotating_light:', warning: ':fire:', watch: ':eyes:' }[level], title, text, email: site.email, phone: site.phone });
    rows.push({ siteId: site.id, at: now, action, level: action === 'over' ? 'clear' : peak, distanceKm: spot.km ?? null, latitude: spot.latitude ?? null, longitude: spot.longitude ?? null });
  };

  // The watch itself can fail. That is an incident like any other.
  const duty = { email: settings.dutyEmail, phone: settings.dutyPhone };
  const checkSelf = (id, broken, level, title, text, fixed) => {
    if (broken && !last.has(id)) emit('new', { id, ...duty }, level, title, text);
    if (!broken && last.has(id)) emit('over', { id, ...duty }, last.get(id).level, fixed, 'The fire watch is complete again.');
  };
  const blind = silent.length === feeds.length;
  checkSelf('_feeds', blind, 'critical', 'Fire watch is blind', 'No satellite file has a detection from the last 18 hours. Watch the sites by other means until this is fixed.', 'Satellite data is back');
  checkSelf('_sites', rejected.length > 0, 'warning', 'Some sites are not watched for fire', `Correct these rows in the Sites tab: ${rejected.join('; ')}.`, 'All sites are watched again');

  // A flare or kiln burns every day. It counts only when it is far stronger than usual.
  const glowing = (d) => heatSources.some((h) => distanceKm(d, h) <= h.radiusKm && d.frpMw <= h.maxFrpMw);
  const fires = cluster(detections.filter((d) => !glowing(d)), settings.clusterKm).filter((f) => f.some((d) => d.confidence !== 'low'));

  for (const site of sites) {
    let worst = null, nearby = false;
    for (const fire of fires) {
      const spot = fire.map((d) => ({ d, km: distanceKm(d, site) })).reduce((a, b) => (b.km < a.km ? b : a));
      const km = round(Math.max(0, spot.km - site.radiusKm));
      if (km > settings.watchKm) continue;
      nearby = true;
      const newest = fire.map((d) => d.at).sort().at(-1);
      if (hoursOld(newest) > 14) continue; // later passes did not see it again
      const satellites = [...new Set(fire.map((d) => d.satellite))];
      const sure = satellites.length >= 2 || fire.some((d) => d.confidence === 'high') || fire.filter((d) => d.confidence !== 'low').length >= 3;
      const hours = arrival(spot.d, site, km, wind[site.id] ?? [], time);
      const level = km <= 1 || (sure && hours !== null && hours <= settings.criticalHours) ? 'critical' : km <= site.alertKm || (hours !== null && hours <= settings.warningHours) ? 'warning' : 'watch';
      if (!worst || rank(level) > rank(worst.level) || (level === worst.level && km < worst.km)) worst = { level, km, hours, sure, satellites, newest, count: fire.length, frp: round(Math.max(...fire.map((d) => d.frpMw))), latitude: spot.d.latitude, longitude: spot.d.longitude };
    }
    assessed.push({ siteId: site.id, level: worst?.level ?? 'clear', distanceKm: worst?.km ?? null, arrivalHours: worst?.hours ?? null, sure: worst?.sure ?? null });

    const before = last.get(site.id);
    if (!worst) {
      // Close only when two satellites could have seen a fire and did not.
      if (before && !nearby && feeds.length - silent.length >= 2) emit('over', site, before.level, `Fire near ${site.name} is no longer seen`, 'No satellite has seen it for 24 hours. It may still smoulder, so check on the ground before you stand down.');
      continue;
    }
    const action = !before ? 'new' : rank(worst.level) > rank(before.level) || worst.km < before.distanceKm / 2 ? 'worse'
      : worst.level === before.level && distanceKm(worst, before) > 10 ? 'another' : null;
    if (!action) continue;
    const where = worst.km === 0 ? `inside ${site.name}` : `${worst.km} km ${compass(bearing(site, worst))} of ${site.name}`;
    const windText = worst.km === 0 ? '' : !(wind[site.id] ?? []).length ? 'There is no wind data. ' : worst.hours === null ? 'The wind is not expected to bring it there within 12 hours. '
      : worst.hours === 0 ? 'With this wind it may already be there. ' : `With this wind it may arrive in about ${worst.hours} hours. `;
    const text = `${worst.count} detection(s) by ${worst.satellites.join(', ')}, last at ${worst.newest.slice(0, 16).replace('T', ' ')} UTC, up to ${worst.frp} MW. ${worst.sure ? '' : 'Not confirmed by a second satellite. '}${windText}`
      + `${silent.length ? `No recent data from ${silent.join(', ')}. ` : ''}Map: https://firms.modaps.eosdis.nasa.gov/map/#d:24hrs;@${worst.longitude},${worst.latitude},12.0z`;
    emit(action, site, worst.level, `${{ new: 'Fire', worse: 'Fire threat has grown', another: 'Another fire' }[action]} ${where}`, text, worst);
  }
  return { events, rows, assessed, silent };
};
