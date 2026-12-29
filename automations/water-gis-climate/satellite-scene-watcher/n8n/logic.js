'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const sum = (list, f) => list.reduce((s, x) => s + f(x), 0);
const daysBetween = (a, b) => (Date.parse(a) - Date.parse(b)) / 86400000;
const CLOUD = [3, 8, 9, 10]; // cloud shadow, medium cloud, high cloud, cirrus
const UNSEEN = [0, 1]; // no data, defective
const RELEASED = ['ready', 'approved'];
// The item id without the time it was made: the same tile and moment, whatever the processing version.
const place = (itemId) => itemId.slice(0, itemId.lastIndexOf('_'));

function measure(tile) {
  const count = (test) => sum(tile.classes.filter((c) => test(c.code)), (c) => c.pixels);
  return { ...tile, seen: count((c) => !UNSEEN.includes(c)), cloud: count((c) => CLOUD.includes(c)), unclassified: count((c) => c === 7) };
}

// One tile is preferred. Neighbouring tiles overlap, so their summed coverage is an upper limit.
function choose(tiles, minCoveragePct) {
  const coverage = (t) => (t.totalPixels > 0 ? (t.seen / t.totalPixels) * 100 : 0);
  const byCoverage = [...tiles].sort((a, b) => coverage(b) - coverage(a) || a.cloud - b.cloud || (a.itemId < b.itemId ? -1 : 1));
  const used = round(coverage(byCoverage[0])) >= minCoveragePct ? [byCoverage[0]] : byCoverage.filter((t) => t.seen > 0);
  const seen = sum(used, (t) => t.seen);
  const share = (key) => (seen > 0 ? round((sum(used, (t) => t[key]) / seen) * 100) : null);
  return { used, coveragePct: round(Math.min(100, sum(used, coverage))), cloudPct: share('cloud'), unclassifiedPct: share('unclassified') };
}

function judge(area, tiles, before, settings) {
  const m = choose(tiles.map(measure), area.minCoveragePct);
  const { maxCloudPct, minCoveragePct } = area;
  let status = 'ready', note = '';
  if (m.coveragePct < minCoveragePct) [status, note] = ['partial', `covers ${m.coveragePct}% of the area, ${minCoveragePct}% is needed`];
  else if (m.cloudPct > maxCloudPct + settings.reviewMarginPct) [status, note] = ['cloudy', `cloud or shadow over ${m.cloudPct}% of the area`];
  else if (m.cloudPct > maxCloudPct) [status, note] = ['review', `cloud or shadow over ${m.cloudPct}% of the area, the limit is ${maxCloudPct}%`];
  else if (m.unclassifiedPct > settings.maxUnclassifiedPct) [status, note] = ['review', `${m.unclassifiedPct}% of the area is unclassified, which often hides thin cloud`];

  let replaces = false;
  if (before) {
    const old = before.tiles.split(' ');
    const remade = m.used.some((t) => old.some((o) => o !== t.itemId && place(o) === place(t.itemId)));
    const settled = RELEASED.includes(before.status) || (before.status === 'declined' && status === 'review');
    if (settled && !remade) return { ...m, status: before.status, settled: true, replaces, note: 'a neighbouring tile arrived, nothing changes' };
    if (RELEASED.includes(before.status)) {
      replaces = true;
      if (status === 'ready') note = 'replaces an earlier version of the same pass';
      else [status, note] = ['review', `a released pass was reprocessed and no longer passes: ${note}`];
    }
  }
  return { ...m, status, settled: false, replaces, note };
}

module.exports = function run({ now, areas, tiles, history, problems, settings }) {
  const ready = [], review = [], overdue = [], rows = [];
  for (const area of areas) {
    const mine = tiles.filter((t) => t.areaId === area.id);
    const passes = [...new Set(mine.map((t) => t.passId))].map((passId) => {
      const own = mine.filter((t) => t.passId === passId);
      const before = history.find((h) => h.areaId === area.id && h.passId === passId);
      return { passId, sensedAt: own[0].sensedAt, tiles: own, ...judge(area, own, before, settings) };
    }).sort((a, b) => (a.sensedAt < b.sensedAt ? -1 : 1));

    const usable = passes.filter((p) => p.status === 'ready').map((p) => p.sensedAt);
    if (area.lastUsable) usable.push(area.lastUsable);
    for (const p of passes) {
      // A clear image from nearly the same day makes the question pointless.
      const near = p.status === 'review' && !p.replaces ? usable.filter((u) => Math.abs(daysBetween(u, p.sensedAt)) <= settings.reviewSkipDays).sort().at(-1) : null;
      if (near) [p.status, p.note] = ['skipped', `${p.note}; the clear pass of ${near.slice(0, 10)} is close enough`];
      rows.push({ area: area.id, pass: p.passId, sensedAt: p.sensedAt, tiles: p.tiles.map((t) => t.itemId).join(' '), status: p.status, cloudPct: p.cloudPct, coveragePct: p.coveragePct, note: p.note });
      if (p.settled || !['ready', 'review'].includes(p.status)) continue;
      const items = p.used.map((t) => t.itemId).sort();
      const scene = round(Math.min(...p.used.map((t) => t.sceneCloudPct)));
      const text = `${area.name}: Sentinel-2 pass of ${p.sensedAt.slice(0, 16).replace('T', ' ')} UTC has ${p.cloudPct}% cloud over the area (${scene}% over the whole scene) and covers ${p.coveragePct}% of it${items.length > 1 ? `, as a mosaic of ${items.length} tiles` : ''}.${p.status === 'ready' && p.note ? ` It ${p.note}.` : ''}`;
      (p.status === 'ready' ? ready : review).push({ channel: area.channel, note: p.note, text, job: {
        key: `${area.id}/${items.join('+')}`, area: area.id, bbox: [area.west, area.south, area.east, area.north], sensedAt: p.sensedAt, cloudPct: p.cloudPct, coveragePct: p.coveragePct, replaces: p.replaces,
        items: items.map((id) => `https://planetarycomputer.microsoft.com/api/stac/v1/collections/sentinel-2-l2a/items/${id}`) } });
    }

    if (passes.some((p) => p.status === 'review')) continue; // the answer may close the gap
    const since = usable.sort().at(-1) ?? `${area.watchFrom}T00:00:00Z`;
    const gapDays = Math.floor(daysBetween(now, since));
    const reminded = area.lastReminder && daysBetween(now, area.lastReminder) < settings.remindDays;
    if (gapDays > area.maxGapDays && !reminded) {
      const until = `${now.slice(0, 19)}Z`;
      overdue.push({ channel: area.channel, bbox: [area.west, area.south, area.east, area.north], since, until, gapDays, text: `:hourglass: ${area.name} has had no usable optical image for ${gapDays} days (limit ${area.maxGapDays}).` });
      rows.push({ area: area.id, pass: '', sensedAt: '', tiles: '', status: 'overdue', cloudPct: null, coveragePct: null, note: `no usable image for ${gapDays} days` });
    }
  }
  const list = review.map((r) => `- ${r.text} Doubt: ${r.note}. ${r.job.items.join(' ')}`).join('\n');
  return { ready, review, overdue, rows,
    reviewText: review.length ? `${review.length} satellite pass(es) need a look before use:\n${list}\n\nUse all of them?` : '',
    problemText: problems.length ? `:warning: Satellite watch: ${problems.map((p) => `${p.id}: ${p.problem}`).join('; ')}` : '' };
};
