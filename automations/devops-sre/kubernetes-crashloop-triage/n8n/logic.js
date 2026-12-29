'use strict';

const ADVICE = {
  'missing-config': 'A Secret or ConfigMap it needs is missing. Create it or fix the reference.',
  oom: 'The kernel killed it for using too much memory. Compare the limit with real use before raising it.',
  'bad-command': 'The command cannot be run. Check command, args and the image.',
  liveness: 'The liveness probe kills it. Check the probe delay and timeout against the real start-up time.',
  killed: 'It was killed with SIGKILL and not marked out of memory. Check node pressure and shutdown handling.',
  'exits-clean': 'It finishes with exit code 0 and is restarted. A task that ends belongs in a Job.',
  dependency: 'It cannot reach something it depends on. Fix the dependency; an older version would fail too.',
  config: 'It rejects its configuration.',
  permission: 'It is refused access.',
  'app-error': 'The application exits with an error. The log is the place to look.',
};

module.exports = function run({ now, alert, pod, events, deployment, revisions, log, reading, incident, settings }) {
  const minutes = (at) => Math.floor((Date.parse(now) - Date.parse(at)) / 60000);
  const workload = `${alert.namespace}/${deployment ? deployment.name : alert.pod}`;
  const channel = settings.channels[deployment?.team ?? ''] ?? settings.defaultChannel;
  const done = (action, verdict, extra = {}) => ({ action, verdict, workload, namespace: alert.namespace, pod: alert.pod, channel, outage: false, rollback: null, message: '', approvalText: '', ...extra });

  if (!pod) return done('quiet', 'gone');
  const c = pod.containers.find((x) => x.name === alert.container) ?? [...pod.containers].sort((a, b) => b.restarts - a.restarts)[0];
  if (!c) return done('quiet', 'gone');
  if (c.ready && (!c.finishedAt || minutes(c.finishedAt) >= 10)) return done('quiet', 'recovered');
  if (c.restarts < settings.minRestarts) return done('quiet', 'watch');

  const said = events.map((e) => e.message.toLowerCase());
  const quoted = reading && !reading.error && reading.quote.trim().length >= 10 && log.join('\n').includes(reading.quote);
  let verdict;
  if (c.waiting === 'CreateContainerConfigError' || said.some((m) => m.includes('not found') && (m.includes('secret') || m.includes('configmap')))) verdict = 'missing-config';
  else if (c.reason === 'OOMKilled') verdict = 'oom';
  else if (c.exitCode === 126 || c.exitCode === 127 || said.some((m) => m.includes('executable file not found'))) verdict = 'bad-command';
  else if ((c.exitCode === 137 || c.exitCode === 143) && events.some((e) => e.reason === 'Unhealthy' && e.message.startsWith('Liveness probe failed'))) verdict = 'liveness';
  else if (c.exitCode === 137) verdict = 'killed';
  else if (c.exitCode === 0) verdict = 'exits-clean';
  else if (quoted && ['dependency', 'config', 'permission'].includes(reading.cause)) verdict = reading.cause;
  else verdict = 'app-error';

  const outage = !!deployment && deployment.replicas > 0 && deployment.available === 0;
  if (incident && incident.verdict === verdict && minutes(incident.postedAt) < settings.repeatHours * 60 && !(outage && !incident.outage)) return done('repeat', verdict, { outage });

  const current = deployment ? revisions.find((r) => r.revision === deployment.revision) : undefined;
  const previous = current ? revisions.filter((r) => r.revision < current.revision).sort((a, b) => b.revision - a.revision)[0] : undefined;
  const fresh = !!current && pod.replicaSet === current.name && minutes(current.createdAt) <= settings.rolloutWindowMin;
  let why = null;
  if (fresh && previous) {
    if (verdict === 'dependency') why = 'the fault is in a dependency';
    else if (deployment.paused) why = 'the Deployment is paused';
    else if (deployment.gitops) why = 'it is managed by GitOps, so revert the change in Git';
    else if (settings.protectedNamespaces.includes(alert.namespace)) why = 'the namespace is protected';
  }
  const rollback = fresh && previous && !why ? { name: deployment.name, from: current.revision, to: previous.revision, fromImage: current.image, toImage: previous.image, template: previous.template } : null;

  const lines = [
    `Crash loop in ${workload}${outage ? ': no replica is available' : ''}`,
    `Container ${c.name}: ${c.restarts} restarts, exit code ${c.exitCode ?? 'unknown'}${c.reason ? ` (${c.reason})` : ''}${verdict === 'oom' ? `, memory limit ${c.memoryLimit ?? 'not set'}` : ''}`,
    `Diagnosis: ${verdict}. ${ADVICE[verdict]}`,
  ];
  if (fresh) lines.push(`It started after revision ${current.revision} (${current.image}) was rolled out ${minutes(current.createdAt)} minutes ago.${why ? ` No rollback offered: ${why}.` : ''}`);
  if (quoted) lines.push(`Log reading: ${reading.summary}`, `> ${reading.quote}`);
  else if (reading) lines.push(reading.error ? 'The log could not be read by Claude. Read it yourself.' : 'The reading of the log quoted a line that is not there, so it was dropped.');
  else lines.push('There is no log from the crashed container.');
  if (events.length) lines.push(`Last event: ${events[events.length - 1].reason}: ${events[events.length - 1].message}`);

  return done('report', verdict, {
    outage, rollback, message: lines.join('\n'),
    approvalText: rollback ? `${lines.join('\n')}\n\nRoll ${deployment.name} back from revision ${rollback.from} to ${rollback.to} (${rollback.toImage})?` : '',
  });
};
