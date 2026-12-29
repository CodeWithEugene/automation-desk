'use strict';

const STOP = new Set('the and for that this with you your are was not but have has had from they them can cannot our out get got when what all any been just hello please thanks thank team help issue problem since today there their its will would could about after before into also still very some more'.split(' '));
const HOUR = 3_600_000;

const tokens = (t) => new Set(`${t.subject} ${t.description}`.toLowerCase().split(/[^a-z0-9]+/).filter((w) => w.length >= 3 && !STOP.has(w)));
// Shared words as a share of the shorter text. Under 3 shared words is chance.
function similarity(a, b) {
  const shared = [...a].filter((w) => b.has(w)).length;
  return shared < 3 ? 0 : shared / Math.min(a.size, b.size);
}

module.exports = function run({ now, tickets, problems, memory, settings }) {
  const age = (t) => (Date.parse(now) - Date.parse(t)) / HOUR;
  const within = (kind, hours) => memory.filter((m) => m.kind === kind && age(m.at) < hours);
  const idsIn = (rows) => new Set(rows.flatMap((m) => m.ids));
  const loose = tickets.filter((t) => t.type !== 'problem' && t.type !== 'incident' && !t.problemId && age(t.createdAt) <= settings.windowHours)
    .sort((a, b) => (a.createdAt < b.createdAt ? -1 : a.createdAt > b.createdAt ? 1 : a.id - b.id));
  const known = problems.map((p) => ({ id: p.id, subject: p.subject, words: tokens(p) }));

  const strong = [], weak = [], unknown = [];
  for (const t of loose) {
    const words = tokens(t);
    let best = null;
    for (const p of known) {
      const score = similarity(words, p.words);
      if (score > 0 && (!best || score > best.score)) best = { p, score };
    }
    if (best && best.score >= settings.strongMatch) strong.push({ t, p: best.p });
    else if (best && best.score >= settings.weakMatch) weak.push({ t, p: best.p });
    else unknown.push({ t, words });
  }

  const asked = idsIn(within('link', settings.askAgainHours));
  const groups = known.map((p) => ({ p, list: strong.filter((m) => m.p.id === p.id).map((m) => m.t) }))
    .map((g) => ({ ...g, fresh: g.list.filter((t) => !asked.has(t.id)) }))
    .filter((g) => g.fresh.length).sort((a, b) => b.fresh.length - a.fresh.length || a.p.id - b.p.id);
  // One question per run keeps each approval readable. The next run takes the next group.
  const link = groups.length ? { problemId: groups[0].p.id, subject: groups[0].p.subject, ids: groups[0].fresh.map((t) => t.id) } : null;

  const surged = idsIn(within('surge', settings.surgeQuietHours));
  const surges = known.map((p) => ({ p, list: strong.filter((m) => m.p.id === p.id && age(m.t.createdAt) <= 1).map((m) => m.t) }))
    .filter((g) => g.list.length >= settings.surgePerHour && !g.list.some((t) => surged.has(t.id)))
    .map((g) => ({ problemId: g.p.id, ids: g.list.map((t) => t.id), text: `${g.list.length} new tickets in the last hour match known problem ${g.p.id} "${g.p.subject}".` }));

  const suggested = idsIn(within('suggest', settings.askAgainHours));
  const maybe = weak.filter((m) => !suggested.has(m.t.id));
  const suggestions = maybe.length ? { ids: maybe.map((m) => m.t.id), text: `Possible matches, check by hand:\n${maybe.map((m) => `- ticket ${m.t.id} "${m.t.subject}" may belong to problem ${m.p.id}`).join('\n')}` } : null;

  // Every ticket is compared with the first one of a group, so a group cannot drift from one topic to another.
  const clusters = [];
  for (const u of unknown) {
    const home = clusters.find((c) => similarity(u.words, c.words) >= settings.sameIssue);
    if (home) home.list.push(u.t);
    else clusters.push({ words: u.words, list: [u.t] });
  }
  const declined = within('new', settings.askAgainHours);
  const ready = clusters.map((c) => ({ ...c, people: new Set(c.list.map((t) => t.requesterId)).size }))
    .filter((c) => c.people >= settings.minRequesters)
    // A group that was already put to a person comes back only when it is half as big again.
    .filter((c) => !declined.some((m) => c.list.some((t) => m.ids.includes(t.id)) && c.list.length < m.size * 1.5))
    .sort((a, b) => b.people - a.people || a.list[0].id - b.list[0].id);
  let cluster = null;
  if (ready.length) {
    const c = ready[0];
    const counts = new Map();
    for (const t of c.list) for (const w of tokens(t)) counts.set(w, (counts.get(w) ?? 0) + 1);
    const top = [...counts].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).slice(0, 5).map(([w]) => w);
    const examples = c.list.slice(0, 5).map((t) => `- ${t.id}: ${t.subject}`).join('\n');
    cluster = {
      ids: c.list.map((t) => t.id), size: c.list.length, people: c.people, major: c.people >= settings.majorRequesters,
      subject: `${c.list.length} reports: ${c.list[0].subject}`,
      body: `${c.people} customers reported this since ${c.list[0].createdAt}. Common words: ${top.join(', ')}.\n${examples}`,
    };
  }
  return { link, surges, suggestions, cluster, counts: { looked: loose.length, strong: strong.length, weak: weak.length, unknown: unknown.length } };
};
