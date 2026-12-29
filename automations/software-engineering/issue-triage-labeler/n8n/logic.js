'use strict';

const SECURITY = ['vulnerability', 'cve-', 'xss', 'sql injection', 'remote code execution', 'auth bypass', 'authentication bypass', 'leaked token', 'leaked password'];
const URGENT = ['data loss', 'lost data', 'crash', 'cannot log in', "can't log in", 'outage', 'corrupt'];

const words = (s) => new Set(s.toLowerCase().split(/[^a-z0-9]+/).filter((w) => w.length >= 3));
// Share of title words two issues have in common.
function overlap(a, b) {
  const [x, y] = [words(a), words(b)];
  const both = [...x].filter((w) => y.has(w)).length;
  const all = x.size + y.size - both;
  return all ? both / all : 0;
}

module.exports = function run({ issue, labels, candidates, ai, settings }) {
  const text = `${issue.title}\n${issue.body}`.toLowerCase();
  const out = (route, extra = {}) => ({ route, number: issue.number, labels: [], comment: '', message: '', priority: '', duplicateOf: 0, notes: [], ...extra });
  const link = `${issue.url} "${issue.title}"`;

  // A possible vulnerability gets nothing public: no label, no comment.
  const hit = SECURITY.find((k) => text.includes(k));
  if (hit || ai.security === true) {
    return out('security', { message: `:lock: Possible security report, keep it private: ${issue.url}\nWhy: ${hit ? `mentions "${hit}"` : 'the classifier flagged it'}. Move it to a private advisory if it is real.` });
  }
  const links = (issue.body.match(/https?:\/\//g) ?? []).length;
  if (issue.newAuthor && links >= settings.spamLinks && Array.from(issue.body).length < settings.spamMaxChars) {
    return out('spam', { labels: ['possible-spam'] });
  }

  const human = (why) => out('human', { labels: ['needs-triage'], message: `Please triage by hand: ${link}\nWhy: ${why}.` });
  if (ai.error) return human(`the classifier failed (${ai.error})`);
  if (!['bug', 'feature', 'question'].includes(ai.type)) return human('it is not clearly a bug, feature or question');
  if (!(ai.confidence >= settings.minConfidence && ai.confidence <= 1)) return human('the classifier was not confident enough');

  const notes = [];
  const area = `area:${ai.area}`;
  const applied = [ai.type];
  if (labels.includes(area)) applied.push(area);
  else notes.push(ai.area ? `"${ai.area}" is not an area label here` : 'no area chosen');

  const match = candidates.find((c) => c.number === ai.duplicateOf && c.number !== issue.number);
  if (match && (ai.confidence >= settings.sureConfidence || overlap(issue.title, match.title) >= settings.minOverlap)) {
    return out('duplicate', {
      labels: [...applied, 'possible-duplicate'], duplicateOf: match.number, notes,
      comment: `This looks like #${match.number} (${match.title}). If it is, add your details there. If it is different, say how and a maintainer will take it from here.`,
    });
  }

  const missing = [];
  if (ai.type === 'bug' && ai.hasSteps !== true) missing.push('the steps that lead to the problem');
  if (ai.type === 'bug' && ai.hasVersion !== true) missing.push('the version you are using');

  let priority = '';
  if (ai.type === 'bug') {
    priority = ['p1', 'p2', 'p3'].includes(ai.priority) ? ai.priority : 'p3';
    const quote = String(ai.priorityQuote ?? '').trim().toLowerCase();
    if (priority === 'p1' && !(quote && text.includes(quote))) {
      priority = 'p2';
      notes.push('p1 lowered: the quoted evidence is not in the issue');
    }
    const urgent = URGENT.find((k) => text.includes(k));
    if (urgent && priority === 'p3') {
      priority = 'p2';
      notes.push(`raised to p2 because it mentions "${urgent}"`);
    }
  }

  // Urgent reports are not parked while waiting for details.
  if (missing.length && priority !== 'p1') {
    return out('needs_info', { labels: [...applied, 'needs-info'], priority, notes, comment: `Thanks for the report. To act on it we need ${missing.join(' and ')}.` });
  }
  return out('triaged', {
    labels: priority ? [...applied, `priority:${priority}`] : applied, priority, notes,
    message: priority === 'p1' ? `:rotating_light: Urgent bug: ${link}\nEvidence: "${ai.priorityQuote}"` : '',
  });
};
