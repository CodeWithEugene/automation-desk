'use strict';

const cents = (v) => Math.round(Number(v) * 100);
const money = (c) => (c / 100).toFixed(2);
const round1 = (n) => Math.round((n + Number.EPSILON) * 10) / 10;
const RANK = { block: 0, review: 1 };

module.exports = function run({ now, payroll, lines, previous, changes, accounts, snapshot, checked, settings }) {
  const findings = [];
  const find = (severity, employeeId, name, code, message) => findings.push({ severity, employeeId, name, code, message });
  const forRun = changes.filter((c) => c.periodEnd === payroll.periodEnd);
  // A change counts only when a second person approved it.
  const approved = forRun.filter((c) => c.approvedBy && c.approvedBy !== c.enteredBy);
  const has = (id, type) => approved.some((c) => c.employeeId === id && c.type === type);
  const paid = lines.filter((l) => !l.excluded);
  const before = new Map(previous.map((p) => [p.employeeId, cents(p.gross)]));
  const name = (id) => lines.find((l) => l.employeeId === id)?.name || id;

  if (payroll.truncated) find('block', '', '', 'truncated', 'A list came back at the page limit, so part of the payroll was not checked.');
  for (const c of forRun.filter((x) => !approved.includes(x))) find('review', c.employeeId, name(c.employeeId), 'self-approved', `The ${c.type} change was not approved by a second person, so it explains nothing.`);

  for (const l of paid) {
    const gross = cents(l.gross);
    const add = (severity, code, message) => find(severity, l.employeeId, l.name || l.employeeId, code, message);
    if (!l.known) add('block', 'unknown', 'Paid, but there is no employee record.');
    if (l.terminatedOn && l.terminatedOn < payroll.periodStart && !has(l.employeeId, 'termination_pay')) add('block', 'terminated', `Left on ${l.terminatedOn}, before this pay period, and is still being paid ${money(gross)}.`);
    if (gross <= 0) add('review', 'zero', 'Included with zero pay.');
    if (l.overtimeHours > settings.overtimeHours) add('review', 'overtime', `${l.overtimeHours} overtime hours in the period.`);
    if (!before.has(l.employeeId)) {
      if (!has(l.employeeId, 'new_hire')) add('block', 'new', `New on the payroll at ${money(gross)} with no approved hire.`);
      continue;
    }
    const prev = before.get(l.employeeId);
    const explained = approved.filter((c) => c.employeeId === l.employeeId && ['raise', 'bonus', 'unpaid_leave', 'other'].includes(c.type)).reduce((s, c) => s + cents(c.amount), 0);
    const off = gross - prev - explained;
    if (Math.abs(off) > cents(settings.minDifference) && Math.abs(off) * 100 > settings.reviewPct * prev) {
      const note = explained ? ` Approved changes account for ${money(explained)}.` : '';
      add(Math.abs(off) * 100 > settings.blockPct * prev ? 'block' : 'review', 'variance', `Gross went from ${money(prev)} to ${money(gross)}; ${money(off)} is unexplained.${note}`);
    }
  }

  for (const p of previous) {
    if (cents(p.gross) <= 0 || paid.some((l) => l.employeeId === p.employeeId) || has(p.employeeId, 'unpaid_leave')) continue;
    if (!p.terminatedOn) find('review', p.employeeId, p.name || p.employeeId, 'missing', `Was paid ${money(cents(p.gross))} last run and is not being paid now.`);
  }

  // Account ids reveal a replaced account; routing plus visible digits reveal two people sharing one.
  const paidIds = new Set(paid.map((l) => l.employeeId));
  const mine = (id) => accounts.filter((a) => a.employeeId === id).map((a) => `${a.id}:${a.routing}:${a.last}`).sort().join(' ');
  const last = new Map([...snapshot].sort((a, b) => (a.checkedAt < b.checkedAt ? -1 : a.checkedAt > b.checkedAt ? 1 : 0)).map((s) => [s.employeeId, s.fingerprint]));
  for (const l of paid) {
    const current = mine(l.employeeId);
    if (last.has(l.employeeId) && last.get(l.employeeId) !== current && !has(l.employeeId, 'bank')) find('block', l.employeeId, l.name || l.employeeId, 'bank-changed', 'Bank details changed since the last check with no approved bank change.');
    const shares = accounts.some((a) => a.employeeId === l.employeeId && accounts.some((b) => b.employeeId !== l.employeeId && paidIds.has(b.employeeId) && b.routing === a.routing && b.last === a.last));
    if (shares) find('review', l.employeeId, l.name || l.employeeId, 'shared-account', 'Routing number and visible account digits match another person on this run.');
  }

  const total = paid.reduce((s, l) => s + cents(l.gross), 0);
  const prevTotal = previous.reduce((s, p) => s + cents(p.gross), 0);
  const changePct = prevTotal ? round1(((total - prevTotal) / prevTotal) * 100) : null;
  if (prevTotal && Math.abs(total - prevTotal) * 100 > settings.totalPct * prevTotal) find('review', '', '', 'total', `Total gross moved ${changePct}%, from ${money(prevTotal)} to ${money(total)}.`);

  const key = (f) => `${RANK[f.severity]}|${f.employeeId}|${f.code}|${f.message}`;
  findings.sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0));
  const signature = [payroll.id, total, paid.length, ...findings.map((f) => `${f.employeeId}:${f.code}`)].join('|');
  const verdict = findings.some((f) => f.severity === 'block') ? 'blocked' : findings.length ? 'review' : 'clean';
  const report = [`Payroll for ${payroll.checkDate} (${payroll.periodStart} to ${payroll.periodEnd}): ${verdict}.`,
    `${paid.length} people, gross ${money(total)}${changePct === null ? '' : `, ${changePct}% on the last run`}.`,
    ...findings.map((f) => `- [${f.severity}] ${f.name ? `${f.name}: ` : ''}${f.message}`)].join('\n');
  return {
    status: checked.includes(signature) ? 'unchanged' : verdict, payrollId: payroll.id, checkDate: payroll.checkDate, signature, total: total / 100, previousTotal: prevTotal / 100, changePct, findings, report,
    findingRows: findings.map((f) => ({ payrollId: payroll.id, severity: f.severity, employeeId: f.employeeId, code: f.code, message: f.message, loggedAt: now })),
    snapshot: paid.map((l) => ({ employeeId: l.employeeId, fingerprint: mine(l.employeeId), checkedAt: now })),
  };
};
