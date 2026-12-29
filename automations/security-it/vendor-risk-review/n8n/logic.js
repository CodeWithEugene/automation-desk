'use strict';

const DONE = ['reviewed', 'accepted', 'rejected'];
const age = (date, now) => (Number.isNaN(Date.parse(date)) ? null : Math.floor((Date.parse(now) - Date.parse(date)) / 86400000));
const yes = (v) => v.toLowerCase() === 'yes';

// Inherent risk: what the vendor can touch, before looking at any of its controls.
function tierOf(v) {
  const data = v.dataClass.toLowerCase(), access = v.access.toLowerCase(), crit = v.criticality.toLowerCase();
  const sensitive = data === 'personal' || data === 'restricted';
  const deep = access === 'production' || access === 'admin';
  if ((sensitive && deep) || crit === 'critical') return 1;
  if (sensitive || deep || crit === 'high') return 2;
  return data === 'internal' || access === 'limited' ? 3 : 4;
}

module.exports = function run({ now, vendors, kev, log }) {
  const actions = [], waiting = [], counts = { request: 0, chase: 0, accept: 0, clear: 0 };
  for (const v of vendors) {
    const tier = tierOf(v);
    if (tier === 4) continue;
    const history = log.filter((r) => r.vendor === v.vendor);
    const done = history.filter((r) => DONE.includes(r.status)).at(-1);
    const since = history.slice(done ? history.indexOf(done) + 1 : 0);
    const asked = since.find((r) => r.status === 'requested');
    const mine = (kev ?? []).filter((k) => k.vendor === v.kevName.toLowerCase());
    const fresh = done ? mine.filter((k) => Date.parse(k.added) > Date.parse(done.at)) : [];
    const cadence = tier === 3 ? 730 : 365;
    if (done && age(done.at, now) < cadence && !fresh.length && !asked) continue;

    const gaps = [];
    if (tier <= 2) {
      const old = age(v.periodEnd, now);
      const bridge = age(v.bridgeTo, now);
      if (!v.assurance || old === null) gaps.push('a SOC 2 Type II or ISO 27001 report');
      else if (old > 365 && !(bridge !== null && bridge <= 90)) gaps.push('a current assurance report or bridge letter');
    }
    if (v.dataClass.toLowerCase() === 'personal' && !yes(v.dpa)) gaps.push('a signed data processing agreement');
    if (!yes(v.mfa)) gaps.push('confirmation that staff access uses multi-factor authentication');
    if (!yes(v.encryption)) gaps.push('confirmation of encryption at rest and in transit');
    if (tier === 1 && !yes(v.incidentPlan)) gaps.push('your incident notification procedure');

    const findings = [];
    let points = gaps.length * 2;
    const add = (n, what) => { points += n; findings.push(what); };
    if (Number(v.exceptions) > 0) add(2, `${Number(v.exceptions)} exception(s) in the assurance report`);
    const recent = mine.filter((k) => age(k.added, now) <= 365);
    if (recent.length) add(2, `${recent.length} known exploited vulnerabilities in 12 months, latest ${recent.map((k) => k.cve).sort().at(-1)}`);
    if (v.dmarc === 'weak') add(1, 'DMARC is not enforced');
    if (!v.securityTxt) add(1, 'no security.txt contact');
    if (kev === null) findings.push('the exploited vulnerability list could not be read');
    const residual = points >= (tier === 1 ? 4 : 6) ? 'high' : points >= 2 ? 'medium' : 'low';

    let action;
    if (gaps.length) {
      if (!asked) action = 'request';
      else if (age(asked.at, now) >= 30 && !since.some((r) => r.status === 'chased')) action = 'chase';
      else { waiting.push(`${v.vendor}: waiting for evidence since ${asked.at.slice(0, 10)}`); continue; }
    } else action = residual === 'high' ? 'accept' : 'clear';
    counts[action] += 1;

    const detail = [...gaps.map((g) => `missing ${g}`), ...findings].join('; ') || 'no gaps or findings';
    const head = `${v.vendor} (tier ${tier}, residual ${residual}, owner ${v.owner || 'unknown'})`;
    const email = `Hello,\n\nAs part of our ${tier === 3 ? 'two yearly' : 'annual'} security review of ${v.vendor}, please send us:\n${gaps.map((g) => `- ${g}`).join('\n')}\n\nA reply within 30 days is appreciated.\n\nThank you.`;
    const texts = {
      request: { question: `${head} is missing evidence. Send this to ${v.contact || 'nobody: add a contact'}?\n\n${email}`, subject: `Security review: evidence needed from ${v.vendor}`, text: email },
      chase: { question: '', subject: `Vendor has not sent evidence: ${v.vendor}`, text: `${head} has not answered since ${asked?.at.slice(0, 10)}. Still open: ${detail}.` },
      accept: { question: `${head} has no missing evidence but stays high risk: ${detail}. Accept the risk for a year?`, subject: `Reduce risk from ${v.vendor}`, text: `${head} was not accepted. Findings: ${detail}.` },
      clear: { question: '', subject: '', text: '' },
    };
    actions.push({ action, vendor: v.vendor, contact: v.contact, tier, residual, detail, ...texts[action] });
  }
  const summary = actions.length || waiting.length
    ? [`Vendor reviews: ${counts.request} need evidence, ${counts.chase} to chase, ${counts.accept} need a risk decision, ${counts.clear} clean.`, ...waiting.map((w) => `- ${w}`)].join('\n') : '';
  return { actions, summary };
};
