'use strict';

const DAY = 86400000;

module.exports = function run({ now, settings, flags, statuses, scanned, refs, tracked, exceptions, people, declined, total }) {
  const today = now.slice(0, 10);
  const days = (then) => Math.floor((Date.parse(now) - (typeof then === 'number' ? then : Date.parse(then))) / DAY);
  const status = new Map(statuses.map((s) => [s.key, s]));
  const used = new Map(refs.map((r) => [r.key, r]));
  const logins = new Map(people.map((p) => [p.email, p.github]));
  const excused = new Set(exceptions.filter((e) => e.until >= today).map((e) => e.key));
  const refused = new Set(declined.filter((d) => days(d.at) < settings.askAgainDays).map((d) => d.key));
  const kept = { excepted: 0, permanent: 0, young: 0, inUse: 0, waiting: 0, declined: 0, tracked: 0 };
  const remove = [], archive = [], investigate = [];
  // Oldest first, so the caps take the longest-standing debt.
  for (const flag of [...flags].sort((a, b) => a.created - b.created || (a.key < b.key ? -1 : 1))) {
    const age = days(flag.created);
    const state = status.get(flag.key);
    const seen = state?.lastRequested ? days(state.lastRequested) : null;
    const code = used.get(flag.key);
    const doubt = (why) => investigate.push({ key: flag.key, why });
    if (excused.has(flag.key)) kept.excepted += 1;
    else if (!flag.temporary || flag.tags.some((t) => settings.keepTags.includes(t))) kept.permanent += 1;
    else if (age < settings.minAgeDays) kept.young += 1;
    else if (state?.status !== 'inactive' && state?.status !== 'launched') {
      if (state?.status === 'active' && age >= settings.longLivedDays) doubt(`temporary flag still in active use after ${age} days`);
      else kept.inUse += 1;
    } else if (code && code.files > 0) {
      if (tracked.includes(flag.key)) kept.tracked += 1;
      else remove.push({ key: flag.key, age, status: state.status, on: flag.on, files: code.files, repos: code.repos, email: flag.email });
    } else if (!scanned) doubt('no code reference data, so nothing proves the flag is unused');
    else if (state.status === 'launched') doubt('still requested, but no scanned repository mentions it');
    else if (seen !== null && seen < settings.quietDays) doubt(`no references, yet requested ${seen} day(s) ago`);
    else if (days(flag.changed) < settings.quietDays) kept.waiting += 1;
    else if (refused.has(flag.key)) kept.declined += 1;
    else archive.push({ key: flag.key, age, seen });
  }
  const issues = remove.slice(0, settings.maxIssues).map((f) => ({
    key: f.key, title: `Remove feature flag: ${f.key}`,
    body: `The flag \`${f.key}\` is ${f.status} in production (targeting ${f.on ? 'on' : 'off'}), ${f.age} days after it was created. It is referenced in ${f.files} file(s) in ${f.repos.join(', ')}.\n\nKeep the branch production serves, delete the other one and the flag check. Archive the flag once the change is deployed.`,
    assignees: logins.has(f.email) ? [logins.get(f.email)] : [],
  }));
  const proposed = archive.slice(0, settings.maxArchive);
  const truncated = total > flags.length;
  const lines = [`Feature flag review: ${remove.length} to remove from code, ${archive.length} ready to archive, ${investigate.length} to look into.`];
  if (remove.length) lines.push('', 'Remove from code:', ...remove.map((f) => `- ${f.key}: ${f.status}, ${f.files} file(s), ${f.age} days old`));
  if (archive.length) lines.push('', 'Ready to archive:', ...archive.map((f) => `- ${f.key}: ${f.seen === null ? 'never requested' : `last requested ${f.seen} days ago`}`));
  if (investigate.length) lines.push('', 'Look into:', ...investigate.map((f) => `- ${f.key}: ${f.why}`));
  if (truncated) lines.push('', `Only the oldest ${flags.length} of ${total} flags were read.`);
  return { status: remove.length || archive.length || investigate.length || truncated ? 'action' : 'clean', remove: remove.map((f) => f.key), issues, archive: proposed,
    investigate, kept, truncated, report: lines.join('\n') };
};
