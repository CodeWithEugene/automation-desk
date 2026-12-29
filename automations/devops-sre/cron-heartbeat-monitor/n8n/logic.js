'use strict';

const BAD = ['missed', 'overrun', 'failed', 'suspicious', 'invalid'];
const minute = (iso) => Math.floor(Date.parse(iso) / 60000);
const iso = (m) => new Date(m * 60000).toISOString();

// One cron field: *, a, a-b, */n, a-b/n and comma lists. Returns the allowed values, or null when unreadable.
function field(text, min, max) {
  const allowed = new Set();
  for (const part of text.split(',')) {
    const m = /^(\*|(\d+)(?:-(\d+))?)(?:\/(\d+))?$/.exec(part);
    if (!m) return null;
    const from = m[1] === '*' ? min : Number(m[2]);
    const to = m[1] === '*' ? max : Number(m[3] ?? (m[4] ? max : m[2]));
    const step = Number(m[4] ?? 1);
    if (from < min || to > max || from > to || step < 1) return null;
    for (let v = from; v <= to; v += step) allowed.add(v);
  }
  return allowed;
}

function parseCron(text) {
  const parts = String(text).trim().split(/\s+/);
  if (parts.length !== 5) return null;
  const limits = [[0, 59], [0, 23], [1, 31], [1, 12], [0, 7]];
  const f = parts.map((p, i) => field(p, ...limits[i]));
  if (f.includes(null)) return null;
  if (f[4].has(7)) f[4].add(0);
  return { f, anyDom: parts[2] === '*', anyDow: parts[4] === '*' };
}

function fires({ f, anyDom, anyDow }, m) {
  const d = new Date(m * 60000);
  if (!f[0].has(d.getUTCMinutes()) || !f[1].has(d.getUTCHours()) || !f[3].has(d.getUTCMonth() + 1)) return false;
  const dom = f[2].has(d.getUTCDate());
  const dow = f[4].has(d.getUTCDay());
  // Cron runs on either day field when both are restricted.
  if (!anyDom && !anyDow) return dom || dow;
  return dom && dow;
}

// Scheduled minutes in (after, upTo], newest first, at most `limit`. Looks back 35 days.
function slots(cron, upTo, after, limit) {
  const found = [];
  for (let m = upTo; m > Math.max(after, upTo - 35 * 1440) && found.length < limit; m -= 1) if (fires(cron, m)) found.push(m);
  return found;
}

function judge(job, pings, now, settings) {
  if (job.pausedUntil && job.pausedUntil >= iso(now).slice(0, 10)) return { status: 'paused', detail: `paused until ${job.pausedUntil}` };
  const cron = parseCron(job.schedule);
  if (!cron) return { status: 'invalid', detail: `the schedule "${job.schedule}" cannot be read` };

  const runs = new Map();
  for (const p of pings) {
    const run = runs.get(p.runId) ?? {};
    if (p.event === 'start') run.start = minute(p.at);
    else Object.assign(run, { end: minute(p.at), result: p.event });
    runs.set(p.runId, run);
  }
  const all = [...runs.values()];
  const ended = all.filter((r) => r.end !== undefined).sort((a, b) => a.end - b.end);
  const last = ended.at(-1);
  const open = all.filter((r) => r.end === undefined && r.start !== undefined && r.start >= (last?.end ?? 0)).sort((a, b) => a.start - b.start).at(-1);

  if (open && now - open.start > job.maxRunMin) return { status: 'overrun', detail: `started ${iso(open.start).slice(11, 16)} UTC and still not finished after ${now - open.start} min (limit ${job.maxRunMin})` };

  // The newest slot whose grace time has passed. A ping up to one minute early counts for it.
  const [due] = slots(cron, now - job.graceMin, 0, 1);
  const seen = pings.map((p) => minute(p.at));
  if (due !== undefined && due >= minute(`${job.since}T00:00:00.000Z`) && !seen.some((m) => m >= due - 1)) {
    const lastSeen = seen.length ? Math.max(...seen) : minute(`${job.since}T00:00:00.000Z`) - 1;
    const count = slots(cron, due, lastSeen, 100).length;
    return { status: 'missed', detail: `no ping for the ${iso(due).slice(0, 16).replace('T', ' ')} UTC run (${count} run(s) missed)` };
  }
  if (last?.result === 'fail') return { status: 'failed', detail: `the last run reported failure at ${iso(last.end).slice(11, 16)} UTC` };

  // A job that "succeeds" far faster than usual often did nothing.
  if (last && last.start !== undefined) {
    const earlier = ended.slice(0, -1).filter((r) => r.result === 'success' && r.start !== undefined).map((r) => r.end - r.start).sort((a, b) => a - b);
    const mid = earlier.length >> 1;
    const median = earlier.length % 2 ? earlier[mid] : (earlier[mid - 1] + earlier[mid]) / 2;
    const took = last.end - last.start;
    if (earlier.length >= settings.minHistory && median >= settings.minMedianMin && took < median * settings.shortRatio) {
      return { status: 'suspicious', detail: `finished in ${took} min, the usual time is ${median} min` };
    }
  }
  if (open) return { status: 'running', detail: 'a run is in progress' };
  return { status: 'ok', detail: 'on schedule' };
}

