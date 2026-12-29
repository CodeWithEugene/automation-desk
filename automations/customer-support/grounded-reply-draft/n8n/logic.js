'use strict';

const DAY = 86400000;
const plain = (s) => s.toLowerCase().replace(/[‘’]/g, "'").replace(/[“”]/g, '"').replace(/\s+/g, ' ').trim();
const numbers = (s) => s.match(/[0-9]+/g) ?? [];
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

// Why a sentence cannot stay in the draft, or null when it passes every check.
function fault(sentence, verdict, questions, articles) {
  if (!questions.some((q) => q.id === sentence.questionId)) return 'it answers a question nobody asked';
  if (!sentence.citations.length) return 'it has no source';
  for (const c of sentence.citations) {
    const article = articles.find((a) => a.id === c.articleId);
    if (!article) return `it cites article ${c.articleId}, which the search did not return`;
    if ([...plain(c.quote)].length < 15 || !plain(article.text).includes(plain(c.quote))) return `its quote is not in "${article.title}"`;
  }
  const quoted = sentence.citations.flatMap((c) => numbers(c.quote));
  const stray = numbers(sentence.text).find((n) => !quoted.includes(n));
  if (stray !== undefined) return `the number ${stray} is not in its quote`;
  const text = ` ${plain(sentence.text)}`;
  if (text.includes('http') || text.includes('www.')) return 'it contains a link';
  if ([' i will ', " i'll ", ' i have ', " i've "].some((p) => text.includes(p))) return 'it promises something in your name';
  if (!verdict) return 'it was not double-checked';
  return verdict.supported ? null : 'the second reading found that the quote does not support it';
}

module.exports = function run({ now, ticket, error, questions, articles, sentences, verdicts, flagged, settings }) {
  const checked = sentences.map((s, i) => ({ ...s, fault: fault(s, verdicts.find((v) => v.number === i + 1), questions, articles) }));
  const kept = checked.filter((s) => !s.fault);
  const dropped = checked.filter((s) => s.fault).map((s) => ({ text: s.text, reason: s.fault }));

  const open = questions.filter((q) => !kept.some((s) => s.questionId === q.id));
  // When Claude failed, an open question says nothing about the help centre.
  const gaps = open.filter((q) => !q.needsAccount && !error).map((q) => ({ question: q.question, search: q.search }));

  const used = articles.filter((a) => kept.some((s) => s.citations.some((c) => c.articleId === a.id)));
  const ageDays = (iso) => (Date.parse(now) - Date.parse(iso)) / DAY;
  const old = used.filter((a) => ageDays(a.editedAt) > settings.staleDays);
  const oldArticles = old.filter((a) => !flagged.some((f) => f.articleId === a.id && ageDays(f.flaggedAt) <= settings.reflagDays))
    .map((a) => ({ articleId: a.id, title: a.title, url: a.url, editedAt: a.editedAt }));

  // A dropped sentence may have carried a condition, so one is enough to ask for attention.
  const status = !kept.length ? 'none' : error || dropped.length || open.length || old.length ? 'check' : 'ready';
  const reply = questions.map((q) => kept.filter((s) => s.questionId === q.id).map((s) => s.text.trim()).join(' ')).filter(Boolean).join('\n\n');
  const why = (q) => (q.needsAccount ? 'needs account data or an action by you' : error ? 'Claude did not finish' : 'no help centre article supports an answer');
  const warnings = [
    ...(error ? [`Claude did not finish: ${error}`] : []),
    ...open.map((q) => `Not answered: ${q.question} (${why(q)})`),
    ...dropped.map((d) => `Left out: "${d.text}" because ${d.reason}`),
    ...old.map((a) => `Old article: "${a.title}" was last edited on ${a.editedAt.slice(0, 10)}`),
  ];
  const heading = { ready: 'Draft reply. Every sentence is backed by the help centre.', check: 'Draft reply that needs your attention.', none: error ? 'No draft. Claude did not finish.' : 'No draft. The help centre does not support an answer.' }[status];
  return {
    ticketId: ticket.id, status, tag: `draft-${status}`, reply, dropped, unanswered: open.map((q) => q.question), sources: used.map((a) => a.id), gaps, oldArticles,
    note: [
      `${heading} [draft for comment ${ticket.commentId}]`,
      ...(reply ? ['', reply, '', 'Sources:', ...used.map((a) => `- ${a.title} ${a.url}`)] : []),
      ...(warnings.length ? ['', 'Before you answer:', ...warnings.map((w) => `- ${w}`)] : []),
    ].join('\n'),
    docsMessage: [
      `Help centre work from ticket ${ticket.id}`,
      ...gaps.map((g) => `- No article answers: ${slackSafe(g.question)}`),
      ...oldArticles.map((a) => `- Not edited since ${a.editedAt.slice(0, 10)}: ${slackSafe(a.title)} ${a.url}`),
    ].join('\n'),
  };
};
