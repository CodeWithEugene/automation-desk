'use strict';

const DAY = 86400000;
const round = (n) => Math.round(n + Number.EPSILON);
const slackSafe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const words = (s) => s.toLowerCase().split(/[^a-z]+/).filter(Boolean);
const JUNIOR = ['assistant', 'intern', 'student', 'trainee'];
const DECIDER = ['ceo', 'cto', 'cfo', 'coo', 'cio', 'chief', 'founder', 'cofounder', 'owner', 'president', 'director', 'head', 'vp'];
const INFLUENCER = ['manager', 'lead', 'principal'];

// Only what is known counts. A missing value lowers the coverage, not the score.
function fitOf(lead, company, s) {
  const parts = [];
  if (company && company.employees !== null) {
    const n = company.employees;
    const points = n >= s.minEmployees && n <= s.maxEmployees ? 35 : n >= s.minEmployees / 2 && n <= s.maxEmployees * 2 ? 17 : 0;
    parts.push({ points, max: 35, note: `${n} employees` });
  }
  if (company && company.industry) parts.push({ points: s.targetIndustries.includes(company.industry) ? 25 : 0, max: 25, note: company.industry });
  const country = lead.country ?? company?.country ?? null;
  if (country) parts.push({ points: s.targetCountries.includes(country) ? 20 : 0, max: 20, note: company?.country && company.country !== country ? `${country} (company data says ${company.country})` : country });
  if (lead.jobTitle) {
    const w = words(lead.jobTitle);
    const has = (list) => w.some((x) => list.includes(x));
    parts.push({ points: has(JUNIOR) ? 0 : has(DECIDER) ? 20 : has(INFLUENCER) ? 12 : 6, max: 20, note: lead.jobTitle });
  }
  const sum = (k) => parts.reduce((t, p) => t + p[k], 0);
  const coverage = sum('max');
  return { coverage, fit: coverage >= s.minCoverage ? round((sum('points') * 100) / coverage) : null, notes: parts.map((p) => `${p.note} ${p.points}/${p.max}`) };
}

// Every signal loses half its value in each half-life.
function interestOf(lead, now, s) {
  const hot = lead.formName !== null && s.hotForms.some((f) => lead.formName.toLowerCase().includes(f));
  const signals = [
    { at: lead.meetingAt, points: 40, what: 'booked a meeting' },
    { at: lead.repliedAt, points: 35, what: 'replied to a sales email' },
    { at: lead.formAt, points: hot ? 40 : 20, what: `sent the form "${lead.formName ?? 'unknown'}"` },
    { at: lead.visitedAt, points: 15, what: 'visited the website' },
    { at: lead.clickedAt, points: 10, what: 'clicked an email' },
  ].filter((x) => x.at !== null).map((x) => ({ ...x, age: (Date.parse(now) - Date.parse(x.at)) / DAY })).filter((x) => x.age >= 0)
    .map((x) => ({ ...x, now: x.points * 0.5 ** (x.age / s.halfLifeDays) }));
  return { interest: Math.min(100, round(signals.reduce((t, x) => t + x.now, 0))), notes: signals.filter((x) => round(x.now) > 0).map((x) => `${x.what} ${Math.floor(x.age)} days ago +${round(x.now)}`) };
}

module.exports = function run({ now, leads, companies, history, failures, settings: s }) {
  const recent = (id, outcomes) => history.some((h) => h.contactId === id && outcomes.includes(h.outcome) && (Date.parse(now) - Date.parse(h.loggedAt)) / DAY < s.repeatDays);
  const scored = leads.map((lead) => {
    const facts = lead.freeMail ? null : companies.find((c) => c.domain === lead.domain) ?? null;
    const company = facts?.status === 'found' ? facts : null;
    const excluded = lead.bounced ? 'the email address bounced' : facts?.status === 'no mail' ? `${lead.domain} cannot receive email` : s.excludedDomains.includes(lead.domain) ? `${lead.domain} is on the exclusion list` : null;
    const { fit, coverage, notes } = fitOf(lead, company, s);
    const { interest, notes: signals } = interestOf(lead, now, s);
    // A ready lead has to fall clearly below the line before it stops being ready.
    const slack = lead.previousTier === 'ready' ? s.hysteresis : 0;
    const warm = interest >= s.interestLine - slack;
    const tier = excluded ? 'excluded' : fit === null ? 'unknown' : fit >= s.fitLine - slack ? (warm ? 'ready' : 'nurture') : warm ? 'check' : 'low';
    return { lead, company, excluded, fit, coverage, interest, tier, warm, reasons: excluded ? [excluded] : [...notes, ...signals] };
  });

  const updates = scored.map((r) => ({ id: r.lead.id, properties: {
    lead_fit_score: r.fit === null ? '' : String(r.fit), lead_interest_score: String(r.interest), lead_tier: r.tier, lead_score_reasons: r.reasons.join('; '), lead_scored_at: now } }));

  const title = (r) => `${slackSafe(r.lead.name)}${r.lead.company ? ` at ${slackSafe(r.lead.company)}` : ''}`;
  const link = (r) => `https://app.hubspot.com/contacts/${s.portalId}/record/0-1/${r.lead.id}`;
  const handoffs = scored.filter((r) => r.tier === 'ready' && !recent(r.lead.id, ['handed over', 'refused'])).sort((a, b) => b.interest - a.interest || (a.lead.id < b.lead.id ? -1 : 1)).map((r) => ({
    contactId: r.lead.id, email: r.lead.email, ownerId: r.lead.ownerId,
    subject: `Call ${r.lead.name}${r.lead.company ? ` (${r.lead.company})` : ''}: fit ${r.fit}, interest ${r.interest}`,
    body: r.reasons.join('\n'),
    message: `:dart: ${title(r)} is ready for sales. Fit ${r.fit}, interest ${r.interest}.\n${r.reasons.map((x) => `- ${slackSafe(x)}`).join('\n')}\n${r.lead.optedOut ? 'Opted out of marketing email.\n' : ''}${r.lead.ownerId ? '' : 'No owner yet. Please claim it.\n'}${link(r)}`,
  }));
  const research = scored.filter((r) => r.tier === 'unknown' && r.warm && !recent(r.lead.id, ['research'])).map((r) => ({ contactId: r.lead.id, email: r.lead.email, line: `- ${title(r)}: interest ${r.interest}, but only ${r.coverage} of 100 fit points are known. ${link(r)}` }));
  const hold = handoffs.length > s.maxHandoffs;
  const count = (t) => scored.filter((r) => r.tier === t).length;
  return {
    counts: { ready: count('ready'), nurture: count('nurture'), check: count('check'), low: count('low'), unknown: count('unknown'), excluded: count('excluded') },
    updates, hold, handoffs, research,
    holdMessage: hold ? `${handoffs.length} leads became ready in one run (limit ${s.maxHandoffs}). A form flood or a wrong threshold can cause this.\n${handoffs.slice(0, 10).map((h) => `- ${slackSafe(h.subject)}`).join('\n')}\n\nHand them all to sales?` : null,
    researchMessage: research.length ? `:mag: Interested leads we know too little about:\n${research.map((r) => r.line).join('\n')}` : null,
    problemMessage: failures.length ? `:warning: Company lookups failed, so these leads were scored without company data:\n${failures.map((f) => `- ${f.domain}: status ${f.status}`).join('\n')}` : null,
  };
};
