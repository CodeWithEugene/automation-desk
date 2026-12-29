'use strict';

const STAMP = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z$/;

function assess(page, now, settings) {
  const { stream, state } = page;
  const out = { rows: [], rejects: [], alerts: [], ticket: null };
  const next = { stream, cursor: state.cursor, watermark: state.watermark, failures: state.failures, succeeded: false, status: '' };
  const fail = (status, why) => { next.status = status; next.failures = state.failures + 1; out.alerts.push(`${stream}: ${why}`); };
  const ticket = (why) => { out.ticket = { stream, summary: `Extract of ${stream} needs attention`, detail: why }; };

  if (page.httpStatus === 429) { next.status = 'throttled'; }
  else if ((page.httpStatus === 400 || page.httpStatus === 422) && state.cursor) {
    fail('rewind', `the saved cursor was refused (HTTP ${page.httpStatus}). The next run restarts from the watermark`);
    next.cursor = '';
  } else if (page.httpStatus === 401 || page.httpStatus === 403) {
    fail('auth', `access refused (HTTP ${page.httpStatus}). Check the API token and its permissions`);
    if (state.failures === 0) ticket(out.alerts.at(-1));
  } else if (page.httpStatus !== null || !Array.isArray(page.items)) {
    fail('failed', page.httpStatus !== null ? `the request failed (HTTP ${page.httpStatus})` : 'the response has no record list');
  } else {
    const latest = new Map(), bad = [];
    for (const item of page.items) {
      if (!Number.isInteger(item.id) || !STAMP.test(item.updatedAt ?? '')) { bad.push(item); continue; }
      const held = latest.get(item.id);
      if (!held || item.updatedAt >= held.updatedAt) latest.set(item.id, item);
    }
    if (bad.length * 100 > page.items.length * settings.maxBadPct) {
      fail('held', `${bad.length} of ${page.items.length} records lack a whole-number id or a UTC updated_at. Nothing was loaded and the cursor stays`);
      if (state.failures === 0) ticket(out.alerts.at(-1));
    } else {
      out.rows = [...latest.values()].map((r) => ({ stream, id: r.id, updatedAt: r.updatedAt, deleted: r.deleted, payload: r.payload }));
      out.rejects = bad.map((r) => ({ stream, why: 'missing id or updated_at', payload: r.payload }));
      if (bad.length) out.alerts.push(`${stream}: ${bad.length} record(s) quarantined`);
      for (const r of out.rows) if (r.updatedAt > next.watermark) next.watermark = r.updatedAt;
      if (!page.endOfStream && (!page.afterCursor || page.afterCursor === state.cursor)) {
        fail('stalled', 'more data is reported but the cursor did not move');
      } else {
        next.cursor = page.afterCursor || state.cursor;
        next.failures = 0;
        next.succeeded = true;
        next.status = !page.endOfStream ? 'catching_up' : out.rows.length ? 'loaded' : 'idle';
      }
    }
  }
  if (!out.ticket && next.failures === settings.failAlert && state.failures < settings.failAlert) ticket(`${stream} has failed ${next.failures} runs in a row`);
  if (!next.succeeded && state.lastSuccessAt) {
    const hours = Math.floor((Date.parse(now) - Date.parse(state.lastSuccessAt)) / 3600000);
    if (hours >= settings.staleHours) out.alerts.push(`${stream}: no successful extract for ${hours} hours`);
  }
  return { ...out, next };
}

module.exports = function run({ now, settings, pages }) {
  const parts = pages.map((p) => assess(p, now, settings));
  const rows = parts.flatMap((p) => p.rows);
  const rejects = parts.flatMap((p) => p.rejects);
  const alerts = parts.flatMap((p) => p.alerts);
  const states = parts.map((p) => p.next);
  return {
    rows, rejects, alerts, states,
    keys: rows.map((r) => ({ stream: r.stream, id: r.id, updatedAt: r.updatedAt })),
    tickets: parts.map((p) => p.ticket).filter(Boolean),
    summary: states.map((s) => `${s.stream} ${s.status}`).join(', '),
    loaded: rows.length, quarantined: rejects.length,
  };
};
