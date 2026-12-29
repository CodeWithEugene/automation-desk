'use strict';

const FOLD = [['àáâãäå', 'a'], ['çćč', 'c'], ['đð', 'd'], ['èéêëęě', 'e'], ['ìíîïı', 'i'], ['łľ', 'l'], ['ñńň', 'n'], ['òóôõöøő', 'o'], ['ř', 'r'], ['śšş', 's'], ['ťţ', 't'], ['ùúûüůű', 'u'], ['ýÿ', 'y'], ['źżž', 'z'], ['ß', 'ss'], ['æ', 'ae'], ['œ', 'oe'], ["'’", '']];
const SHORT = { rd: 'road', av: 'avenue', ave: 'avenue', ln: 'lane', dr: 'drive', blvd: 'boulevard', sq: 'square', ct: 'court', pl: 'place', hwy: 'highway', str: 'strasse' };
const round = (n, d) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;

// Lower case, no accents, single spaces. Letters of other scripts stay as they are.
function plain(text) {
  const folded = [...text.toLowerCase()].map((c) => (FOLD.find(([from]) => from.includes(c)) ?? [c, c])[1]).join('');
  return [...folded].map((c) => (/[a-z0-9]/.test(c) || c > '\u007f' ? c : ' ')).join('').split(' ').filter(Boolean).join(' ');
}
const isNumber = (t) => /^[0-9]+[a-z]?$/.test(t);

// "14 High St" and "High Street 14" both give number 14 and road "high street".
function parse(street) {
  const tokens = plain(street).split(' ');
  let number = null;
  while (tokens.length > 1 && isNumber(tokens[0])) { // "13-14 High St" keeps the first number
    const first = tokens.shift();
    number = number ?? first;
  }
  if (number === null && tokens.length > 1 && isNumber(tokens.at(-1))) number = tokens.pop();
  const words = tokens.map((t, i) => {
    if (t === 'st') return i === tokens.length - 1 ? 'street' : 'saint';
    if (t.length > 3 && t.endsWith('str')) return `${t}asse`; // German Hauptstr.
    return SHORT[t] ?? t;
  });
  return { number, road: words.join(' ') };
}

// 1 means equal. One wrong letter in a road of ten letters gives 0.9.
function similarity(a, b) {
  const [x, y] = [[...a], [...b]];
  if (!x.length || !y.length) return 0;
  let row = y.map((_, j) => j + 1);
  row.unshift(0);
  x.forEach((c, i) => {
    const next = [i + 1];
    y.forEach((d, j) => next.push(Math.min(next[j] + 1, row[j + 1] + 1, row[j] + (c === d ? 0 : 1))));
    row = next;
  });
  return 1 - row[y.length] / Math.max(x.length, y.length);
}

function km(a, b) {
  const rad = Math.PI / 180;
  const h = Math.sin(((b.lat - a.lat) * rad) / 2) ** 2 + Math.cos(a.lat * rad) * Math.cos(b.lat * rad) * Math.sin(((b.lon - a.lon) * rad) / 2) ** 2;
  return 12742 * Math.asin(Math.sqrt(h));
}

const compact = (p) => p.toUpperCase().split(' ').join('');
// The part of a postcode that names a district: the outward code in Britain, the first three characters elsewhere.
const district = (p, country) => (country === 'gb' ? (compact(p).length > 4 ? compact(p).slice(0, -3) : compact(p)) : compact(p).slice(0, 3));

function judge(address, candidate, wanted, cfg) {
  const road = similarity(wanted.road, parse(candidate.road).road);
  const hit = wanted.number !== null && plain(candidate.number).split(' ').includes(wanted.number);
  const samePostcode = address.postcode !== '' && compact(address.postcode) === compact(candidate.postcode);
  const conflicts = [];
  if (candidate.country !== address.country) conflicts.push(`the match is in country ${candidate.country.toUpperCase() || 'unknown'}`);
  if (!samePostcode && address.postcode && candidate.postcode && district(address.postcode, address.country) !== district(candidate.postcode, address.country)) conflicts.push(`the match has postcode ${candidate.postcode}, not ${address.postcode}`);
  if (!samePostcode && plain(candidate.settlement) !== plain(address.city)) conflicts.push(`the match is in ${candidate.settlement || 'an unnamed place'}, not ${address.city}`);
  if (address.centroids.length) {
    const away = Math.min(...address.centroids.map((c) => km(c, candidate)));
    if (away > cfg.maxPostcodeKm) conflicts.push(`the match is ${round(away, 1)} km from its postcode district`);
  }
  return { ...candidate, roadScore: road, hit, samePostcode, conflicts };
}

