'use strict';

const SECTIONS = [['breaking', 'Breaking changes'], ['security', 'Security'], ['added', 'Added'], ['fixed', 'Fixed'], ['changed', 'Changed'], ['reverted', 'Reverted']];
const INTERNAL = ['refactor', 'chore', 'ci', 'test', 'docs', 'build', 'style'];
const prefix = /^([A-Za-z]+)(\([^)]*\))?(!)?:\s*/;

function category(p) {
  const m = prefix.exec(p.title);
  const type = m ? m[1].toLowerCase() : '';
  if (p.labels.includes('breaking-change') || m?.[3] || p.body.includes('BREAKING CHANGE')) return 'breaking';
  if (p.labels.includes('security')) return 'security';
  if (p.title.startsWith('Revert "')) return 'reverted';
  if (type === 'feat' || p.labels.includes('enhancement')) return 'added';
  if (type === 'fix' || p.labels.includes('bug')) return 'fixed';
  return INTERNAL.includes(type) ? 'internal' : 'changed';
}

// Text that will be published must be short and must not add links or mention people.
const usable = (text, max) => typeof text === 'string' && text.trim() !== '' && Array.from(text.trim()).length <= max && !/https?:|@|\n/.test(text.trim());

function version(tag) {
  const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(tag);
  return m ? m.slice(1).map(Number) : null;
}

module.exports = function run({ repo, tag, previousTag, commits, totalCommits, pulls, ai }) {
  const warnings = [];
  // A revert of something merged in this same range means neither ever reached a user.
  const cancelled = new Set();
  for (const p of pulls) {
    const m = /^Revert "(.*)"$/.exec(p.title);
    const original = m && pulls.find((o) => o.title === m[1] && !cancelled.has(o.number));
    if (original) cancelled.add(p.number).add(original.number);
  }
  const answers = new Map((ai.entries ?? []).map((e) => [e.number, e.summary]));
  if (ai.error) warnings.push(`Claude gave no summaries (${ai.error}), so pull request titles are used`);

  const grouped = Object.fromEntries(SECTIONS.map(([k]) => [k, []]));
  const counts = { listed: 0, internal: 0, skipped: 0, cancelled: cancelled.size };
  const rejected = [];
  const firstTimers = new Set();
  for (const p of [...pulls].sort((a, b) => a.number - b.number)) {
    if (cancelled.has(p.number)) continue;
    if (p.labels.includes('skip-changelog')) { counts.skipped += 1; continue; }
    const kind = category(p);
    if (kind === 'internal') { counts.internal += 1; continue; }
    let summary = answers.get(p.number);
    if (!usable(summary, 200)) {
      if (summary !== undefined) rejected.push(p.number);
      summary = p.title.replace(prefix, '');
    }
    grouped[kind].push(`- ${summary.trim()} (#${p.number}) by ${p.isBot ? p.author : `@${p.author}`}`);
    counts.listed += 1;
    if (!p.isBot && ['FIRST_TIMER', 'FIRST_TIME_CONTRIBUTOR'].includes(p.association)) firstTimers.add(p.author);
  }
  if (rejected.length) warnings.push(`Claude's text for #${rejected.join(', #')} was rejected, so the title is used`);

  // Only the first-parent line is checked: commits inside a merged branch belong to their pull request.
  const bySha = new Map(commits.map((c) => [c.sha, c]));
  const merged = new Set(pulls.map((p) => p.mergeSha));
  const direct = [];
  for (let c = commits.at(-1); c; c = bySha.get(c.parent)) {
    if (!merged.has(c.sha)) direct.push(`${c.sha.slice(0, 7)} ${c.message}`);
  }
  if (direct.length) warnings.push(`${direct.length} commit(s) reached the branch without a matched pull request: ${direct.slice(0, 5).join('; ')}`);
  if (totalCommits > commits.length) warnings.push(`Only ${commits.length} of ${totalCommits} commits were read`);

  const [was, now] = [version(previousTag), version(tag)];
  if (was && now && grouped.breaking.length && now[0] === was[0] && (was[0] > 0 || now[1] === was[1])) {
    warnings.push(`${tag} has breaking changes but is not a ${was[0] > 0 ? 'major' : 'minor'} version after ${previousTag}`);
  }

  const parts = [];
  if (usable(ai.highlight, 400) && counts.listed) parts.push(ai.highlight.trim());
  for (const [key, title] of SECTIONS) if (grouped[key].length) parts.push(`## ${title}\n${grouped[key].join('\n')}`);
  if (firstTimers.size) parts.push(`## New contributors\n${[...firstTimers].sort().map((a) => `- @${a}`).join('\n')}`);
  parts.push(`**Full changes:** https://github.com/${repo}/compare/${previousTag}...${tag}`);
  const body = parts.join('\n\n');
  const status = counts.listed ? 'draft' : 'empty';
  const warningText = warnings.map((w) => `- ${w}`).join('\n');
  return {
    status, tag, body, warnings, counts,
    approvalText: status === 'draft' ? `Release notes for ${repo} ${tag} are saved as a draft (${counts.listed} changes, ${counts.internal} internal left out).${warnings.length ? `\nCheck first:\n${warningText}` : ''}\nPublish the release?` : '',
    message: status === 'empty' ? `${repo} ${tag}: nothing user-facing since ${previousTag}, so no release notes were drafted.${warnings.length ? `\n${warningText}` : ''}` : `${repo} ${tag} is released: ${counts.listed} changes since ${previousTag}.`,
  };
};
