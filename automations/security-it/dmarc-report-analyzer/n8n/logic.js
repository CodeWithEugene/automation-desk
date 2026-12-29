'use strict';

const ipv4 = (s) => {
  const p = s.split('.');
  return p.length === 4 && p.every((x) => /^\d{1,3}$/.test(x) && Number(x) < 256) ? p.reduce((n, x) => n * 256 + Number(x), 0) : null;
};

// IPv4 ranges are matched by prefix length; anything else must match exactly.
function inRange(ip, cidr) {
  const [base, bits] = cidr.split('/');
  const a = ipv4(ip), b = ipv4(base);
  if (a === null || b === null) return ip === cidr;
  const size = 2 ** (32 - (bits === undefined ? 32 : Number(bits)));
  return Math.floor(a / size) === Math.floor(b / size);
}

const STAGES = { quarantine: [25, 50, 100] };
function nextStage({ p, pct }) {
  if (p === 'none') return { p: 'quarantine', pct: 10 };
  if (p !== 'quarantine') return null;
  const up = STAGES.quarantine.find((x) => x > pct);
  return up ? { p: 'quarantine', pct: up } : { p: 'reject', pct: 100 };
}

const tagsOf = (record) => Object.fromEntries(record.split(';').map((t) => t.trim()).filter(Boolean).map((t) => [t.split('=')[0].trim(), t.slice(t.indexOf('=') + 1).trim()]));

module.exports = function run({ key, report, dnsRecord, ptr, senders, history, seen, settings }) {
  const { domain, policy } = report;
  const byIp = new Map();
  for (const r of report.records) {
    const s = byIp.get(r.ip) ?? { ip: r.ip, count: 0, failed: 0, ownSignature: false };
    s.count += r.count;
    if (r.dkim !== 'pass' && r.spf !== 'pass') s.failed += r.count;
    if (r.dkimAuth.some((d) => d.domain === domain || d.domain.endsWith(`.${domain}`))) s.ownSignature = true;
    byIp.set(r.ip, s);
  }
  const sources = [...byIp.values()].map((s) => {
    const sender = senders.find((x) => inRange(s.ip, x.cidr));
    let kind;
    if (sender) kind = s.failed ? 'broken' : 'aligned';
    else if (!s.failed) kind = 'unlisted';
    else kind = s.ownSignature ? 'forwarded' : 'unknown';
    return { ip: s.ip, service: sender ? sender.service : '', owner: sender ? sender.owner : '', kind, count: s.count, failed: s.failed, host: ptr[s.ip] ?? '', isNew: !seen.includes(s.ip) };
  }).sort((a, b) => b.failed - a.failed || (a.ip < b.ip ? -1 : 1));

  const sum = (kind, f) => sources.filter((s) => !kind || s.kind === kind).reduce((n, s) => n + s[f], 0);
  const total = sum(null, 'count'), failed = sum(null, 'failed'), knownFailed = sum('broken', 'failed'), unknownFailed = sum('unknown', 'failed');
  const line = (s) => `- ${s.ip}${s.host ? ` (${s.host})` : ''}: ${s.failed} of ${s.count} failed${s.isNew ? ', first seen' : ''}`;

  const broken = sources.filter((s) => s.kind === 'broken');
  const brokenText = broken.length ? [`${domain}: ${knownFailed} messages from your own senders fail DMARC. Fix DKIM signing or SPF before tightening.`,
    ...broken.map((s) => `${line(s)} [${s.service}, owner ${s.owner}]`)].join('\n') : '';
  const spoofText = unknownFailed >= settings.spoofThreshold ? [`:rotating_light: ${domain}: ${unknownFailed} messages from senders not in your list failed DMARC (${report.org}, policy ${policy.p}).`,
    ...sources.filter((s) => s.kind === 'unknown').slice(0, 5).map(line)].join('\n') : '';

  const days = history.days + 1, volume = history.total + total;
  const tags = dnsRecord ? tagsOf(dnsRecord) : null;
  const inSync = !!tags && tags.p === policy.p && Number(tags.pct ?? 100) === policy.pct;
  const next = nextStage(policy);
  let hold = '';
  if (!next) hold = 'already at p=reject';
  else if (!inSync) hold = 'the record in DNS differs from the one this report was judged under';
  else if (history.knownFailed + knownFailed > 0) hold = 'a known sender failed during this stage';
  else if (days < settings.readyDays) hold = `only ${days} of ${settings.readyDays} days at this stage`;
  else if (volume < settings.readyMessages) hold = `only ${volume} of ${settings.readyMessages} messages at this stage`;
  let proposal = '';
  let proposalText = '';
  if (!hold) {
    const rest = Object.entries(tags).filter(([k]) => !['v', 'p', 'pct'].includes(k)).map(([k, v]) => `; ${k}=${v}`).join('');
    proposal = `v=DMARC1; p=${next.p}; pct=${next.pct}${rest}`;
    proposalText = `${domain} has had ${days} days and ${volume} messages at p=${policy.p} pct=${policy.pct} with no failure from a known sender. Move to p=${next.p} pct=${next.pct}?\n\n${proposal}`;
  }
  return { key, domain, policy: `${policy.p}:${policy.pct}`, end: report.end, total, failed, knownFailed, unknownFailed, sources, brokenText, spoofText, hold, proposal, proposalText };
};