function triage(address, cfg) {
  const wanted = parse(address.street);
  const all = [...(address.nominatim ?? []), ...(address.photon ?? [])].map((c, i) => ({ ...judge(address, c, wanted, cfg), i })).filter((c) => c.roadScore >= cfg.minRoadScore);
  const down = address.nominatim === null || address.photon === null;
  if (!all.length) return down ? { route: 'retry', reason: 'a lookup service did not answer' } : { route: 'missing', reason: 'neither service knows this street here' };
  all.sort((a, b) => a.conflicts.length - b.conflicts.length || Number(b.hit) - Number(a.hit) || b.roadScore - a.roadScore || a.i - b.i);
  const best = all[0];
  const rivals = all.filter((c) => !c.conflicts.length && c.hit === best.hit && c.roadScore === best.roadScore);
  const precision = best.hit ? 'building' : 'street';
  const agreed = rivals.some((c) => c.source !== best.source && km(c, best) <= cfg.sameSpotKm);
  const spread = Math.max(...rivals.map((c) => km(c, best)), 0);
  const reasons = [...best.conflicts];
  // A misspelt road is safe only if the house number and the full postcode both fit.
  if (best.roadScore < 1 && !(best.hit && best.samePostcode)) reasons.push(`the street is spelled "${best.road}" on the map`);
  if (!best.conflicts.length && spread > (best.hit ? cfg.sameSpotKm : cfg.longStreetKm)) reasons.push(`${rivals.length} places ${round(spread, 1)} km apart fit equally well`);
  return { route: reasons.length ? 'review' : 'located', reason: reasons.join('; '), best, precision, agreed };
}

const mapLink = (lat, lon) => `https://www.openstreetmap.org/?mlat=${lat}&mlon=${lon}#map=18/${lat}/${lon}`;

module.exports = function run({ now, lookups, confirmed, reuse, waiting, left, settings }) {
  const located = (x, precision, source, agreed) => ({ route: 'located', owner: '', row: { id: x.id, key: x.key, latitude: x.lat, longitude: x.lon, precision, source, agreed, matchedAddress: x.label, checkedAt: now } });
  const results = [
    ...confirmed.map((c) => located(c, 'confirmed', 'person', 'yes')),
    ...reuse.map((r) => located(r, r.precision, `same address as ${r.fromId}`, 'yes')),
    ...lookups.map((a) => {
      const t = triage(a, settings);
      if (t.route === 'located') return { ...located({ ...t.best, id: a.id, key: a.key }, t.precision, t.best.source, t.agreed ? 'yes' : 'no'), owner: a.owner };
      const at = t.best;
      return { route: t.route, owner: a.owner, row: { id: a.id, key: a.key, queuedAt: now, reason: t.reason, street: a.street, city: a.city, postcode: a.postcode, proposedLat: at?.lat ?? null, proposedLon: at?.lon ?? null, proposedAddress: at?.label ?? '', mapLink: at ? mapLink(at.lat, at.lon) : '', decision: '' } };
    }),
  ];
  const of = (route) => results.filter((r) => r.route === route);
  const [review, missing, retry] = [of('review'), of('missing'), of('retry')];

  const owners = [...new Set(missing.map((m) => m.owner).filter(Boolean))].sort().map((owner) => {
    const mine = missing.filter((m) => m.owner === owner);
    return { owner, subject: `${mine.length} address(es) cannot be found on the map`, text: ['Please check these addresses with the customer and correct them in the Addresses tab. A corrected row is looked up again the next night.', '', ...mine.map((m) => `- ${m.row.id}: ${[m.row.street, m.row.city, m.row.postcode].filter(Boolean).join(', ')}`)].join('\n') };
  });
  const age = (w) => Math.floor((Date.parse(now) - Date.parse(w.queuedAt)) / 86400000);
  const late = waiting.filter((w) => age(w) >= settings.reviewDays);
  const outage = lookups.length > 0 && retry.length / lookups.length > settings.maxFailedShare;
  const count = { located: of('located').length, review: review.length, missing: missing.length, retry: retry.length };
  return {
    results, owners, outage, ...count,
    reviewText: review.length ? [`${review.length} address(es) need a look. Open the map link in the Review tab, then set decision to accept, retry or drop.`, ...review.slice(0, 10).map((r) => `- ${r.row.id}: ${r.row.street}, ${r.row.city}. ${r.row.reason}. ${r.row.mapLink}`), ...(review.length > 10 ? [`and ${review.length - 10} more`] : [])].join('\n') : '',
    lateText: late.length ? [`${late.length} address(es) have waited ${settings.reviewDays} days or more for a decision:`, ...late.map((w) => `- ${w.id}: ${age(w)} days`)].join('\n') : '',
    outageText: outage ? `${retry.length} of ${lookups.length} address lookups got no answer. Nothing is lost: they are tried again the next night.` : '',
    run: { runAt: now, lookedUp: lookups.length, ...count, left },
  };
};
