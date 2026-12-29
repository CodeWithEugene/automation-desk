'use strict';

const RISKY_FILE = /\.(html?|iso|img|js|vbs|lnk|zip|one|exe|scr)$/i;
const flat = (s) => String(s).toLowerCase().replace(/\s+/g, ' ').trim();
const within = (domain, list) => list.some((d) => domain === d || domain.endsWith(`.${d}`));

// The registrable part, roughly: the last two labels, or three under a two-letter country code such as co.uk.
function registrable(domain) {
  const p = domain.split('.');
  const n = p.length > 2 && p.at(-1).length === 2 && p.at(-2).length <= 3 ? 3 : 2;
  return p.slice(-n).join('.');
}
const skeleton = (s) => s.replace(/rn/g, 'm').replace(/vv/g, 'w').replace(/0/g, 'o').replace(/1/g, 'l').replace(/-/g, '');

function distance(a, b) {
  let row = [...Array(b.length + 1).keys()];
  for (let i = 1; i <= a.length; i++) {
    const next = [i];
    for (let j = 1; j <= b.length; j++) next[j] = Math.min(row[j] + 1, next[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    row = next;
  }
  return row[b.length];
}

// A domain that is not ours but reads like one of ours.
function imitates(domain, own) {
  if (within(domain, own)) return null;
  const label = registrable(domain).split('.')[0];
  return own.find((o) => {
    const ours = registrable(o).split('.')[0];
    return skeleton(label) === skeleton(ours) || (ours.length >= 5 && (distance(label, ours) <= 1 || label.includes(ours)));
  }) ?? null;
}

// Claude only counts when its quotes are really in the message.
function wording(judgement, message) {
  const points = { credential_theft: 3, payment_fraud: 3, malware_delivery: 3, impersonation: 2, marketing: 0, benign: 0, unclear: 0 };
  if (!judgement || judgement.error || !(judgement.intent in points) || !Array.isArray(judgement.quotes)) return { points: 0, failed: true, reason: 'The wording could not be judged' };
  if (!points[judgement.intent]) return { points: 0 };
  const text = flat(`${message.subject} ${message.bodyText}`);
  const found = judgement.quotes.filter((q) => flat(q).length >= 8 && text.includes(flat(q)));
  if (!found.length) return { points: 0, failed: true, reason: 'The wording check quoted text that is not in the message' };
  return { points: points[judgement.intent], reason: `Wording reads as ${judgement.intent.replace(/_/g, ' ')}: "${found[0]}"` };
}

module.exports = function run(data) {
  const { message, links, files, clicks, reputation, ages, settings } = data;
  const sender = message.sender.toLowerCase();
  const domain = sender.split('@').at(-1);
  const campaignKey = `${sender}|${message.subject.trim().toLowerCase()}`;
  const reasons = [];
  let score = 0, hard = false;
  const add = (points, reason) => { score += points; reasons.push(reason); };

  if (/phish|malware/i.test(message.threatTypes)) { hard = true; reasons.push(`Defender labels it ${message.threatTypes}`); }
  for (const r of reputation.filter((x) => x.known && x.malicious > 0)) {
    const what = r.kind === 'file' ? `attachment ${files.find((f) => f.sha256 === r.id)?.name ?? r.id}` : `domain ${r.id}`;
    if (r.malicious >= settings.vtHardCount) { hard = true; reasons.push(`${r.malicious} engines flag the ${what}`); }
    else add(2, `${r.malicious} engine(s) flag the ${what}`);
  }
  for (const d of [...new Set([domain, ...links])]) {
    const copied = imitates(d, settings.ownDomains);
    if (copied) { add(3, `${d} imitates ${copied}`); break; }
  }
  const young = ages.filter((a) => a.ageDays !== null).sort((a, b) => a.ageDays - b.ageDays)[0];
  if (young && young.ageDays < settings.newDomainDays) add(3, `${young.domain} was registered ${young.ageDays} day(s) ago`);
  else if (young && young.ageDays < 90) add(1, `${young.domain} is less than 90 days old`);

  const { spf, dkim, dmarc } = message.authentication;
  if (dmarc === 'fail') add(2, 'DMARC failed');
  else if (spf === 'fail' && dkim !== 'pass') add(1, 'SPF failed and there is no valid DKIM signature');
  if (message.replyTo && registrable(message.replyTo.toLowerCase().split('@').at(-1)) !== registrable(domain)) add(2, `Replies go to ${message.replyTo}, not to the sender's domain`);
  const risky = files.find((f) => RISKY_FILE.test(f.name));
  if (risky) add(2, `Attachment ${risky.name} is a type often used to deliver malware`);

  const judged = wording(data.judgement, message);
  if (judged.reason) add(judged.points, judged.reason);

  const simulation = within(domain, settings.simulationDomains);
  const trusted = within(domain, settings.trustedDomains) && dmarc === 'pass';
  let verdict;
  if (simulation) verdict = 'simulation';
  else if (hard) verdict = 'malicious';
  else if (trusted) verdict = 'clean';
  else if (score >= 6) verdict = 'malicious';
  else if (score >= 3 || judged.failed) verdict = 'suspicious';
  else verdict = 'clean';

  const route = verdict === 'malicious' ? 'contain' : verdict === 'suspicious' ? 'analyst' : 'close';
  const remove = route === 'contain' ? message.copies.filter((c) => ['Delivered', 'Junked'].includes(c.delivery)).map((c) => ({ networkMessageId: c.networkMessageId, recipientEmailAddress: c.recipient })) : [];
  const clickers = route === 'close' ? [] : [...new Set(clicks.map((c) => c.user.toLowerCase()))].sort();
  const severity = clickers.length ? 'high' : route === 'contain' ? 'medium' : 'low';
  const reply = {
    malicious: 'Thank you for reporting. This looks like a phishing message. Do not click its links or open its files. If you already did, tell IT now.',
    suspicious: 'Thank you for reporting. A security analyst will look at this message. Please do not click its links or reply until you hear back.',
    clean: 'Thank you for reporting. We found no sign that this message is harmful. Report anything else that looks wrong.',
    simulation: 'Well spotted. That was a training message from our security team, and reporting it was the right thing to do.',
  }[verdict];
  const head = `Reported message "${message.subject}" from ${sender}: ${verdict.toUpperCase()} (score ${score}). Recipients: ${message.copies.length}, still in mailboxes: ${remove.length}, clicked: ${clickers.length}.`;
  return { verdict, route, severity, score, reasons, remove, clickers, campaignKey, message: [head, ...reasons.map((r) => `- ${r}`)].join('\n'), reply };
};
