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

function rules(text) {
  return (text ?? '').split('\n').map((l) => l.split('#')[0].trim()).filter(Boolean)
    .map((l) => { const [pattern, ...owners] = l.split(/\s+/); return { pattern, owners }; });
}

module.exports = function run({ now, pr, files, codeowners, openPrs, reviews, requested, roster, history, settings }) {
  const table = rules(codeowners);
  const today = now.slice(0, 10);
  const author = pr.author.toLowerCase();
  const owned = new Map();
  let unowned = 0;
  for (const file of files) {
    const rule = table.filter((r) => matches(r.pattern, file)).at(-1);
    const logins = new Set();
    for (const owner of rule?.owners ?? []) {
      if (!owner.startsWith('@')) continue;
      const name = owner.slice(1).toLowerCase();
      if (name.includes('/')) roster.filter((m) => m.teams.includes(name.split('/')[1])).forEach((m) => logins.add(m.login.toLowerCase()));
      else logins.add(name);
    }
    if (!logins.size) unowned += 1;
    logins.forEach((l) => owned.set(l, (owned.get(l) ?? 0) + 1));
  }

  const riskyFiles = files.filter((f) => settings.riskPaths.some((p) => f.startsWith(p)));
  const lines = pr.additions + pr.deletions;
  const needed = riskyFiles.length || lines > settings.largeLines ? 2 : 1;
  const already = [...new Set([...requested, ...reviews.filter((r) => r.state === 'APPROVED' || r.state === 'CHANGES_REQUESTED').map((r) => r.login)].map((l) => l.toLowerCase()))].filter((l) => l !== author).sort();

  const excluded = [];
  const eligible = [];
  for (const member of roster) {
    const login = member.login.toLowerCase();
    if (login === author || already.includes(login)) continue;
    const load = openPrs.filter((o) => o.number !== pr.number && o.requested.some((r) => r.toLowerCase() === login)).length;
    const max = member.maxOpen ?? settings.maxOpenDefault;
    if (member.awayUntil && member.awayUntil >= today) excluded.push({ login, why: `away until ${member.awayUntil}` });
    else if (load >= max) excluded.push({ login, why: `already has ${load} open review requests (limit ${max})` });
    else {
      const last = history.filter((h) => h.reviewers.includes(login)).map((h) => h.assignedAt).sort().at(-1) ?? '';
      eligible.push({ login, load, last, owns: owned.get(login) ?? 0, senior: member.senior, slackId: member.slackId });
    }
  }
  const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  eligible.sort((a, b) => b.owns - a.owns || a.load - b.load || cmp(a.last, b.last) || cmp(a.login, b.login));

  const base = { prNumber: pr.number, needed, risky: riskyFiles.length > 0, unownedFiles: unowned, excluded };
  const head = `${pr.repo}#${pr.number} "${pr.title}" by ${pr.author} (${lines} changed lines) ${pr.url}`;
  if (already.length >= needed) {
    return { ...base, status: 'covered', reviewers: [], message: `${head}\nAlready covered by ${already.join(', ')}.`, comment: '', detail: `covered by ${already.join(', ')}` };
  }

  const picks = eligible.slice(0, needed - already.length);
  const seniorLogins = new Set(roster.filter((m) => m.senior).map((m) => m.login.toLowerCase()));
  let seniorMissing = false;
  if (riskyFiles.length && picks.length && !already.some((l) => seniorLogins.has(l)) && !picks.some((p) => p.senior)) {
    const senior = eligible.find((p) => p.senior);
    if (senior) picks[picks.length - 1] = senior;
    else seniorMissing = true;
  }

  const excludedText = excluded.length ? ` Skipped: ${excluded.map((e) => `${e.login} ${e.why}`).join('; ')}.` : '';
  if (!picks.length || seniorMissing) {
    const why = seniorMissing ? `It touches ${riskyFiles[0]} and no senior reviewer is free.` : 'No one on the roster is free to review it.';
    return { ...base, status: 'no_reviewer', reviewers: [], message: `:warning: ${head}\n${why}${excludedText}`, comment: '', detail: why };
  }

  const reason = (p) => (p.owns ? `owns ${p.owns} of ${files.length} changed files` : 'no owner was free, picked by lowest load') + `, ${p.load} open review requests` + (riskyFiles.length && p.senior ? ', senior for a risky path' : '');
  const list = picks.map((p) => `- @${p.login}: ${reason(p)}`).join('\n');
  const short = picks.length < needed - already.length ? `\nOnly ${already.length + picks.length} of ${needed} reviewers could be found.` : '';
  return {
    ...base, status: 'assign', reviewers: picks.map((p) => p.login),
    comment: `Review requested automatically (${needed} needed).\n${list}${short}${excludedText}`,
    message: `${picks.map((p) => (p.slackId ? `<@${p.slackId}>` : p.login)).join(' ')} please review ${head}\n${list}${short}`,
    detail: picks.map((p) => `${p.login}: ${reason(p)}`).join('; '),
  };
};
