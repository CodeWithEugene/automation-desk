'use strict';

const BASE = { informational: 0, low: 10, medium: 30, high: 50, critical: 70 };
const ASSET = { crown: 20, high: 10, unknown: 5 };

module.exports = function run({ now, alert, asset, privileged, history, allowlisted, vt, abuse }) {
  let score = BASE[alert.level];
  const reasons = [`rule level ${alert.level}`];
  const add = (points, why) => { score += points; reasons.push(`+${points} ${why}`); };

  // Verdict on the source. Either service alone can raise it.
  const checked = alert.isPublic && (vt !== null || abuse !== null);
  const bad = (abuse !== null && abuse.score >= 75) || (vt !== null && vt.malicious >= 5);
  const doubtful = (abuse !== null && abuse.score >= 25) || (vt !== null && vt.malicious >= 1);
  let verdict = 'internal';
  if (alert.isPublic) verdict = bad ? 'malicious' : doubtful ? 'suspicious' : checked ? 'no reports' : 'not checked';
  if (verdict === 'malicious') add(25, 'source reported as malicious');
  if (verdict === 'suspicious') add(10, 'source has some reports');
  const missing = alert.isPublic && (vt === null || abuse === null);
  if (missing) reasons.push('a reputation service did not answer');

  if (ASSET[asset.criticality]) add(ASSET[asset.criticality], `asset criticality ${asset.criticality}`);
  if (privileged) add(15, 'privileged account');
  if (history.sameSource >= 5) add(10, `${history.sameSource} other alerts from this source in 24 hours`);
  if (history.hostRules >= 3) add(10, `${history.hostRules} different rules fired on this host in 24 hours`);
  score = Math.min(score, 100);

  let priority = score >= 80 ? 'p1' : score >= 55 ? 'p2' : score >= 30 ? 'p3' : 'closed';
  if (priority === 'closed' && missing) { priority = 'p3'; reasons.push('kept for review because the source could not be checked'); }
  if (allowlisted) {
    // An approved scanner explains noise, but never a critical rule.
    if (alert.level === 'critical') { priority = 'p2'; reasons.push('source is allowlisted, but the rule is critical'); }
    else { priority = 'closed'; reasons.push('source is on the allowlist'); }
  }

  const offerBlock = priority === 'p1' && verdict === 'malicious' && !allowlisted && !(abuse && abuse.whitelisted);
  const summary = `${priority.toUpperCase()} ${alert.title || alert.ruleId} on ${alert.host}`;
  const rep = !alert.isPublic ? 'not a public address'
    : `AbuseIPDB ${abuse ? `${abuse.score}/100${abuse.usage ? `, ${abuse.usage}` : ''}` : 'no answer'}; VirusTotal ${vt ? `${vt.malicious} engines` : 'no answer'}`;
  const evidence = [`${summary} (score ${score})`, `Alert ${alert.id}, rule ${alert.ruleId}, user ${alert.user || 'none'}`,
    `Source ${alert.srcip || 'none'}: ${verdict}. ${rep}`, `Asset: ${asset.criticality}, owner ${asset.owner || 'unknown'}`, `Why: ${reasons.join('; ')}`].join('\n');
  return {
    alertId: alert.id, priority, score, verdict, reasons, summary, evidence, offerBlock, ip: alert.srcip,
    page: priority === 'p1' ? { event_action: 'trigger', dedup_key: `siem|${alert.host}|${alert.ruleId}`, payload: { summary, source: alert.host, severity: 'critical', timestamp: now } } : null,
    block: offerBlock ? { mode: 'block', configuration: { target: alert.srcip.includes(':') ? 'ip6' : 'ip', value: alert.srcip }, notes: `SIEM alert ${alert.id}` } : null,
  };
};
