'use strict';

const plain = (s) => s.toLowerCase().replace(/[‘’]/g, "'").replace(/[“”]/g, '"').split(/\s+/).filter(Boolean).join(' ');
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const DAY = 86400000;

// One criterion, one state. There is no score, rank or rejection anywhere in this function.
function judge(criterion, findings, verdicts, resume, minQuoteChars) {
  const found = findings.find((f) => f.criterionId === criterion.id);
  const row = { id: criterion.id, kind: criterion.kind, text: criterion.text, state: 'not found', quote: '', why: '' };
  if (!found) return { ...row, state: 'not checked', why: 'Claude gave no answer for it' };
  if (found.finding !== 'met' && found.finding !== 'partial') return row;
  const quote = plain(found.quote);
  if ([...quote].length < minQuoteChars || !plain(resume).includes(quote)) return { ...row, state: 'unverified', why: 'the quote is not in the resume' };
  const verdict = verdicts.find((v) => v.criterionId === criterion.id);
  if (!verdict || !verdict.supported) return { ...row, state: 'unverified', quote: found.quote, why: 'the second reading did not confirm it' };
  return { ...row, state: found.finding === 'met' ? 'shown' : 'partly shown', quote: found.quote };
}

module.exports = function run({ now, application, role, criteria, findings, verdicts, error, settings }) {
  const reasons = [];
  const blocked = !role ? `no open role with id ${application.jobId}` : !criteria.length ? `role ${role.jobId} has no written criteria` : null;
  if (!blocked) {
    if (application.optOut) reasons.push('the candidate asked for no automated processing');
    const noticeDays = role.noticePostedAt ? Math.floor((Date.parse(now) - Date.parse(role.noticePostedAt)) / DAY) : -1;
    if (noticeDays < settings.minNoticeDays) reasons.push(`the notice of AI use has not been public for ${settings.minNoticeDays} days`);
    if (application.textChars < settings.minResumeChars) reasons.push(`only ${application.textChars} characters of text could be read, for example from a scanned file`);
    if (application.injection) reasons.push('the file contains text addressed to a screening tool');
    if (error) reasons.push(`Claude did not finish: ${error}`);
  }
  const status = blocked ? 'blocked' : reasons.length ? 'manual' : 'evidence';
  const rows = status === 'evidence' ? criteria.map((c) => judge(c, findings, verdicts, application.resumeText, settings.minQuoteChars)) : [];
  const mustNotShown = rows.filter((r) => r.kind === 'must' && r.state !== 'shown').map((r) => r.id);
  const attention = status === 'evidence' ? (mustNotShown.length ? 'read in full' : 'check the quotes') : status === 'manual' ? 'read in full' : null;

  const title = role ? role.title : application.jobId;
  const line = (r) => `- [${r.state}] ${r.kind === 'must' ? 'Required' : 'Nice to have'}: ${r.text}${r.quote ? `\n    "${slackSafe(r.quote)}"` : ''}${r.why ? ` (${r.why})` : ''}`;
  const note = blocked
    ? `Application ${application.id} is not processed: ${blocked}.`
    : [
      `Application ${application.id} for ${title}. Suggested reading: ${attention}.`,
      ...(status === 'manual' ? ['No AI evidence sheet:', ...reasons.map((r) => `- ${r}`)] : rows.map(line)),
      ...(application.removed > 0 ? [`${application.removed} contact or personal line(s) were removed before the AI read the text.`] : []),
      'This is not a score. "not found" means the text does not show it, not that the person lacks it. A person decides.',
    ].join('\n');
  const ackText = [
    `We received your application for ${title}. A person will read it and make every decision.`,
    status === 'evidence'
      ? 'An AI tool helped that person by marking where your resume speaks to the published criteria. It does not score, rank or reject. Reply to this email to ask for a review without it.'
      : 'No AI tool was used to assess your application.',
  ].join('\n\n');
  return { status, applicationId: application.id, jobId: application.jobId, attention, criteria: rows, mustNotShown, reasons: blocked ? [blocked] : reasons, note, ackText };
};
