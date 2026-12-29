'use strict';

// "^4.17.21" means at least 4.17.21. Anything that is not a plain version (git URL, tag, range) is null.
function version(spec) {
  const m = /^[\^~>=v ]*(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$/.exec(spec ?? '');
  return m ? { n: [Number(m[1]), Number(m[2]), Number(m[3])], pre: Boolean(m[4]) } : null;
}

function bumpOf(from, to) {
  const i = [0, 1, 2].find((x) => from.n[x] !== to.n[x]);
  if (i === undefined) return 'patch';
  if (to.n[i] < from.n[i]) return 'downgrade';
  // Before 1.0.0 the minor number carries breaking changes.
  if (i === 1 && from.n[0] === 0) return 'major';
  return ['major', 'minor', 'patch'][i];
}

function judge(p, rule, now, settings) {
  const block = [];
  const review = [];
  const [from, to] = [version(p.fromSpec), version(p.toSpec)];
  const bump = !p.fromSpec ? 'new' : from && to ? bumpOf(from, to) : 'unknown';
  const fixed = p.vulnsFrom.filter((v) => !p.vulnsTo.includes(v));
  if (rule === 'hold') block.push('is on the hold list');
  if (p.vulnsTo.length) block.push(`target version has known vulnerabilities: ${p.vulnsTo.join(', ')}`);
  if (p.new?.deprecated) block.push('target version is deprecated');
  if (p.new?.installScript && p.old && !p.old.installScript) block.push('adds an install script that the current version does not have');

  if (bump === 'new') review.push('is a new dependency');
  if (bump === 'unknown') review.push(`version "${p.toSpec}" cannot be compared`);
  if (bump === 'major' || bump === 'downgrade') review.push(`is a ${bump}${bump === 'major' ? ' change' : ''}`);
  if (bump === 'minor' && !p.dev && rule !== 'trusted') review.push('is a minor change to a runtime dependency');
  if (to?.pre) review.push('target is a pre-release');
  if (!p.new) review.push('target version was not found in the registry');
  else {
    const age = Math.floor((Date.parse(now) - Date.parse(p.new.publishedAt)) / 86400000);
    // A security fix should not wait out the cooling period.
    if (age < settings.minAgeDays && !fixed.length) review.push(`was published ${age} days ago, under the ${settings.minAgeDays} day wait`);
    if (p.old && p.old.publisher !== p.new.publisher) review.push(`was published by ${p.new.publisher}, not ${p.old.publisher} as before`);
    if (p.old?.provenance && !p.new.provenance) review.push('no longer has build provenance');
  }
  return { name: p.name, from: p.fromSpec ?? '', to: p.toSpec, dev: p.dev, bump, fixes: fixed, grade: block.length ? 'block' : review.length ? 'review' : 'approve', reasons: [...block, ...review] };
}

module.exports = function run({ now, pr, packages, checks, policy, settings }) {
  const results = packages.map((p) => judge(p, policy[p.name] ?? '', now, settings));
  const failed = checks.filter((c) => c.status === 'completed' && !['success', 'neutral', 'skipped'].includes(c.conclusion)).map((c) => c.name);
  const pending = checks.filter((c) => c.status !== 'completed').map((c) => c.name);
  const security = results.some((r) => r.fixes.length);

  let decision = 'approve';
  let why = 'every update is low risk and checks pass';
  const blocked = results.filter((r) => r.grade === 'block');
  const doubtful = results.filter((r) => r.grade === 'review');
  if (blocked.length) [decision, why] = ['block', `blocked: ${blocked.map((r) => r.name).join(', ')}`];
  else if (failed.length) [decision, why] = ['block', `checks failed: ${failed.join(', ')}`];
  else if (pending.length || !checks.length) [decision, why] = ['wait', checks.length ? `waiting for checks: ${pending.join(', ')}` : 'no checks have reported yet'];
  else if (!results.length) [decision, why] = ['review', 'no dependency change could be read'];
  else if (doubtful.length) [decision, why] = ['review', `needs a person: ${doubtful.map((r) => r.name).join(', ')}`];

  const lines = results.map((r) => `- ${r.name} ${r.from || '(new)'} -> ${r.to} (${r.bump}${r.dev ? ', dev' : ''}): ${r.reasons.length ? r.reasons.join('; ') : 'low risk'}${r.fixes.length ? `. Fixes ${r.fixes.join(', ')}` : ''}`).join('\n');
  const head = `${security ? 'Security update. ' : ''}Dependency risk gate: ${why}.`;
  const vulnerable = results.some((r) => r.reasons.some((x) => x.startsWith('target version has known')));
  return {
    decision, security, packages: results, vulnerable,
    state: { approve: 'success', block: 'failure', review: 'pending', wait: 'pending' }[decision],
    description: Array.from(why).slice(0, 140).join(''),
    label: `deps:${decision}`,
    comment: `${head}\n${lines}`,
    message: `${head}\n${pr.url}\n${lines}`,
  };
};
