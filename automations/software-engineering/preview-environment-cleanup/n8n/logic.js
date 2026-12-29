'use strict';

const HOUR = 3600000;
const hoursSince = (now, then) => (Date.parse(now) - Date.parse(then)) / HOUR;

// One verdict per namespace. Anything that cannot be proved goes to a person, never to deletion.
function judge(env, settings, now) {
  if (env.protected || !env.namespace.startsWith(settings.namespacePrefix)) return { verdict: 'keep', reason: 'protected' };
  if (env.phase === 'Terminating') return { verdict: 'review', reason: 'stuck in Terminating, check its finalizers' };
  if (env.prNumber === null) return { verdict: 'review', reason: 'no pull request number' };
  if (!env.pr) return { verdict: 'review', reason: `pull request #${env.prNumber} could not be read` };
  if (env.keepUntil !== null && !/^\d{4}-\d{2}-\d{2}$/.test(env.keepUntil)) return { verdict: 'review', reason: `keep-until "${env.keepUntil}" is not a date (YYYY-MM-DD)` };
  if (env.keepUntil !== null && env.keepUntil >= now.slice(0, 10)) return { verdict: 'keep', reason: `kept until ${env.keepUntil}` };
  if (env.pr.state === 'closed') {
    const hours = Math.floor(hoursSince(now, env.pr.closedAt));
    if (hours < settings.graceHours) return { verdict: 'keep', reason: 'closed too recently' };
    return { verdict: 'delete', reason: `#${env.prNumber} ${env.pr.merged ? 'merged' : 'closed'} ${hours} hours ago` };
  }
  const idleDays = Math.floor(hoursSince(now, env.deployedAt) / 24);
  if (idleDays < settings.idleDays) return { verdict: 'keep', reason: 'recently deployed' };
  const running = env.deployments.filter((d) => d.replicas > 0);
  if (!running.length) return { verdict: 'keep', reason: 'already asleep' };
  // A warning only counts if it was sent after the latest deployment.
  if (env.warnedAt === null || Date.parse(env.warnedAt) < Date.parse(env.deployedAt)) return { verdict: 'warn', idleDays };
  if (hoursSince(now, env.warnedAt) < settings.noticeHours) return { verdict: 'keep', reason: 'warned, waiting out the notice' };
  return { verdict: 'sleep', idleDays, running };
}

module.exports = function run({ now, settings, environments, branches }) {
  const deletions = [], warnings = [], sleeps = [], review = [];
  let kept = 0;
  const ours = branches.filter((b) => b.name.startsWith(settings.branchPrefix) && !b.default && !b.protected);
  for (const env of environments) {
    const v = judge(env, settings, now);
    const base = { namespace: env.namespace, prNumber: env.prNumber };
    if (v.verdict === 'keep') kept += 1;
    if (v.verdict === 'review') review.push({ name: env.namespace, reason: v.reason });
    if (v.verdict === 'delete') {
      const branch = ours.find((b) => b.name === `${settings.branchPrefix}${env.prNumber}`);
      deletions.push({ ...base, reason: v.reason, closedAt: env.pr.closedAt, branchId: branch ? branch.id : null, branchName: branch ? branch.name : null });
    }
    if (v.verdict === 'warn') {
      warnings.push({ ...base, idleDays: v.idleDays,
        comment: `The preview environment \`${env.namespace}\` has not been deployed for ${v.idleDays} days. It will be scaled to zero in ${settings.noticeHours} hours. Push a commit, or set the namespace annotation preview/keep-until to a date, to keep it running.` });
    }
    if (v.verdict === 'sleep') for (const d of v.running) sleeps.push({ ...base, deployment: d.name, replicas: d.replicas, idleDays: v.idleDays });
  }
  for (const b of ours) {
    const number = b.name.slice(settings.branchPrefix.length);
    if (!environments.some((e) => String(e.prNumber) === number)) review.push({ name: b.name, reason: 'database branch has no namespace' });
  }
  deletions.sort((a, b) => (a.closedAt < b.closedAt ? -1 : a.closedAt > b.closedAt ? 1 : a.namespace < b.namespace ? -1 : 1));
  const deferred = Math.max(0, deletions.length - settings.maxDeletes);
  const chosen = deletions.slice(0, settings.maxDeletes);
  const lines = chosen.map((d) => `- ${d.namespace}: ${d.reason}${d.branchName ? `, with database branch ${d.branchName}` : ''}`);
  return {
    deletions: chosen, deferred, warnings, sleeps, review, kept,
    approvalMessage: chosen.length ? `Delete ${chosen.length} preview environment(s)? This cannot be undone.\n${lines.join('\n')}` : '',
    reviewMessage: review.length ? `Preview environments that need a person:\n${review.map((r) => `- ${r.name}: ${r.reason}`).join('\n')}` : '',
    summary: `${environments.length} preview(s): ${chosen.length} to delete, ${warnings.length} to warn, ${sleeps.length} deployment(s) to scale down, ${review.length} to check, ${kept} kept, ${deferred} deferred.`,
  };
};
