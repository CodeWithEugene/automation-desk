'use strict';

const TEST_PATH = /(^|\/)(tests?|fixtures?|examples?|testdata|docs)\//i;
const DEADLINE = { P1: 60, P2: 240, P3: 1440, P4: 0 };

// The longest matching prefix wins, so a row for "github_" covers every GitHub token type. "*" is the fallback.
function playbookFor(rows, type) {
  const hits = rows.filter((r) => r.secretType !== '*' && type.startsWith(r.secretType)).sort((a, b) => b.secretType.length - a.secretType.length);
  return hits[0] ?? rows.find((r) => r.secretType === '*') ?? null;
}

module.exports = function run(data) {
  const { now, repo, number, alert, visibility, locations, author, committedAt, playbooks, settings } = data;
  const book = playbookFor(playbooks, alert.secretType);
  const critical = book?.critical === 'yes';
  const isPublic = visibility === 'public' || alert.publiclyLeaked;
  const testOnly = locations.length > 0 && locations.every((l) => l.path && TEST_PATH.test(l.path));
  const exposureHours = Math.max(0, Math.floor((Date.parse(now) - Date.parse(committedAt ?? alert.createdAt)) / 3600000));
  const reasons = [`Validity reported by GitHub: ${alert.validity}`, isPublic ? 'Publicly exposed' : `Repository is ${visibility}`];
  if (critical) reasons.push(`${book.provider} keys are marked critical`);
  if (alert.bypassedBy) reasons.push(`Push protection was bypassed by ${alert.bypassedBy}`);
  if (!book) reasons.push('No playbook row matches this secret type');

  let severity, route;
  if (alert.validity === 'inactive') [severity, route] = ['P4', 'close'];
  else if (testOnly && alert.validity !== 'active' && !isPublic) {
    [severity, route] = ['P3', 'review'];
    reasons.push('Every location is a test, example or docs path');
  } else {
    if (alert.validity === 'active') severity = isPublic || critical ? 'P1' : 'P2';
    else if (isPublic) severity = critical ? 'P1' : 'P2';
    else severity = critical ? 'P2' : 'P3';
    route = book?.revoker === 'github' ? 'revoke' : 'rotate';
  }

  const owner = book?.owner || settings.securityOwner;
  const ownerChannel = book?.channel || settings.securityChannel;
  const steps = book?.steps || 'Find who owns this credential, issue a new one, replace it everywhere, then disable the old one at the provider.';
  const who = author ? ` by ${author}` : '';
  const summary = `${severity} leaked ${alert.secretType} in ${repo} (alert #${number})`;
  const message = [`${summary}. Exposed for ${exposureHours} hour(s)${who}.`, ...reasons.map((r) => `- ${r}`), `Owner: ${owner}`, `Do now: ${steps}`, alert.url].join('\n');
  return { severity, route, deadlineMinutes: DEADLINE[severity], owner, ownerChannel, exposureHours, reasons, steps, summary, message };
};
