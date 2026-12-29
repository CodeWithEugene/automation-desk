'use strict';

// One * matches inside a path segment.
function segment(p, s) {
  if (p === '') return s === '';
  if (p[0] === '*') return segment(p.slice(1), s) || (s !== '' && segment(p, s.slice(1)));
  return s !== '' && p[0] === s[0] && segment(p.slice(1), s.slice(1));
}

// CODEOWNERS follows .gitignore rules: a directory match covers everything below it, "docs/*" only direct children.
function matches(pattern, file) {
  const dirOnly = pattern.endsWith('/');
  let p = dirOnly ? pattern.slice(0, -1) : pattern;
  const anchored = p.includes('/');
  if (p.startsWith('/')) p = p.slice(1);
  const pat = anchored ? p.split('/') : ['**', ...p.split('/')];
  const path = file.split('/');
  const walk = (i, j) => {
    if (i === pat.length) {
      if (j === path.length) return !dirOnly;
      return pat[i - 1] !== '*' || dirOnly;
    }
    if (pat[i] === '**') return walk(i + 1, j) || (j < path.length && walk(i, j + 1));
    return j < path.length && segment(pat[i], path[j]) && walk(i + 1, j + 1);
  };
  return walk(0, 0);
}

const days = (from, to) => Math.floor((Date.parse(to) - Date.parse(from)) / 86400000);
const byTime = (a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0);

function ownersOf(codeowners, file) {
  const table = (codeowners ?? '').split('\n').map((l) => l.split('#')[0].trim()).filter(Boolean).map((l) => l.split(/\s+/));
  return table.filter((r) => matches(r[0], file)).at(-1)?.slice(1) ?? [];
}

module.exports = function run({ now, repo, runs, quarantine, codeowners, settings }) {
  // A run where much of the suite failed points at the runner, not at single tests.
  const broad = (r) => r.runTotal >= settings.infraMinTests && r.runFailed / r.runTotal > settings.infraShare;
  const infraRuns = [...new Set(runs.filter(broad).map((r) => r.runId))].sort();
  const tests = new Map();
  for (const r of runs) {
    if (broad(r) || days(r.at, now) >= settings.windowDays) continue;
    if (!tests.has(r.testId)) tests.set(r.testId, []);
    tests.get(r.testId).push(r);
  }
  const known = new Map(quarantine.map((q) => [q.testId, q]));
  const active = quarantine.filter((q) => q.status === 'active');
  const found = [];
  const broken = [];
  const watch = [];

  for (const testId of [...tests.keys()].sort()) {
    const list = tests.get(testId).sort(byTime);
    const q = known.get(testId);
    if (q?.status === 'active') continue;
    const file = list.at(-1).file;
    const owners = ownersOf(codeowners, file);
    const main = list.filter((r) => r.branch === settings.mainBranch).slice(-settings.brokenStreak);
    // Failing every time on the main branch is a real break. Hiding it would be wrong.
    if (main.length >= settings.brokenStreak && main.every((r) => !r.passed)) {
      broken.push({ testId, owners, message: main.at(-1).message });
      continue;
    }
    // Flaky means the same commit both passed and failed.
    const shas = new Map();
    for (const r of list) shas.set(r.sha, (shas.get(r.sha) ?? new Set()).add(r.passed));
    const flakyShas = [...shas.values()].filter((s) => s.size === 2).length;
    if (!flakyShas) continue;
    if (flakyShas < settings.minFlakyShas) { watch.push(testId); continue; }
    if (q?.status === 'rejected' && days(q.decidedAt, now) < settings.askAgainDays) continue;
    const fails = list.filter((r) => !r.passed);
    found.push({ testId, file, owners, flakyShas, failPct: Math.round((fails.length / list.length) * 100), message: (fails.at(-1).message ?? '').split('\n')[0] });
  }

  found.sort((a, b) => b.flakyShas - a.flakyShas || b.failPct - a.failPct || (a.testId < b.testId ? -1 : 1));
  const room = Math.max(0, settings.maxQuarantined - active.length);
  const candidates = found.slice(0, room).map((c) => ({
    ...c,
    title: `Flaky test: ${c.testId}`,
    body: `\`${c.testId}\` passed and failed on the same commit ${c.flakyShas} times in ${settings.windowDays} days and failed ${c.failPct}% of runs.\nFile: ${c.file}\nOwners: ${c.owners.join(' ') || 'none in CODEOWNERS'}\nLast failure: ${c.message}\n\nIt is quarantined. It returns after ${settings.releasePasses} passing runs in a row. Please fix or delete it within ${settings.maxDays} days.`,
  }));
  const overCap = found.slice(room).map((c) => c.testId);

  const releases = [];
  const overdue = [];
  for (const q of [...active].sort((a, b) => (a.testId < b.testId ? -1 : 1))) {
    const since = (tests.get(q.testId) ?? []).filter((r) => r.at > q.since).sort(byTime);
    let passes = 0;
    while (passes < since.length && since[since.length - 1 - passes].passed) passes += 1;
    const age = days(q.since, now);
    if (passes >= settings.releasePasses) {
      releases.push({ testId: q.testId, issueNumber: q.issueNumber, passes });
    } else if (age > settings.maxDays && (!q.remindedAt || days(q.remindedAt, now) >= settings.remindDays)) {
      overdue.push({ testId: q.testId, issueNumber: q.issueNumber, days: age, comment: `Still quarantined after ${age} days, ${passes} passing runs in a row. It protects nothing while it is off. Fix it or delete it.` });
    }
  }

  const who = (o) => o.join(' ') || 'no owner';
  return {
    candidates, releases, overdue, broken, watch, overCap, infraRuns,
    approvalText: candidates.length ? `Quarantine ${candidates.length} flaky test(s) in ${repo}? They will stop blocking merges.\n${candidates.map((c) => `- ${c.testId} (${who(c.owners)}): ${c.flakyShas} flaky commits, ${c.failPct}% failures`).join('\n')}` : '',
    brokenText: broken.length ? `:red_circle: Broken on ${settings.mainBranch} in ${repo}, not quarantined:\n${broken.map((b) => `- ${b.testId} (${who(b.owners)}): ${(b.message ?? '').split('\n')[0]}`).join('\n')}` : '',
    digest: `Flaky tests in ${repo}: ${candidates.length} proposed, ${releases.length} released, ${overdue.length} overdue, ${broken.length} broken, ${watch.length} on watch, ${active.length - releases.length} stay quarantined, ${overCap.length} over the limit of ${settings.maxQuarantined}, ${infraRuns.length} infrastructure run(s) ignored.`,
  };
};
