'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const RANK = { ok: 0, ticket: 1, page: 2 };
const within = (hours, limit) => hours !== null && hours <= limit;

// A jump of more than 5% of the volume is a clean-up or a resize. Only the data after it describes the current trend.
function segment(points, total) {
  let from = 0;
  for (let i = 1; i < points.length; i += 1) if (points[i][1] - points[i - 1][1] > 0.05 * total) from = i;
  return points.slice(from);
}

// Hours until zero, from a least-squares line. Null when there is too little data or the free amount is not falling.
function hoursLeft(points, now, least) {
  if (points.length < least) return null;
  const x = points.map((p) => (p[0] - now) / 3600);
  const mx = x.reduce((s, v) => s + v, 0) / x.length;
  const my = points.reduce((s, p) => s + p[1], 0) / points.length;
  const top = x.reduce((s, v, i) => s + (v - mx) * (points[i][1] - my), 0);
  const bottom = x.reduce((s, v) => s + (v - mx) ** 2, 0);
  return bottom > 0 && top < 0 ? round(points.at(-1)[1] / (-top / bottom)) : null;
}

function assess(points, total, now) {
  const data = segment(points, total);
  const recentHours = hoursLeft(data.filter((p) => p[0] >= now - 6 * 3600), now, 3);
  const dayHours = hoursLeft(data, now, 4);
  const freePct = round((data.at(-1)[1] / total) * 100);
  const known = data.length >= 4;
  const page = freePct < 3 || within(recentHours, 4) || (within(recentHours, 24) && within(dayHours, 48) && freePct <= 40);
  const ticket = freePct < 10 || within(dayHours, 336) || within(recentHours, 24);
  return {
    level: page ? 'page' : ticket ? 'ticket' : 'ok', freePct, recentHours, dayHours,
    holdsPage: !(known && freePct >= 5 && !within(recentHours, 48)),
    holdsTicket: !(known && freePct >= 12 && !within(dayHours, 504)),
  };
}

module.exports = function run({ now, metricsError, volumes, registered, findings }) {
  const empty = { pages: [], resolves: [], tickets: [], updates: [], recoveries: [], missing: [], muted: [], volumes: [] };
  if (metricsError) return { status: 'blind', ...empty, message: `:warning: Disk forecast could not read Prometheus, so no volume was checked: ${metricsError}` };

  const at = Date.parse(now) / 1000;
  const out = { status: 'ok', ...empty, message: '' };
  const seen = new Set();
  const lines = [];
  for (const v of volumes) {
    const key = `${v.instance} ${v.mountpoint}`;
    if (!(v.sizeBytes > 0) || !v.free.length) continue;
    seen.add(key);
    const space = { cause: 'space', ...assess(v.free, v.sizeBytes, at) };
    const inodes = v.inodesTotal > 0 && v.inodesFree.length ? { cause: 'inodes', ...assess(v.inodesFree, v.inodesTotal, at) } : null;
    const worst = inodes && RANK[inodes.level] > RANK[space.level] ? inodes : space;
    const parts = [space, ...(inodes ? [inodes] : [])];
    const info = registered.find((r) => r.key === key) ?? {};
    const open = findings.find((f) => f.key === key);
    const before = open ? open.level : 'ok';

    let level = worst.level;
    // Hysteresis: an alert clears only when the trend is clearly safe again, so it does not flap.
    if (before === 'page' && level !== 'page' && parts.some((p) => p.holdsPage)) level = 'page';
    if (before !== 'ok' && level === 'ok' && parts.some((p) => p.holdsTicket)) level = 'ticket';
    const noPager = level === 'page' && info.pageable === false;
    if (noPager) level = 'ticket';
    const muted = level === 'ticket' && before === 'ok' && Boolean(info.muteUntil) && info.muteUntil >= now.slice(0, 10);
    if (muted) { out.muted.push(key); level = 'ok'; }

    const hours = worst.recentHours ?? worst.dayHours;
    const eta = hours === null ? 'no downward trend' : `full in about ${hours} h`;
    const text = `${v.instance} ${v.mountpoint}: ${worst.freePct}% ${worst.cause === 'space' ? 'space' : 'inodes'} free, ${eta}`;
    const owner = info.owner || 'no owner registered';
    const dedupKey = `disk:${v.instance}:${v.mountpoint}`;
    out.volumes.push({ key, level, cause: worst.cause, freePct: worst.freePct, hoursLeft: hours });

    if (level === 'page' && before !== 'page') out.pages.push({ dedupKey, summary: text, source: v.instance, owner });
    if (before === 'page' && level !== 'page') out.resolves.push({ dedupKey });
    if (level !== 'ok' && !open) {
      out.tickets.push({ key, level, hoursLeft: hours, summary: `Disk filling up: ${v.instance} ${v.mountpoint}`,
        description: [text, `Owner: ${owner}`, `Last 6 hours: ${worst.recentHours ?? 'flat'} h left. Last 24 hours: ${worst.dayHours ?? 'flat'} h left.`,
          noPager ? 'Urgent, but this volume is marked as not pageable.' : 'Free space or grow the volume before it fills.'].join('\n') });
      lines.push(`• ${level === 'page' ? 'PAGE' : 'ticket'} ${text} (${owner})`);
    } else if (level !== 'ok' && level !== before) {
      out.updates.push({ key, level, hoursLeft: hours, issueKey: open.issueKey, comment: `${level === 'page' ? 'Now urgent' : 'No longer urgent'}: ${text}` });
      lines.push(`• ${level === 'page' ? 'now PAGE' : 'calmer'} ${text} (${open.issueKey})`);
    } else if (level === 'ok' && open) {
      out.recoveries.push({ key, issueKey: open.issueKey, comment: `Recovered: ${text}. Check the cause before closing.` });
      lines.push(`• recovered ${text} (${open.issueKey})`);
    }
  }
  out.missing = registered.map((r) => r.key).filter((k) => !seen.has(k));
  // Silent volumes are repeated once a day, not every hour.
  if (out.missing.length && (lines.length || now.slice(11, 13) === '08')) lines.push(`• no metrics from: ${out.missing.join(', ')}`);
  if (lines.length) out.message = [`Disk forecast, ${out.volumes.length} volume(s) checked:`, ...lines].join('\n');
  return out;
};
