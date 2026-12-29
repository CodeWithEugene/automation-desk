'use strict';

const pct = (part, whole) => (whole ? Math.round((100 * part) / whole + Number.EPSILON) : null);
const sum = (list, f) => list.reduce((s, x) => s + f(x), 0);

function figures(rows, invited, min) {
  const answers = rows.flatMap((r) => r.scores).filter((v) => Number.isInteger(v) && v >= 1 && v <= 5);
  const enps = rows.map((r) => r.enps).filter((v) => Number.isInteger(v) && v >= 0 && v <= 10);
  return {
    favourablePct: pct(answers.filter((v) => v >= 4).length, answers.length),
    enps: enps.length >= min ? pct(enps.filter((v) => v >= 9).length - enps.filter((v) => v <= 6).length, enps.length) : null,
    participationPct: pct(rows.length, invited),
  };
}

// Hide one more group when the hidden ones add up to fewer than the minimum, so that total minus shown reveals nobody.
function protect(units, min) {
  let hidden = sum(units.filter((u) => !u.shown), (u) => u.n);
  const shown = units.filter((u) => u.shown).sort((a, b) => a.n - b.n || (a.name < b.name ? -1 : 1));
  for (const u of shown) {
    if (hidden === 0 || hidden >= min) break;
    u.shown = false;
    hidden += u.n;
  }
}

module.exports = function run({ now, wave, closesOn, teams, responses, comments, themes, themesError, history, settings }) {
  const min = settings.minGroup;
  const out = { status: 'open', wave, reminders: [], company: null, departments: [], teams: [], themes: [], themesNote: null, digest: null, managerNotes: [], actions: [], history: [] };

  const units = teams.map((t) => ({ name: t.team, department: t.department, managerEmail: t.managerEmail, invited: t.invited, rows: responses.filter((r) => r.team === t.team) }))
    .map((u) => ({ ...u, n: u.rows.length, shown: u.rows.length >= min }));

  if (now.slice(0, 10) <= closesOn) {
    // Only participation is mentioned, and never for a team small enough for a manager to count who is left.
    out.reminders = units.filter((u) => u.invited >= min && u.n * 100 < settings.targetRatePct * u.invited).map((u) => ({
      team: u.name, to: u.managerEmail, subject: `Pulse survey ${wave}: please remind your team`,
      text: `The survey closes on ${closesOn}. Participation in ${u.name} is below ${settings.targetRatePct}%. Please remind everyone, and do not ask who has answered.`,
    }));
    return out;
  }

  const known = units.flatMap((u) => u.rows);
  if (known.length < min) { out.status = 'hold'; return out; }
  out.status = 'review';

  const names = [...new Set(units.map((u) => u.department))].sort();
  const departments = names.map((name) => {
    const members = units.filter((u) => u.department === name);
    protect(members, min);
    const n = sum(members, (u) => u.n);
    return { name, members, n, shown: n >= min, invited: sum(members, (u) => u.invited), rows: members.flatMap((u) => u.rows) };
  });
  protect(departments, min);
  departments.filter((d) => !d.shown).forEach((d) => d.members.forEach((u) => { u.shown = false; }));

  const earlier = history.filter((h) => h.wave < wave);
  const last = earlier.map((h) => h.wave).sort().at(-1);
  const change = (unit, value) => {
    const before = earlier.find((h) => h.wave === last && h.unit === unit);
    return before && value !== null ? value - before.favourablePct : null;
  };
  const report = (unit, name, rows, invited, shown) => {
    if (!shown) return { name, shown: false, favourablePct: null, enps: null, participationPct: null, change: null };
    const f = figures(rows, invited, min);
    out.history.push({ wave, unit, favourablePct: f.favourablePct, enps: f.enps });
    return { name, shown: true, ...f, change: change(unit, f.favourablePct) };
  };

  out.company = report('company', 'Company', known, sum(units, (u) => u.invited), true);
  out.departments = departments.map((d) => report(`department:${d.name}`, d.name, d.rows, d.invited, d.shown));
  const ordered = [...units].sort((a, b) => (a.name < b.name ? -1 : 1));
  out.teams = ordered.map((u) => report(`team:${u.name}`, u.name, u.rows, u.invited, u.shown));

  // A theme is kept only when its quotes really occur in enough different comments. Quotes are never published.
  if (comments.length < settings.commentMin) out.themesNote = `Fewer than ${settings.commentMin} comments, so no themes were drawn.`;
  else if (themesError || !Array.isArray(themes)) out.themesNote = 'Comment themes could not be produced. Read the comments yourself before approving.';
  else {
    for (const t of themes) {
      const found = comments.filter((c) => (t.quotes || []).some((q) => q.length >= 12 && c.includes(q)));
      if (found.length >= settings.themeMin && t.theme.length <= 60 && !t.theme.includes('[name]')) out.themes.push({ theme: t.theme, comments: found.length });
    }
    out.themes.sort((a, b) => b.comments - a.comments || (a.theme < b.theme ? -1 : 1));
    out.themes = out.themes.slice(0, 5);
  }

  const signed = (v) => (v > 0 ? `+${v}` : `${v}`);
  const line = (r) => (r.shown ? `${r.name}: ${r.favourablePct}% favourable${r.change === null ? '' : ` (${signed(r.change)})`}, eNPS ${r.enps === null ? 'n/a' : r.enps}, ${r.participationPct}% answered` : `${r.name}: not shown, too few responses`);
  out.digest = [`Pulse survey ${wave}`, line(out.company), '', 'By department', ...out.departments.map(line), '', 'Comment themes',
    ...(out.themes.length ? out.themes.map((t) => `${t.theme} (${t.comments} comments)`) : [out.themesNote || 'No theme reached the minimum.'])].join('\n');

  for (const [i, u] of ordered.entries()) {
    const r = out.teams[i];
    out.managerNotes.push({ team: u.name, to: u.managerEmail, subject: `Pulse survey ${wave}: ${u.name}`,
      text: r.shown ? `${line(r)}\n\nTalk the result through with your team and pick one thing to change.` : `There are not enough responses to show ${u.name} without pointing at individuals. Department and company results will be shared instead.` });
    if (r.shown && r.change !== null && r.change <= -settings.dropPoints) out.actions.push({ wave, team: u.name, owner: u.managerEmail, favourablePct: r.favourablePct, change: r.change, status: 'open' });
  }
  return out;
};