module.exports = function run({ now, scope, jobs, pings, states, settings }) {
  const at = minute(now);
  const judged = new Map(jobs.map((j) => [j.job, judge(j, pings.filter((p) => p.job === j.job), at, settings)]));
  const out = { status: 'ok', jobs: [], messages: [], pages: [], resolves: [], escalations: [], states: [] };
  if (scope !== null && !judged.has(scope)) {
    out.messages.push({ channel: settings.opsChannel, text: `:grey_question: A ping arrived for "${scope}", which is not in the job register.` });
    return { ...out, status: 'attention' };
  }
  for (const job of jobs) {
    if (scope !== null && job.job !== scope) continue;
    let { status, detail } = judged.get(job.job);
    // A job that waits for a broken upstream job is not a second problem.
    const upstream = judged.get(job.dependsOn);
    if (status === 'missed' && upstream && BAD.includes(upstream.status)) [status, detail] = ['blocked', `waiting for ${job.dependsOn}`];
    out.jobs.push({ job: job.job, status });

    const prev = states.find((s) => s.job === job.job);
    const wasBad = Boolean(prev) && BAD.includes(prev.status);
    const channel = job.channel || settings.opsChannel;
    const dedupKey = `cron:${job.job}`;
    const owner = job.owner || 'no owner';
    if (BAD.includes(status)) {
      const next = { job: job.job, status, badSince: wasBad ? prev.badSince : now, alertedAt: wasBad ? prev.alertedAt : now, escalatedAt: wasBad ? prev.escalatedAt : '' };
      let changed = !wasBad || prev.status !== status;
      if (changed) {
        next.alertedAt = now;
        out.messages.push({ channel, text: `:red_circle: ${job.job} is ${status}: ${detail}. Owner: ${owner}.` });
        if (job.critical && status !== 'suspicious') out.pages.push({ dedupKey, summary: `${job.job} ${status}: ${detail}`, source: job.job });
      } else if (at - minute(prev.alertedAt) >= settings.remindMin) {
        changed = true;
        next.alertedAt = now;
        out.messages.push({ channel, text: `:repeat: ${job.job} is still ${status} since ${next.badSince.slice(0, 16).replace('T', ' ')} UTC: ${detail}.` });
      }
      if (job.critical && !next.escalatedAt && at - minute(next.badSince) >= settings.escalateMin) {
        changed = true;
        next.escalatedAt = now;
        out.escalations.push({ to: settings.escalateTo, subject: `Critical job ${job.job} still ${status}`, text: `${job.job} has been failing since ${next.badSince.slice(0, 16).replace('T', ' ')} UTC.\n${detail}.\nOwner: ${owner}.` });
      }
      if (changed) out.states.push(next);
    } else if (status === 'ok' && wasBad) {
      // Only a finished, successful run recovers a job. A run in progress does not.
      out.messages.push({ channel, text: `:white_check_mark: ${job.job} recovered after ${at - minute(prev.badSince)} min.` });
      if (job.critical) out.resolves.push({ dedupKey });
      out.states.push({ job: job.job, status, badSince: '', alertedAt: '', escalatedAt: '' });
    }
  }
  if (out.jobs.some((j) => BAD.includes(j.status))) out.status = 'attention';
  return out;
};
