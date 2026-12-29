'use strict';

// Weekdays after the date of `from`, up to and including the date of `to`.
function workingDays(from, to) {
  let n = 0;
  const end = Date.parse(to.slice(0, 10));
  for (let t = Date.parse(from.slice(0, 10)) + 86400000; t <= end; t += 86400000) {
    const day = new Date(t).getUTCDay();
    if (day !== 0 && day !== 6) n += 1;
  }
  return n;
}

const latest = (list) => list.filter(Boolean).sort().at(-1) ?? null;
const WHY = { conflict: 'has merge conflicts', checks: 'has failing checks', changes: 'has review feedback to answer', review: 'is waiting for your review', merge: 'is approved and not merged', unassigned: 'has no reviewer' };

// Who has to move next, why, and since when.
function ball(pr, ignore) {
  const person = (l) => l && l !== pr.author && !ignore.includes(l);
  const reviews = pr.reviews.filter((r) => person(r.author));
  const authorAt = latest([pr.createdAt, pr.lastCommitAt, ...[...pr.comments, ...pr.reviews].filter((c) => c.author === pr.author).map((c) => c.at)]);
  const reviewAt = latest([...reviews, ...pr.comments.filter((c) => person(c.author))].map((r) => r.at));
  if (pr.mergeable === 'CONFLICTING') return { role: 'author', why: 'conflict', who: [pr.author], since: authorAt };
  if (pr.checks === 'FAILURE' || pr.checks === 'ERROR') return { role: 'author', why: 'checks', who: [pr.author], since: authorAt };
  if (pr.decision === 'APPROVED') return { role: 'merge', why: 'merge', who: [pr.author], since: latest(reviews.filter((r) => r.state === 'APPROVED').map((r) => r.at)) ?? authorAt };
  if (pr.requested.length) return { role: 'reviewer', why: 'review', who: pr.requested, since: authorAt };
  if (reviewAt && reviewAt > authorAt) return { role: 'author', why: 'changes', who: [pr.author], since: reviewAt };
  const reviewers = [...new Set(reviews.map((r) => r.author))].sort();
  if (reviewers.length) return { role: 'reviewer', why: 'review', who: reviewers, since: authorAt };
  return { role: 'lead', why: 'unassigned', who: [], since: authorAt };
}

module.exports = function run({ now, repo, prs, log, team, settings }) {
  const perPerson = new Map();
  const rows = [];
  const escalations = [];
  const closes = [];
  const counts = { open: prs.length, skipped: 0, moving: 0, nudged: 0, quiet: 0 };
  const limit = { reviewer: settings.reviewerDays, author: settings.authorDays, merge: settings.mergeDays, lead: settings.reviewerDays };
  const row = (pr, kind, to, detail) => rows.push({ loggedAt: now, prNumber: pr.number, kind, to, detail });

  for (const pr of [...prs].sort((a, b) => a.number - b.number)) {
    if (pr.draft || pr.labels.some((l) => settings.holdLabels.includes(l))) { counts.skipped += 1; continue; }
    const b = ball(pr, settings.ignoreUsers);
    const age = workingDays(b.since, now);
    if (age < limit[b.role]) { counts.moving += 1; continue; }
    // Only reminders sent since the ball last moved count. A reply or a push starts again.
    const past = log.filter((l) => l.prNumber === pr.number && l.loggedAt >= b.since);
    const line = `<${pr.url}|#${pr.number} ${pr.title}> ${WHY[b.why]} (${age} working days)`;
    if (b.role === 'author' && age >= settings.closeDays) {
      if (past.some((l) => l.kind === 'kept')) counts.quiet += 1;
      else closes.push({ number: pr.number, line, author: pr.author, days: age });
      continue;
    }
    const nudges = past.filter((l) => l.kind === 'reviewer' || l.kind === 'author' || l.kind === 'merge');
    const last = latest(past.map((l) => l.loggedAt));
    if (past.some((l) => l.kind === 'escalate') || (last && workingDays(last, now) < settings.repeatDays)) { counts.quiet += 1; continue; }
    if (b.role === 'lead' || nudges.length >= settings.maxNudges) {
      const why = b.role === 'lead' ? line : `${line}. ${nudges.length} reminders to ${b.who.join(', ')} had no effect`;
      escalations.push(why);
      row(pr, 'escalate', 'lead', WHY[b.why]);
      continue;
    }
    for (const who of b.who) {
      if (!perPerson.has(who)) perPerson.set(who, []);
      perPerson.get(who).push(line);
    }
    counts.nudged += 1;
    row(pr, b.role, b.who.join(', '), WHY[b.why]);
  }

  // One message per person, however many pull requests wait on them.
  const nudges = [...perPerson.keys()].sort().map((who) => ({
    login: who,
    to: team[who] || settings.channel,
    text: `${team[who] ? 'These are' : `${who}: these are`} waiting on you in ${repo}:\n${perPerson.get(who).map((l) => `- ${l}`).join('\n')}`,
  }));
  const digest = `Open pull requests in ${repo}: ${counts.open}. Reminded about ${counts.nudged}, escalated ${escalations.length}, ${closes.length} proposed for closing, ${counts.moving} moving, ${counts.quiet} recently reminded, ${counts.skipped} draft or on hold.`;
  return {
    nudges, rows, closes, escalations, counts, digest,
    escalationText: escalations.length ? `Stuck pull requests in ${repo}:\n${escalations.map((e) => `- ${e}`).join('\n')}` : '',
    closeText: closes.length ? `Close these abandoned pull requests in ${repo}? Branches are kept and they can be reopened.\n${closes.map((c) => `- ${c.line}, by ${c.author}`).join('\n')}` : '',
  };
};
