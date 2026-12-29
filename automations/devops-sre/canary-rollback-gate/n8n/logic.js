'use strict';

const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const rate = (s) => (s.requests > 0 ? s.errors / s.requests : 0);

// Two-proportion z score: how many standard errors the canary's error rate sits above the baseline's.
function zScore(c, b) {
  if (!(c.requests > 0 && b.requests > 0)) return 0;
  const p = (c.errors + b.errors) / (c.requests + b.requests);
  const se = Math.sqrt(p * (1 - p) * (1 / c.requests + 1 / b.requests));
  return se > 0 ? round((rate(c) - rate(b)) / se) : 0;
}

module.exports = function run({ request, rollout, metricsError, routes, latency, alerts, history, settings }) {
  const sum = (side) => routes.reduce((t, r) => ({ requests: t.requests + r[side].requests, errors: t.errors + r[side].errors }), { requests: 0, errors: 0 });
  const [canary, baseline] = [sum('canary'), sum('baseline')];
  const pct = (s) => round(rate(s) * 100);
  const releaseId = `${request.namespace}/${request.rollout}/${request.canaryHash}/${request.step}`;
  const stats = { canaryRequests: canary.requests, canaryErrorPct: pct(canary), baselineRequests: baseline.requests, baselineErrorPct: pct(baseline), z: zScore(canary, baseline) };
  const answer = (verdict, reasons, breach = false, waiting = false) => ({
    verdict, reasons, breach, waiting, releaseId, stats, retryAfterSeconds: verdict === 'hold' || verdict === 'ask' ? settings.retryAfterSeconds : 0,
    message: `Canary ${request.service} step ${request.step}: ${verdict.toUpperCase()}. ${reasons.join(' ')} Canary ${stats.canaryErrorPct}% errors of ${canary.requests} requests, baseline ${stats.baselineErrorPct}% of ${baseline.requests}.`,
  });

  if (rollout && (rollout.aborted || rollout.currentHash !== request.canaryHash || rollout.stableHash === request.canaryHash)) {
    return answer('stale', ['The rollout was aborted, finished or replaced since this check was requested.']);
  }

  // A canary that is clearly broken goes back at once, without waiting for more traffic or a second look.
  if (canary.requests >= settings.severeMinRequests && canary.errors >= settings.severeMinErrors && rate(canary) * 100 >= settings.severeErrorPct && rate(canary) >= 3 * rate(baseline)) {
    return answer('rollback', ['Severe error rate.'], true);
  }

  const breaches = [];
  const enough = canary.requests >= settings.minRequests && baseline.requests >= settings.minRequests;
  if (enough && (rate(canary) - rate(baseline)) * 100 >= settings.maxErrorGapPct && stats.z >= 2.58) breaches.push(`Errors are higher than baseline (z ${stats.z}).`);
  // One broken route can hide inside a healthy total. Many routes are tested, so the bar is higher.
  for (const r of routes) {
    const z = zScore(r.canary, r.baseline);
    if (r.canary.requests >= 100 && r.baseline.requests >= 100 && r.canary.errors >= 10 && (rate(r.canary) - rate(r.baseline)) * 100 >= 2 && z >= 3.29) {
      breaches.push(`Route ${r.route} fails ${pct(r.canary)}% against ${pct(r.baseline)}% (z ${z}).`);
    }
  }
  const { canaryMs, baselineMs } = latency;
  if (enough && canaryMs !== null && baselineMs !== null && canaryMs >= settings.maxLatencyRatio * baselineMs && canaryMs - baselineMs >= settings.minLatencyGapMs) {
    breaches.push(`p99 latency is ${canaryMs} ms against ${baselineMs} ms.`);
  }

  const judged = history.filter((h) => !['approved', 'declined', 'waiting'].includes(h.verdict));
  if (breaches.length) {
    // Noise rarely repeats. A second breach in a row is acted on.
    return judged.at(-1)?.breach ? answer('rollback', [...breaches, 'Second breach in a row.'], true) : answer('hold', breaches, true);
  }

  const approved = history.some((h) => h.verdict === 'approved');
  if (approved) return answer('promote', ['A person approved this step and no check is failing.']);
  if (history.some((h) => h.verdict === 'ask') && !history.some((h) => h.verdict === 'declined')) return answer('hold', ['Waiting for a person to decide.'], false, true);

  const blockers = [];
  if (metricsError) blockers.push(`Metrics could not be read: ${metricsError}.`);
  if (!rollout) blockers.push('The rollout could not be read.');
  if (!metricsError && !enough) blockers.push(`Not enough traffic yet: ${settings.minRequests} requests are needed on each side.`);
  if (rate(baseline) * 100 >= settings.severeErrorPct) blockers.push('The baseline is failing too, so this is not a fair comparison.');
  if (alerts.length) blockers.push(`Alerts are firing: ${alerts.join(', ')}.`);
  if (blockers.length) {
    let holds = 0;
    for (let i = judged.length - 1; i >= 0 && judged[i].verdict === 'hold'; i -= 1) holds += 1;
    return holds >= settings.maxHolds ? answer('ask', [...blockers, `Held ${holds} times already.`]) : answer('hold', blockers);
  }
  if (request.finalStep) return answer('ask', ['All checks pass. This is the last step before full traffic.']);
  return answer('promote', ['All checks pass.']);
};
