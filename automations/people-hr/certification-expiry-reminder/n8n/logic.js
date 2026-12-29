'use strict';

const DAY = 86400000;
const isDate = (s) => /^\d{4}-\d{2}-\d{2}$/.test(String(s)) && !Number.isNaN(Date.parse(s));
const daysBetween = (from, to) => Math.round((Date.parse(to) - Date.parse(from)) / DAY);
const STAGES = [7, 14, 30, 60, 90];

module.exports = function run({ today, people, requirements, certificates, shifts, sent, blocks, settings }) {
  const out = { status: 'nothing', today, notices: [], verify: [], blockShifts: [], leadAlerts: [], missing: [], problems: [], logRows: [] };
  const already = new Set(sent.map((s) => `${s.key}`));
  const note = (key) => { out.logRows.push({ date: today, key }); };
  for (const person of people) {
    const required = requirements.filter((r) => r.role === person.role || r.role === '*');
    const held = certificates.filter((c) => c.employeeId === person.employeeId);
    for (const bad of held.filter((c) => !isDate(c.expires))) out.problems.push(`${person.name}: ${bad.type} has no valid expiry date ("${bad.expires}")`);
    const types = [...new Set([...required.map((r) => r.type), ...held.map((c) => c.type)])];
    for (const type of types) {
      const rule = required.find((r) => r.type === type);
      const rows = held.filter((c) => c.type === type && isDate(c.expires)).sort((a, b) => (a.expires < b.expires ? 1 : a.expires > b.expires ? -1 : 0));
      // The newest verified certificate counts. A newer unverified upload does not extend anything.
      const current = rows.find((c) => c.verified);
      const pending = rows.find((c) => !c.verified && (!current || c.expires > current.expires));
      if (pending) {
        const key = `verify|${pending.certId}`;
        if (!already.has(key)) { out.verify.push({ certId: pending.certId, name: person.name, type, expires: pending.expires, evidence: pending.evidence }); note(key); }
      }
      if (!current) {
        if (!rule) continue;
        const key = `missing|${person.employeeId}|${type}`;
        if (!pending && !already.has(key)) { out.missing.push(`${person.name} (${person.role}) has no verified ${type}`); note(key); }
      }
      const left = current ? daysBetween(today, current.expires) : null;
      // A certificate is valid through its expiry date. Grace days apply only if the requirement grants them.
      const lapsed = !current || left < -(rule?.graceDays ?? 0);
      if (current) {
        const stage = left < 0 ? 'expired' : STAGES.find((s) => left <= s) ?? null;
        const key = `${current.certId}|${current.expires}|${stage}`;
        // Only the most urgent stage is sent, so a job that was down does not send five emails at once.
        if (stage !== null && !already.has(key) && !(pending && stage !== 'expired')) {
          const toLead = stage === 'expired' || stage <= settings.leadFromDays;
          out.notices.push({ email: person.email, name: person.name, type, stage: String(stage), daysLeft: left, expires: current.expires,
            subject: left < 0 ? `Your ${type} has expired` : `Your ${type} expires in ${left} day(s)`,
            text: [`Hello ${person.name},`, '', left < 0 ? `Your ${type} expired on ${current.expires}.` : `Your ${type} expires on ${current.expires}, in ${left} day(s).`, 'Please book the renewal and upload the new certificate. It counts once somebody has checked it.'].join('\n') });
          if (toLead) out.leadAlerts.push(`${person.name}: ${type} ${left < 0 ? `expired on ${current.expires}` : `expires ${current.expires}`} (lead: ${person.leadName})`);
          note(key);
        }
      }
      if (!rule || !rule.blocksShifts) continue;
      // Shifts that would be worked without cover: after the certificate and its grace have run out.
      const uncovered = shifts.filter((s) => s.employeeId === person.employeeId && s.requires === type && s.date >= today
        && (lapsed || daysBetween(current.expires, s.date) > rule.graceDays) && !blocks.some((b) => b.shiftId === s.shiftId));
      for (const s of uncovered) out.blockShifts.push({ shiftId: s.shiftId, date: s.date, employeeId: person.employeeId, name: person.name, type });
    }
  }
  out.blockShifts.sort((a, b) => (a.date < b.date ? -1 : a.date > b.date ? 1 : a.shiftId < b.shiftId ? -1 : 1));
  const acted = ['notices', 'verify', 'blockShifts', 'missing', 'problems'].some((k) => out[k].length);
  out.status = acted ? 'work' : 'nothing';
  out.blockText = `${out.blockShifts.length} rostered shift(s) have no valid certificate:\n${out.blockShifts.map((s) => `- ${s.date} ${s.name}, shift ${s.shiftId}: ${s.type}`).join('\n')}\nMark them as not allowed to be worked?`;
  out.leadText = `Certificates that need your attention:\n${out.leadAlerts.map((a) => `- ${a}`).join('\n')}`;
  out.gapText = `Certificate records to fix:\n${[...out.missing, ...out.problems].map((a) => `- ${a}`).join('\n')}`;
  return out;
};
