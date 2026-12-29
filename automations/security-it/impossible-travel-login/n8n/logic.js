'use strict';

const lower = (s) => String(s ?? '').toLowerCase();
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const minutes = (from, to) => (Date.parse(to) - Date.parse(from)) / 60000;
const place = (e) => `${e.city || 'unknown city'}, ${e.country || 'unknown country'}`;

// Great-circle distance in kilometres.
function distance(a, b) {
  const rad = (d) => (d * Math.PI) / 180;
  const h = Math.sin(rad(b.lat - a.lat) / 2) ** 2 + Math.cos(rad(a.lat)) * Math.cos(rad(b.lat)) * Math.sin(rad(b.lon - a.lon) / 2) ** 2;
  return 2 * 6371 * Math.asin(Math.min(1, Math.sqrt(h)));
}

const add = (list, value) => (value && !list.includes(value) ? [...list, value].slice(-20) : list);

function learn(row, e, moved) {
  const where = moved ? { lat: e.lat, lon: e.lon, country: e.country, city: e.city, at: e.at } : {};
  return { ...row, ...where, devices: add(row.devices, e.device), countries: add(row.countries, e.country) };
}

module.exports = function run(data) {
  const { now, events, state, cases, answers, travel, truncated, settings } = data;
  const rows = new Map(state.map((r) => [r.userId, r]));
  const changed = new Set();
  const actions = [];
  const act = (kind, c, reason, text) => actions.push({ kind, caseId: c.caseId, userId: c.userId, login: c.login, reason, text, openedAt: c.openedAt, detail: c.detail });

  // Questions already out: an answer from the account's owner, or silence.
  for (const c of [...cases].sort((a, b) => order(a.caseId, b.caseId))) {
    if (c.status !== 'asked') continue;
    const said = answers.filter((a) => a.caseId === c.caseId && lower(a.email) === lower(c.login)).map((a) => lower(a.answer).trim());
    if (said.includes('no')) act('contain', c, 'the owner says it was not them', '');
    else if (said.includes('yes')) {
      act('clear', c, 'the owner confirmed it', '');
      const row = rows.get(c.userId);
      if (row && c.detail.at > row.at) { rows.set(c.userId, learn(row, c.detail, true)); changed.add(c.userId); }
    } else if (minutes(c.openedAt, now) >= settings.askMinutes) act('contain', c, `no answer in ${settings.askMinutes} minutes`, '');
  }

  const busy = new Set(cases.filter((c) => ['asked', 'contained', 'held'].includes(c.status) && minutes(c.openedAt, now) < settings.quietHours * 60).map((c) => c.userId));
  const found = new Map();
  for (const e of [...events].sort((a, b) => order(a.userId, b.userId) || order(a.at, b.at) || order(a.id, b.id))) {
    if (e.result !== 'SUCCESS' || e.lat === null || e.lon === null) continue;
    const prev = rows.get(e.userId);
    if (!prev) { rows.set(e.userId, learn({ userId: e.userId, devices: [], countries: [] }, e, true)); changed.add(e.userId); continue; }
    if (e.at <= prev.at) continue;
    // Office and company VPN exits say nothing about where the person is.
    if (settings.corporateAsns.includes(e.asn)) { rows.set(e.userId, learn(prev, e, false)); changed.add(e.userId); continue; }
    const km = distance(prev, e);
    const gap = minutes(prev.at, e.at);
    if (km < settings.minKm || km <= (settings.maxKmh * gap) / 60) { rows.set(e.userId, learn(prev, e, true)); changed.add(e.userId); continue; }
    // A flagged sign-in is not learned, so the next one is still compared with the last trusted place.
    const newDevice = !e.device || !prev.devices.includes(e.device);
    const newCountry = !prev.countries.includes(e.country);
    const privileged = settings.privileged.map(lower).includes(lower(e.login));
    const points = (newDevice ? 2 : 0) + (newCountry ? 1 : 0) + (e.proxy ? 1 : 0) + (privileged ? 1 : 0);
    const why = [newDevice && 'new device', newCountry && 'new country', e.proxy && 'proxy or anonymiser', privileged && 'privileged account'].filter(Boolean).join(', ');
    const notice = travel.some((t) => lower(t.email) === lower(e.login) && t.country === e.country && t.from <= e.at.slice(0, 10) && e.at.slice(0, 10) <= t.to);
    const level = notice || points === 0 ? 0 : points >= settings.containPoints ? 2 : 1;
    const hit = { level, points, e, km: Math.round(km), gap: Math.round(gap), from: place(prev), why: notice ? 'travel notice on file' : why || 'known device in a known country' };
    const best = found.get(e.userId);
    if (!best || level > best.level || (level === best.level && points > best.points)) found.set(e.userId, hit);
  }

  for (const [userId, h] of found) {
    const { e } = h;
    if (h.level > 0 && busy.has(userId)) continue;
    const c = { caseId: `${userId}:${e.id}`, userId, login: e.login, openedAt: now, detail: { at: e.at, lat: e.lat, lon: e.lon, country: e.country, city: e.city, device: e.device } };
    const reason = `${place(e)} is ${h.km} km from ${h.from} after ${h.gap} minute(s): ${h.why}`;
    if (h.level === 2) act('contain', c, reason, '');
    else if (h.level === 1) act('ask', c, reason, `Was this you? A sign-in to your account from ${place(e)} at ${e.at} came ${h.gap} minute(s) after one from ${h.from}. Answer within ${settings.askMinutes} minutes: ${settings.formUrl}?caseId=${encodeURIComponent(c.caseId)}`);
    else act('note', c, reason, '');
  }

  // Many containments at once usually means a location database or VPN change, not many takeovers.
  const contain = actions.filter((a) => a.kind === 'contain');
  const held = contain.length > settings.maxContain;
  for (const a of contain) {
    a.kind = held ? 'held' : 'contain';
    a.text = held
      ? `:warning: Sessions NOT ended for ${a.login}: ${contain.length} accounts in one run is over the limit of ${settings.maxContain}. ${a.reason}`
      : `:rotating_light: Sessions ended for ${a.login}: ${a.reason}`;
  }

  const count = (kind) => actions.filter((a) => a.kind === kind).length;
  return {
    actions,
    state: [...changed].sort().map((id) => rows.get(id)),
    alert: truncated ? 'The sign-in query returned 1000 events, so some were not checked. Shorten the schedule.' : '',
    summary: `${events.length} sign-in(s): ${count('contain')} contained, ${count('held')} held, ${count('ask')} asked, ${count('clear')} cleared, ${count('note')} noted.`,
  };
};
