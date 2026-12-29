'use strict';

const plain = (s) => s.toLowerCase().split(/\s+/).filter(Boolean).join(' ');
const slackSafe = (s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
const daysBetween = (from, to) => Math.floor((Date.parse(to.slice(0, 10)) - Date.parse(from.slice(0, 10))) / 86400000);
const WORK = { fix: 'Correct the article', write: 'Write an article', extend: 'Add the missing part to the article', find: 'Rename the article so that customers find it', recheck: 'Look again, the last change did not help' };

// Which kind of gap is it? Every claim about an article or an answer needs its words as proof.
function judge(topic, settings, today) {
  const { reading, articles, answers } = topic;
  const result = (gap, reason, article = null) => ({ gap, reason, article });
  if (!topic.fixedAnswer) return result('automate', 'the answer depends on the customer\'s account');
  if (!reading || reading.error) return result('review', 'Claude did not finish');
  if (!reading.agentsAgree) return result('review', 'agents give different answers');
  const article = articles.find((a) => a.id === reading.articleId) ?? null;
  const has = (quote, text) => plain(quote).length >= 15 && plain(text).includes(plain(quote));
  const answered = answers.some((a) => has(reading.answerQuote, a.text));
  const written = article !== null && has(reading.articleQuote, article.text);
  if (reading.coverage === 'none' && answered) return result('write', 'no article answers it');
  if (reading.coverage === 'partial' && answered && article) return result('extend', `the article lacks: ${reading.missing.trim() || 'part of the answer'}`, article);
  if (reading.coverage === 'outdated' && answered && written) return result('fix', 'the article says something else than the agents', article);
  if (reading.coverage === 'full' && written) return daysBetween(article.editedAt, today) < settings.settleDays ? result('settling', 'the article was edited recently', article) : result('find', 'the article answers it, but customers still write', article);
  return result('review', 'the reading has no proof');
}

// What happened to earlier work on the same topic?
function follow(topic, gap, history, tasks, settings, today) {
  const task = tasks.filter((t) => t.topicId === topic.topicId).sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1))[0];
  const rows = history.filter((r) => r.topicId === topic.topicId);
  if (task && !task.completedAt && !task.canceledAt) return { action: 'in progress', reason: `task ${task.identifier} is open` };
  if (task && task.completedAt) {
    const days = daysBetween(task.completedAt, today);
    if (days < settings.settleDays) return { action: 'measuring', reason: `task ${task.identifier} was finished ${days} day(s) ago` };
    const before = rows.findLast((r) => r.action === 'task' && r.loggedAt.slice(0, 10) <= task.completedAt.slice(0, 10));
    if (!before) return { action: 'review', reason: `task ${task.identifier} is finished, but there is no count from before` };
    const since = rows.filter((r) => r.loggedAt.slice(0, 10) > task.completedAt.slice(0, 10)).reduce((sum, r) => sum + r.customers, topic.customers);
    const weekly = Math.round((since / Math.floor(days / 7) + Number.EPSILON) * 10) / 10; // weeks without the topic count as zero
    if (weekly <= before.customers * settings.stillHighShare) return { action: 'improved', reason: `${weekly} customers a week after ${task.identifier}, ${before.customers} before` };
    return { action: 'task', gap: 'recheck', reason: `${weekly} customers a week after ${task.identifier}, ${before.customers} before` };
  }
  const no = rows.findLast((r) => r.action === 'declined');
  if ((task && task.canceledAt && daysBetween(task.canceledAt, today) < settings.snoozeDays) || (no && daysBetween(no.loggedAt, today) < settings.snoozeDays)) return { action: 'declined', reason: `declined less than ${settings.snoozeDays} days ago` };
  return { action: WORK[gap] ? 'task' : gap };
}

function taskText(t, zendeskUrl) {
  const quote = t.topic.reading?.answerQuote?.trim();
  return [
    `${t.topic.customers} customers asked this in the last 7 days.`,
    `**Question**\n${t.topic.question}`,
    `**What to do**\n${WORK[t.gap]}: ${t.reason}.`,
    ...(quote && t.topic.answers.some((a) => plain(a.text).includes(plain(quote))) ? [`**What agents answer**\n> ${quote.split(/\s+/).join(' ')}`] : []),
    ...(t.article ? [`**Article**\n[${t.article.title}](${t.article.url}), last edited on ${t.article.editedAt.slice(0, 10)}`] : []),
    `**Words customers use**\n${t.topic.search}`,
    `**Tickets**\n${t.topic.ticketIds.slice(0, 5).map((id) => `- ${zendeskUrl}/agent/tickets/${id}`).join('\n')}`,
    'Check the answer with the product team before you publish.',
    `Topic: ${t.topic.topicId}`,
  ].join('\n\n');
}

module.exports = function run({ today, error, solved, topics, history, tasks, zendeskUrl, settings }) {
  const results = topics.map((topic) => {
    const found = judge(topic, settings, today);
    return { topic, ...found, ...follow(topic, found.gap, history, tasks, settings, today) };
  });
  const rank = (r) => (r.gap === 'fix' ? 0 : r.gap === 'recheck' ? 1 : 2); // a wrong article hurts more than a missing one
  const wanted = results.map((r, i) => ({ r, i })).filter((x) => x.r.action === 'task').sort((a, b) => rank(a.r) - rank(b.r) || b.r.topic.customers - a.r.topic.customers || a.i - b.i).map((x) => x.r);
  wanted.slice(settings.maxTasks).forEach((r) => { r.action = 'later'; });
  const chosen = wanted.slice(0, settings.maxTasks);

  const line = (r) => `- ${slackSafe(r.topic.title)} (${r.topic.customers} customers): ${slackSafe(r.reason)}`;
  const list = (title, ...actions) => { const rows = results.filter((r) => actions.includes(r.action)); return rows.length ? ['', title, ...rows.map(line)] : []; };
  const covered = topics.reduce((n, t) => n + t.ticketIds.length, 0);
  return {
    tasks: chosen.map((t) => ({ topicId: t.topic.topicId, title: `${WORK[t.gap].split(',')[0]}: ${t.topic.title}`, priority: t.gap === 'fix' || t.topic.customers >= settings.highCustomers ? 2 : 3, description: taskText(t, zendeskUrl) })),
    question: chosen.length ? [`Create ${chosen.length} task(s) for the help centre?`, ...chosen.map((t) => `- ${WORK[t.gap]}: ${slackSafe(t.topic.title)} (${t.topic.customers} customers, ${slackSafe(t.reason)})`), '', `No keeps these topics quiet for ${settings.snoozeDays} days.`].join('\n') : '',
    rows: results.map((r) => ({ topicId: r.topic.topicId, title: r.topic.title, customers: r.topic.customers, gap: r.gap, action: r.action, reason: r.reason })),
    digest: error ? `:warning: The help centre review for ${today} did not finish: ${error}` : [
      `*Help centre gaps, week to ${today}*`,
      `${solved} solved tickets read. ${results.length} frequent question(s) cover ${covered} of them. ${chosen.length} task(s) proposed.`,
      ...list('*Needs data or a self-service action, not an article*', 'automate'), ...list('*Please look*', 'review'), ...list('*Waiting for next week*', 'later'),
      ...list('*Already in work*', 'in progress', 'measuring', 'settling'), ...list('*Improved*', 'improved'),
    ].join('\n'),
  };
};
