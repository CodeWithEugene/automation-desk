'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const median = (list) => { const s = [...list].sort((a, b) => a - b); const m = s.length >> 1; return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2; };
const slack = (t) => t.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
const CATEGORIES = ['dependency', 'code', 'config', 'capacity', 'data', 'unknown'];

// Claude's explanation is used only when it can be checked against the lines it was given.
function explain(analysis, samples) {
  const ok = analysis && !analysis.error && CATEGORIES.includes(analysis.category) && Array.isArray(analysis.quotes) && analysis.quotes.length > 0
    && analysis.quotes.every((q) => q.length >= 8 && samples.some((s) => s.example.includes(q)));
  return ok ? `Likely ${analysis.category}: ${analysis.summary} ${analysis.probableCause}` : 'No reliable summary. Read the sample lines.';
}

module.exports = function run({ now, metricsError, services, open, deploys, known, tier1, settings }) {
  const out = { status: 'ok', services: [], alerts: [], pages: [], resolves: [], tickets: [], rows: [], signatures: [], allClear: [], warning: '' };
  if (metricsError) return { ...out, status: 'blind', warning: `:warning: The error watch could not read Loki, so nothing was checked: ${metricsError}` };

  for (const s of services) {
    const usual = median(s.history);
    const mad = median(s.history.map((v) => Math.abs(v - usual)));
    const base = Math.max(usual, 1);
    const ratio = round(s.current / base);
    const prior = open.find((o) => o.service === s.service);
    const spike = s.current >= settings.minErrors && s.current >= settings.minRatio * base
      && s.current > usual + settings.minDeviations * Math.max(mad, 1) && s.current >= settings.yesterdayRatio * s.yesterday;

    // While a spike is open the recent median rises with it, so recovery is judged against the baseline saved when it began.
    if (prior && !spike && s.current < Math.max(settings.minErrors, 1.5 * prior.baseline)) {
      out.services.push({ service: s.service, verdict: 'recovered', ratio });
      out.allClear.push({ text: `:white_check_mark: ${s.service} is back to ${s.current} errors in 10 min (peak ${prior.peak}).` });
      out.rows.push({ service: s.service, status: 'closed', peak: prior.peak, baseline: prior.baseline, severity: prior.severity, at: now });
      if (prior.severity === 'critical') out.resolves.push({ dedupKey: `errors:${s.service}` });
      continue;
    }

    const known_ = known.filter((k) => k.service === s.service);
    const count = (list) => list.reduce((t, x) => t + x.count, 0);
    const mutedLines = count(s.samples.filter((x) => known_.some((k) => k.signature === x.signature && k.muted)));
    const fresh = s.samples.filter((x) => !known_.some((k) => k.signature === x.signature));
    const freshShare = s.sampled > 0 ? count(fresh) / s.sampled : 0;
    let verdict = 'normal';
    if (prior) verdict = s.current >= 2 * prior.peak ? 'worse' : 'ongoing';
    else if (spike) verdict = s.sampled > 0 && mutedLines >= 0.9 * s.sampled ? 'muted' : 'spike';
    out.services.push({ service: s.service, verdict, ratio });
    if (verdict !== 'spike' && verdict !== 'worse') continue;

    const severity = tier1.includes(s.service) && ratio >= settings.criticalRatio ? 'critical'
      : ratio >= settings.criticalRatio || freshShare >= settings.newShare ? 'high' : 'medium';
    const deploy = deploys.filter((d) => d.service === s.service)
      .map((d) => ({ ...d, age: (Date.parse(now) - Date.parse(d.at)) / 60000 }))
      .filter((d) => d.age >= 0 && d.age <= settings.deployMinutes).sort((a, b) => a.age - b.age)[0];
    const lines = [
      `:rotating_light: ${severity.toUpperCase()} ${s.service}${verdict === 'worse' ? ' is getting worse' : ''}: ${s.current} errors in 10 min, usual ${usual} (${ratio}x).`,
      ...(deploy ? [`Deploy ${slack(deploy.version)} went out ${Math.round(deploy.age)} min ago.`] : []),
      slack(explain(s.analysis, s.samples)),
      ...s.samples.slice(0, 3).map((x) => `• ${x.count}x ${slack(x.signature)}`),
    ];
    out.alerts.push({ text: lines.join('\n') });
    out.rows.push({ service: s.service, status: 'open', peak: s.current, baseline: prior ? prior.baseline : usual, severity, at: now });
    if (severity === 'critical') out.pages.push({ dedupKey: `errors:${s.service}`, summary: `${s.service}: ${s.current} errors in 10 min, ${ratio}x usual`, source: s.service });
    if (verdict === 'spike' && severity !== 'medium' && fresh.length && freshShare >= settings.newShare) {
      out.tickets.push({ summary: `New error in ${s.service}: ${fresh[0].signature.slice(0, 80)}`, description: [...lines, '', ...fresh.map((x) => x.example)].join('\n') });
    }
    out.signatures.push(...fresh.map((x) => ({ service: s.service, signature: x.signature, muted: 'no', firstSeen: now })));
  }
  if (out.alerts.length) out.status = 'spiking';
  return out;
};
