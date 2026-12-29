'use strict';

const HEADER = /^([A-Za-z]+)(\([^)]*\))?(!)?: (.+)$/;
const semver = (v) => /^v?(\d+)\.(\d+)\.(\d+)$/.exec(v)?.slice(1).map(Number) ?? null;
const newer = (a, b) => (a[0] - b[0] || a[1] - b[1] || a[2] - b[2]) > 0;

function parse(commit) {
  const [header, ...rest] = commit.message.split('\n');
  const m = HEADER.exec(header);
  const type = m ? m[1].toLowerCase() : '';
  const breaking = Boolean(m?.[3]) || rest.some((l) => l.startsWith('BREAKING CHANGE: ') || l.startsWith('BREAKING-CHANGE: '));
  // 3 breaking, 2 feature, 1 fix, 0 nothing to release.
  const level = breaking ? 3 : type === 'feat' ? 2 : ['fix', 'perf', 'revert'].includes(type) || header.startsWith('Revert "') ? 1 : 0;
  const releaseAs = rest.map((l) => (l.startsWith('Release-As: ') ? l.slice(12).trim() : null)).find(Boolean) ?? null;
  return { sha: commit.sha.slice(0, 7), header, type, breaking, level: m || header.startsWith('Revert "') || breaking ? level : 0, conventional: Boolean(m) || header.startsWith('Revert "'), releaseAs };
}

// Before 1.0.0 a breaking change moves the minor number, as SemVer leaves 0.y.z unstable.
function bump([major, minor, patch], level) {
  if (level === 3 && major > 0) return `${major + 1}.0.0`;
  if (level >= 2) return `${major}.${minor + 1}.0`;
  return `${major}.${minor}.${patch + 1}`;
}

module.exports = function run({ repo, lastTag, manifest, commits, files, releasePr, branchCommits, settings }) {
  const done = (status, detail) => ({ status, detail, needsConfirm: false, normal: null, breaking: null, warnings: [], message: `${repo}: ${detail}` });
  const last = semver(lastTag);
  const current = /("version"\s*:\s*")([^"]*)(")/.exec(manifest);
  if (!current) return done('blocked', 'package.json has no version field');
  if (semver(current[2]) && newer(semver(current[2]), last)) return done('none', `version ${current[2]} is already in package.json and waits for its tag`);
  // The release branch is rewritten, so hand-made commits on it must not be lost.
  const manual = branchCommits.filter((m) => !m.startsWith('chore(release): '));
  if (manual.length) return done('blocked', `release pull request #${releasePr.number} has ${manual.length} hand-made commit(s); merge or remove them first`);

  let list = commits.map(parse);
  const cancelled = new Set();
  list.forEach((c, i) => {
    const target = /^Revert "(.*)"$/.exec(c.header)?.[1] ?? (c.type === 'revert' ? HEADER.exec(c.header)[4] : null);
    if (target === null) return;
    const found = list.findIndex((o, j) => j < i && !cancelled.has(j) && o.header.replace(/ \(#\d+\)$/, '') === target.replace(/ \(#\d+\)$/, ''));
    if (found >= 0) cancelled.add(found).add(i);
  });
  list = list.filter((_, i) => !cancelled.has(i));
  const level = Math.max(0, ...list.map((c) => c.level));
  const forced = list.map((c) => c.releaseAs).filter(Boolean).at(-1);
  if (!level && !forced) return done('none', `no releasable commits since ${lastTag}`);

  const warnings = [];
  let version = level ? bump(last, level) : null;
  if (forced) {
    if (semver(forced) && newer(semver(forced), last)) version = forced;
    else warnings.push(`Release-As ${forced} is not newer than ${lastTag} and was ignored`);
  }
  if (!version) return done('none', `no releasable commits since ${lastTag}`);
  const odd = list.filter((c) => !c.conventional);
  if (odd.length) warnings.push(`${odd.length} commit(s) are not Conventional Commits and did not count: ${odd.slice(0, 3).map((c) => c.sha).join(', ')}`);

  // A public file removed or renamed usually breaks callers, whatever the message says.
  const gone = files.filter((f) => ['removed', 'renamed'].includes(f.status) && settings.publicPaths.some((p) => (f.previous ?? f.filename).startsWith(p))).map((f) => f.previous ?? f.filename);
  const wouldBe = bump(last, 3);
  const needsConfirm = gone.length > 0 && level < 3 && !forced && wouldBe !== version;

  const option = (v) => {
    const groups = [['Breaking changes', (c) => c.breaking], ['Features', (c) => !c.breaking && c.level === 2], ['Fixes', (c) => !c.breaking && c.level === 1]];
    const sections = groups.map(([title, pick]) => [title, list.filter(pick)]).filter(([, l]) => l.length)
      .map(([title, l]) => `## ${title}\n${l.map((c) => `- ${c.header} (${c.sha})`).join('\n')}`);
    const notes = warnings.length ? [`## Check before merging\n${warnings.map((w) => `- ${w}`).join('\n')}`] : [];
    return { version: v, title: `chore(release): ${v}`, body: [`Releases ${v} (last tag ${lastTag}). Merge to accept, then tag the merge commit.`, ...sections, ...notes].join('\n\n'), manifest: manifest.replace(current[0], () => `${current[1]}${v}${current[3]}`) };
  };
  const normal = option(version);
  const breaking = needsConfirm ? option(wouldBe) : null;
  const same = releasePr && [normal, breaking].some((o) => o && o.title === releasePr.title && o.body === releasePr.body);
  if (same) return done('none', `release pull request #${releasePr.number} is up to date`);
  return {
    status: 'write', detail: `${lastTag} to ${version}`, needsConfirm, normal, breaking, warnings,
    message: needsConfirm
      ? `${repo}: the commits say ${version}, but public files were removed or renamed: ${gone.slice(0, 5).join(', ')}.\nRelease it as ${wouldBe} (breaking) instead? No keeps ${version}.`
      : `${repo}: release pull request for ${version} is ready.`,
  };
};
