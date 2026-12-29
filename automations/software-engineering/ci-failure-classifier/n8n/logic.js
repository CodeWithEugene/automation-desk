'use strict';

const INFRA_REASONS = ['runner_system_failure', 'stuck_or_timeout_failure', 'scheduler_failure', 'runner_unsupported'];
const minutes = (now, then) => (Date.parse(now) - Date.parse(then)) / 60000;
const shape = (line) => line.replace(/[0-9]+/g, '#').trim().slice(0, 160);

// Fixed rules first, in order of caution: a real code error is never mistaken for bad luck.
function classify(job, answer) {
  const rule = (kind, evidence) => ({ kind, evidence, by: 'rules', signature: `${kind}:${shape(evidence)}` });
  if (INFRA_REASONS.includes(job.reason)) return rule('infra', job.reason);
  for (const kind of ['code', 'resource', 'infra', 'dependency']) if (job.hits[kind] !== null) return rule(kind, job.hits[kind]);
  if (job.reason === 'job_execution_timeout') return rule('timeout', job.reason);
  const said = (answer && Array.isArray(answer.jobs) ? answer.jobs : []).filter((a) => a.id === job.id);
  const a = said.length === 1 ? said[0] : null;
  if (a && ['code', 'infra', 'dependency'].includes(a.class) && typeof a.quote === 'string' && a.quote.trim() && job.tail.includes(a.quote)) {
    return { kind: a.class, evidence: a.quote, by: 'model', signature: `${a.class}:${shape(a.quote)}` };
  }
  return { kind: 'unknown', evidence: job.logRead ? 'no known signature' : 'the log could not be read', by: 'none', signature: `unknown:${job.name}` };
}

function decide(job, found, data) {
  const { now, settings, history, project, pipeline } = data;
  const onDefault = pipeline.ref === project.defaultBranch;
  const same = history.filter((h) => h.kind === 'failure' && h.signature === found.signature);
  if (!onDefault && found.kind !== 'unknown' && same.some((h) => h.ref === project.defaultBranch && h.job === job.name && minutes(now, h.at) <= settings.brokenHours * 60)) {
    return { action: 'inherited', why: `the same failure is already on ${project.defaultBranch}` };
  }
  if (found.kind === 'infra' && found.by === 'rules') {
    const others = new Set(same.filter((h) => h.pipelineId !== pipeline.id && minutes(now, h.at) <= settings.stormMinutes).map((h) => h.pipelineId));
    if (others.size + 1 >= settings.stormPipelines) return { action: 'incident', why: `${others.size + 1} pipelines hit this within ${settings.stormMinutes} minutes` };
    if (job.attempts < settings.maxRetries) return { action: 'retry', why: 'infrastructure failure' };
    return { action: 'platform', why: `still failing after ${job.attempts} retries` };
  }
  if (found.kind === 'code' && job.attempts === 0) {
    const recoveries = history.filter((h) => h.kind === 'recovered' && h.job === job.name && minutes(now, h.at) <= settings.flakyDays * 1440).length;
    if (recoveries >= settings.flakyRecoveries) return { action: 'retry', why: `this job passed on retry ${recoveries} times in ${settings.flakyDays} days` };
  }
  if (found.kind === 'resource' || found.kind === 'timeout') return { action: 'platform', why: 'a retry would fail the same way' };
  if (found.kind === 'infra') return { action: 'platform', why: 'only the model says infrastructure, so it is not retried' };
  return { action: 'author', why: found.kind === 'unknown' ? 'needs a person to read the log' : 'the change needs fixing' };
}

module.exports = function run(data) {
  const { project, pipeline, jobs, history, answer } = data;
  const seen = new Set(history.filter((h) => h.kind === 'failure').map((h) => h.jobId));
  const results = jobs.filter((j) => !seen.has(j.id)).map((job) => {
    const found = classify(job, answer);
    return { id: job.id, name: job.name, class: found.kind, by: found.by, evidence: found.evidence, signature: found.signature, ...decide(job, found, data) };
  });
  const pick = (...actions) => results.filter((r) => actions.includes(r.action));
  const line = (r) => `- ${r.name}: ${r.class} (${r.why}). Evidence: ${r.evidence}`;
  const onDefault = pipeline.ref === project.defaultBranch;
  const forAuthor = pick('author', 'inherited');
  const comment = pipeline.mr !== null && forAuthor.length ? `Pipeline ${pipeline.id} failed.\n${forAuthor.map(line).join('\n')}` : '';
  const platform = pick('platform', 'incident');
  const platformAlert = platform.length ? `CI problem in ${project.path}, pipeline ${pipeline.id}:\n${platform.map(line).join('\n')}\n${pipeline.url}` : '';
  const broken = onDefault ? pick('author') : [];
  const orphan = !onDefault && pipeline.mr === null ? pick('author') : [];
  const teamAlert = broken.length || orphan.length
    ? `${broken.length ? `${project.defaultBranch} is broken in ${project.path}` : `A branch build failed in ${project.path} (${pipeline.ref})`}:\n${[...broken, ...orphan].map(line).join('\n')}\n${pipeline.url}` : '';
  return {
    projectId: project.id, mr: pipeline.mr, results, retries: pick('retry').map((r) => ({ id: r.id, name: r.name })),
    comment, platformAlert, teamAlert,
    rows: results.map((r) => ({ at: data.now, kind: 'failure', project: project.path, pipelineId: pipeline.id, jobId: r.id, job: r.name, ref: pipeline.ref, class: r.class, signature: r.signature, action: r.action })),
  };
};
