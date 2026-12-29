'use strict';

const plain = (s) => s.toLowerCase().split(/\s+/).filter(Boolean).join(' ');
const digits = (s) => (s.match(/[0-9]/g) ?? []).length;
// Engineering needs the fault, not the person: e-mail addresses and long numbers stay in Zendesk.
const redact = (s) => s.split(/\s+/).filter(Boolean).map((w) => (/.@./.test(w) ? '[email]' : digits(w) >= 9 ? '[number]' : w)).join(' ');

// The day customers got the fix: the last release, or the resolution when the team uses no versions. Null while a version is unreleased.
function fixedOn(issue) {
  if (!issue.fixVersions.length) return issue.resolvedAt.slice(0, 10);
  if (issue.fixVersions.some((v) => !v.released || !v.releaseDate)) return null;
  return issue.fixVersions.map((v) => v.releaseDate).sort().at(-1);
}

function impact({ key, done }, ticket, links, threshold) {
  const before = new Set(links.filter((l) => l.issueKey === key).map((l) => l.customerKey));
  const customers = before.size + (before.has(ticket.customerKey) ? 0 : 1);
  return { key, done, customers, raise: before.size < threshold && customers >= threshold };
}

module.exports = function run({ ticket, conversation, error, report, candidates, verdicts, links, settings }) {
  const said = plain(conversation);
  const proven = (f) => Boolean(f && f.text.trim() && plain(f.quote).length >= 5 && said.includes(plain(f.quote)));
  const r = report ?? { summary: ticket.subject, steps: [], actual: null, expected: null, environment: null, workaround: null, errorText: '', blocking: false };
  const steps = r.steps.filter(proven);
  const [actual, expected, environment, workaround] = [r.actual, r.expected, r.environment, r.workaround].map((f) => (proven(f) ? f : null));
  const errorText = plain(r.errorText).length >= 8 && said.includes(plain(r.errorText)) ? r.errorText.trim() : '';

  const missing = [
    ...(steps.length ? [] : ['the steps that lead to the problem']),
    ...(actual ? [] : ['what happens, with the exact error text']),
    ...(environment ? [] : ['the app version, and the browser or device']),
  ];

  const same = (c) => verdicts.find((v) => v.key === c.key)?.same ?? 'unsure';
  const possible = candidates.filter((c) => same(c) !== 'no').sort((a, b) => Number(a.done) - Number(b.done)); // open issues first, newest first within each
  const proof = (c) => same(c) === 'yes' && errorText !== '' && plain(`${c.summary} ${c.description}`).includes(plain(errorText));
  const strong = possible.find(proof) ?? null;

  let outcome, target = null, regressionOf = null, reason;
  if (error || !report) [outcome, reason] = ['manual', error ?? 'no report was extracted'];
  else if (strong) {
    const fixed = strong.done && settings.fixedResolutions.includes(strong.resolution);
    const day = fixed ? fixedOn(strong) : null;
    if (!strong.done || (fixed && day === null)) [outcome, target, reason] = ['link', strong.key, `same error text as ${strong.key}`];
    else if (!fixed) [outcome, target, reason] = ['closed', strong.key, `${strong.key} was closed as ${strong.resolution || 'unresolved'}`];
    else if (ticket.lastReportAt.slice(0, 10) <= day) [outcome, target, reason] = ['fixed', strong.key, `${strong.key} was fixed on ${day} and the customer last wrote on ${ticket.lastReportAt.slice(0, 10)}`];
    else [outcome, regressionOf, reason] = ['create', strong.key, `${strong.key} was fixed on ${day} but the fault is back`];
  }
  if (!outcome && missing.length) [outcome, reason] = ['ask', `missing: ${missing.join('; ')}`];
  if (!outcome && possible.length) [outcome, target, reason] = ['confirm', possible[0].key, `may be the same as ${possible[0].key}`];
  if (!outcome) [outcome, reason] = ['create', candidates.length ? 'no existing issue matches' : 'the search found no similar issue'];

  const blocked = r.blocking && !workaround;
  const priority = blocked ? 'high' : 'medium';
  const match = target ? impact(candidates.find((c) => c.key === target), ticket, links, settings.raiseAtCustomers) : null;
  const description = [
    `*What happens*\n${actual ? redact(actual.text) : 'Not stated'}`,
    `*What should happen*\n${expected ? redact(expected.text) : 'Not stated'}`,
    `*Steps to reproduce*\n${steps.map((s, i) => `${i + 1}. ${redact(s.text)}`).join('\n') || 'Not stated'}`,
    `*Environment*\n${environment ? redact(environment.text) : 'Not stated'}`,
    ...(errorText ? [`*Error text*\n${redact(errorText)}`] : []),
    `*Workaround*\n${workaround ? redact(workaround.text) : 'None known'}`,
    `*Impact*\n${blocked ? 'The customer cannot work.' : 'The customer can still work.'} Plan: ${ticket.tier}.`,
    ...(regressionOf ? [`*Regression*\n${regressionOf} was marked as fixed.`] : []),
    `*Source*\n${ticket.url}`,
  ].join('\n\n');
  const title = [...redact(r.summary)].slice(0, 200).join('') || `Bug from ticket ${ticket.id}`;

  const ask = `Hello,\n\nTo pass this to our engineers we still need:\n${missing.map((m) => `- ${m}`).join('\n')}\n\nA screenshot or a short recording helps too.`;
  const note = {
    manual: `Bug escalation needs a person: ${reason}. Nothing was sent to engineering. Search Jira and file the bug by hand, or add the tag again to retry.`,
    ask: `Not sent to engineering yet, because the ticket does not say:\n${missing.map((m) => `- ${m}`).join('\n')}\n\nDraft for the customer:\n${ask}\n\nAdd the tag again once the answer is in.`,
    fixed: `This looks like ${target}, which is already fixed (${reason}). Ask the customer to update and try again. If it still fails, add the tag again after they reply.`,
    closed: `This looks like ${target}, but ${reason}. Tell the customer, or ask engineering to reopen it. No new issue was filed.`,
    link: '', confirm: '', create: '',
  }[outcome];
  return {
    ticketId: ticket.id, outcome, reason, match, regressionOf, missing, priority,
    issue: { summary: title, description },
    comment: `Another customer reports this. Plan: ${ticket.tier}. ${blocked ? 'They cannot work.' : 'They can still work.'}${environment ? ` Environment: ${redact(environment.text)}.` : ''} ${ticket.url}`,
    question: match ? `Ticket ${ticket.id} may be the same bug as ${match.key}.\n\nTicket: ${title}\n${match.key}: ${candidates.find((c) => c.key === match.key).summary}\nWhy: ${verdicts.find((v) => v.key === match.key)?.reason || 'not compared'}\n\nIs it the same bug? Yes links the ticket. No files a new issue.` : '',
    note,
  };
};
