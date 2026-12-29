'use strict';

const rnd = (n, d = 0) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;

// One path segment against one pattern segment with * and ?.
function fits(pattern, name) {
  let p = 0, n = 0, star = -1, mark = 0;
  while (n < name.length) {
    if (pattern[p] === '*') { star = p; p += 1; mark = n; }
    else if (pattern[p] === '?' || pattern[p] === name[n]) { p += 1; n += 1; }
    else if (star >= 0) { p = star + 1; mark += 1; n = mark; }
    else return false;
  }
  while (pattern[p] === '*') p += 1;
  return p === pattern.length;
}

// GitHub's gitignore-like rules: a slash anchors to the root, a matched directory covers what is below it, docs/* does not go deeper.
function compile(pattern) {
  const dirOnly = pattern.endsWith('/');
  const body = pattern.replace(/^\//, '').replace(/\/$/, '');
  const anchored = pattern.startsWith('/') || body.includes('/');
  const segments = body.split('/');
  return { segments: anchored ? segments : ['**', ...segments], dirOnly, shallow: anchored && segments.at(-1) === '*' };
}
function matches(rule, parts, i = 0, j = 0) {
  if (i === rule.segments.length) return j === parts.length ? !rule.dirOnly : !rule.shallow;
  if (rule.segments[i] === '**') {
    if (i === rule.segments.length - 1) return j < parts.length;
    return matches(rule, parts, i + 1, j) || (j < parts.length && matches(rule, parts, i, j + 1));
  }
  return j < parts.length && fits(rule.segments[i], parts[j]) && matches(rule, parts, i + 1, j + 1);
}

// GitHub skips lines it cannot read, so ownership that looks present on screen is not there.
function parse(text, errors) {
  const bad = new Set(errors.map((e) => e.line));
  const rules = [];
  text.split('\n').forEach((raw, index) => {
    const tokens = raw.trim().split(/[ \t]+/);
    if (!tokens[0] || tokens[0].startsWith('#') || bad.has(index + 1) || tokens[0].startsWith('!') || tokens[0].includes('[')) return;
    const comment = tokens.findIndex((t) => t.startsWith('#'));
    rules.push({ line: index + 1, pattern: tokens[0], owners: tokens.slice(1, comment < 0 ? tokens.length : comment), used: false, ...compile(tokens[0]) });
  });
  return rules;
}

const areaOf = (path) => { const dirs = path.split('/').slice(0, -1).slice(0, 2); return dirs.length ? `${dirs.join('/')}/` : '/'; };

module.exports = function run({ now, settings, files, truncated, codeowners, errors, teams, exceptions, previous }) {
  const empty = { coverage: null, unowned: 0, gaps: [], broken: [], deadRules: [], thinTeams: [], target: null, rows: [] };
  if (truncated) return { status: 'blocked', ...empty, report: 'CODEOWNERS check blocked: GitHub cut the file list short, so coverage cannot be measured.' };
  if (codeowners === null) return { status: 'blocked', ...empty, report: 'CODEOWNERS check blocked: the CODEOWNERS file could not be read.' };

  const rules = parse(codeowners, errors);
  const compiled = settings.sensitive.map(compile);
  const today = now.slice(0, 10);
  const excused = exceptions.filter((e) => e.until >= today);
  const areas = new Map();
  let unowned = 0;
  for (const path of files) {
    const parts = path.split('/');
    let winner = null;
    for (const rule of rules) if (matches(rule, parts)) { winner = rule; rule.used = true; }
    if (winner && winner.owners.length) continue;
    const sensitive = compiled.some((c) => matches(c, parts));
    // An ownerless line is a deliberate hole, accepted unless the file is sensitive.
    if (winner && !sensitive) continue;
    if (excused.some((e) => path.startsWith(e.path))) continue;
    unowned += 1;
    const dir = areaOf(path);
    const area = areas.get(dir) ?? { dir, files: 0, sensitive: false, example: path };
    area.files += 1;
    area.sensitive = area.sensitive || sensitive;
    areas.set(dir, area);
  }
  const rank = { high: 0, medium: 1, low: 2 };
  const gaps = [...areas.values()].map((a) => ({ ...a, severity: a.sensitive ? 'high' : a.files >= settings.bigGap ? 'medium' : 'low', isNew: !previous.includes(a.dir) }))
    .sort((a, b) => rank[a.severity] - rank[b.severity] || b.files - a.files || (a.dir < b.dir ? -1 : 1));
  const lines = codeowners.split('\n');
  const broken = errors.map((e) => ({ line: e.line, text: (lines[e.line - 1] ?? '').trim(), kind: e.kind }));
  const deadRules = rules.filter((r) => !r.used).map((r) => ({ line: r.line, pattern: r.pattern }));
  const thinTeams = teams.filter((t) => t.members === null || t.members < settings.minTeamMembers).map((t) => ({ team: t.name, members: t.members }));
  const coverage = files.length ? rnd(((files.length - unowned) / files.length) * 100, 1) : 100;
  const problems = gaps.length || broken.length || deadRules.length || thinTeams.length;

  const report = [`CODEOWNERS coverage: ${coverage}% of ${files.length} files. ${unowned} without an owner.`];
  if (gaps.length) report.push('', 'Unowned areas:', ...gaps.slice(0, 15).map((g) => `- [${g.severity}${g.isNew ? ', new' : ''}] ${g.dir} (${g.files} file(s), for example ${g.example})`));
  if (gaps.length > 15) report.push(`- and ${gaps.length - 15} more`);
  if (broken.length) report.push('', 'Lines GitHub ignores:', ...broken.map((b) => `- line ${b.line} (${b.kind}): ${b.text}`));
  if (deadRules.length) report.push('', 'Patterns that match no file:', ...deadRules.map((d) => `- line ${d.line}: ${d.pattern}`));
  if (thinTeams.length) report.push('', 'Teams that cannot cover each other:', ...thinTeams.map((t) => `- ${t.team}: ${t.members === null ? 'could not be read' : `${t.members} member(s)`}`));
  const target = gaps.find((g) => g.dir !== '/' && (g.sensitive || g.isNew));
  return {
    status: problems ? 'gaps' : 'ok', coverage, unowned, gaps, broken, deadRules, thinTeams,
    target: target ? { dir: target.dir, files: target.files, severity: target.severity } : null,
    rows: gaps.map((g) => ({ at: now, dir: g.dir, files: g.files, severity: g.severity })),
    report: report.join('\n'),
  };
};
