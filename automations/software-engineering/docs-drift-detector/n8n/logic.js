'use strict';

const MARKER = '<!-- docs-drift -->';

// Claude only advises. A finding counts when it names a real candidate line and quotes words that are in it.
function sort(candidates, answer) {
  const stale = [], unsure = [];
  if (!candidates.length) return { stale, unsure };
  const failed = !answer || answer.error !== undefined || !Array.isArray(answer.findings);
  for (const c of candidates) {
    const at = { path: c.path, line: c.line, name: c.name };
    const found = failed ? [] : answer.findings.filter((f) => f.id === c.id);
    if (failed) unsure.push({ ...at, why: 'the model gave no usable answer' });
    else if (found.length !== 1) unsure.push({ ...at, why: found.length ? 'judged twice' : 'not judged' });
    else if (found[0].stale === false) continue;
    else if (typeof found[0].quote !== 'string' || !found[0].quote.trim() || !c.text.includes(found[0].quote)) unsure.push({ ...at, why: 'the quoted words are not on that line' });
    else stale.push({ ...at, quote: found[0].quote, replacement: String(found[0].replacement ?? '').trim(), reason: String(found[0].reason ?? '').trim() });
  }
  return { stale, unsure };
}

module.exports = function run({ pr, skip, truncated, overflow, candidates, answer, commentId }) {
  const { stale, unsure } = skip ? { stale: [], unsure: [] } : sort(candidates, answer);
  const gaps = [];
  if (!skip && overflow > 0) gaps.push(`${overflow} more matching line(s) were not checked`);
  if (!skip && truncated) gaps.push('the file list or document list was cut short');

  let state = 'success';
  let description = 'No documentation mentions a removed name.';
  if (skip) description = 'Skipped by the docs-not-needed label.';
  else if (stale.length) { state = 'failure'; description = `${stale.length} documentation line(s) are now out of date.`; }
  else if (unsure.length || gaps.length) { state = 'pending'; description = 'A person needs to check the documentation.'; }
  else if (candidates.length) description = `${candidates.length} mention(s) checked, all still correct.`;

  let comment = '';
  if (stale.length || unsure.length || gaps.length) {
    const parts = [MARKER, `**Documentation check:** ${description}`];
    if (stale.length) parts.push('', ...stale.map((s) => `- \`${s.path}\` line ${s.line} still says "${s.quote}" (\`${s.name}\` was removed). ${s.reason}${s.replacement ? `\n  Suggested line: ${s.replacement}` : ''}`));
    if (unsure.length) parts.push('', 'Please check these by hand:', ...unsure.map((u) => `- \`${u.path}\` line ${u.line} mentions \`${u.name}\`: ${u.why}.`));
    if (gaps.length) parts.push('', `Not covered: ${gaps.join('; ')}.`);
    parts.push('', 'Fix the lines and push, or add the label docs-not-needed.');
    comment = parts.join('\n');
  } else if (commentId !== null) {
    comment = `${MARKER}\n**Documentation check:** resolved. ${description}`;
  }
  const commentAction = !comment ? 'none' : commentId === null ? 'create' : 'update';
  return { repo: pr.repo, number: pr.number, sha: pr.sha, state, description, stale, unsure, comment, commentAction, commentId, needsPerson: state === 'pending' };
};
