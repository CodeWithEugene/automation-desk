'use strict';

const DAY = 86400000;
const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const money = (n) => (n === null ? 'cost not estimated' : `USD ${n}/month`);

module.exports = function run({ now, project, disks, addresses, vms, dns, dnsKnown, prices, ledger, incomplete, settings }) {
  const today = now.slice(0, 10);
  const days = (at) => Math.floor((Date.parse(now) - Date.parse(at)) / DAY);
  const rows = (key, status, since) => ledger.filter((r) => r.resource === key && r.status === status && Date.parse(r.at) >= Date.parse(since));
  const kept = (r) => String(r.labels['keep-until'] ?? '') >= today;
  const diskCost = (d) => (d.type in prices ? round(prices[d.type] * d.sizeGb) : null);
  const findings = [];
  const ready = [];
  let waiting = 0;

  const add = (kind, r, place, why, monthlyUsd) => findings.push({ kind, key: r.key, name: r.name, place, why, monthlyUsd, owner: r.labels.owner ?? 'no owner label' });

  // A resource is reported first and offered for removal only after the grace period. `blocker` means never remove it here.
  function judge(kind, r, place, since, why, monthlyUsd, blocker) {
    const seen = rows(r.key, 'noticed', since);
    if (blocker) { if (!seen.length) add(kind, r, place, `${why}; ${blocker}`, monthlyUsd); return; }
    if (rows(r.key, 'declined', since).some((x) => days(x.at) < settings.declineDays)) return;
    if (!seen.length) add(kind, r, place, why, monthlyUsd);
    else if (days(seen.map((x) => x.at).sort()[0]) >= settings.graceDays) ready.push({ kind, key: r.key, id: r.id, name: r.name, place, why, monthlyUsd, owner: r.labels.owner ?? 'no owner label', since, snapshot: kind === 'disk' ? `idle-${r.id}-${since.slice(0, 10).replaceAll('-', '')}` : null });
    else waiting += 1;
  }

  for (const d of disks) {
    const since = d.lastDetachAt ?? d.createdAt;
    if (d.status !== 'READY' || d.users > 0 || kept(d) || days(since) < settings.minIdleDays) continue;
    const managed = /^(pvc|gke)-/.test(d.name) || d.description.includes('kubernetes.io');
    judge('disk', d, d.zone, since, `unattached for ${days(since)} days`, diskCost(d), managed ? 'made by Kubernetes, so the cluster owner must remove it' : null);
  }

  for (const a of addresses) {
    if (a.status !== 'RESERVED' || a.addressType !== 'EXTERNAL' || a.users > 0 || kept(a) || days(a.createdAt) < settings.minIdleDays) continue;
    const names = dns.filter((r) => r.ip === a.address).map((r) => r.name);
    const blocker = names.length ? `DNS name ${names.join(', ')} still points to it` : dnsKnown ? null : 'DNS could not be checked';
    judge('address', a, a.region, a.createdAt, `reserved and unused, created ${days(a.createdAt)} days ago`, 'address' in prices ? prices.address : null, blocker);
  }

  for (const v of vms) {
    if (kept(v) || rows(v.key, 'noticed', v.createdAt).some((x) => days(x.at) < settings.declineDays)) continue;
    if (v.status === 'TERMINATED' && v.lastStopAt && days(v.lastStopAt) >= settings.stoppedDays) {
      const costs = v.diskKeys.map((k) => disks.find((d) => d.key === k)).map((d) => (d ? diskCost(d) : null));
      add('vm', v, v.zone, `stopped for ${days(v.lastStopAt)} days; its disks still bill`, costs.length && !costs.includes(null) ? round(costs.reduce((s, c) => s + c, 0)) : null);
    } else if (v.status === 'RUNNING' && v.cpuPeaks.length >= settings.cpuMinDays && v.cpuPeaks.every((p) => p * 100 < settings.cpuPeakPct)) {
      add('vm', v, v.zone, `CPU peak ${round(Math.max(...v.cpuPeaks) * 100, 1)}% over ${v.cpuPeaks.length} days`, null);
    }
  }

  const partial = incomplete.length > 0;
  if (partial) waiting += ready.length;
  ready.sort((a, b) => (b.monthlyUsd ?? -1) - (a.monthlyUsd ?? -1) || (a.key < b.key ? -1 : 1));
  const remove = partial ? [] : ready.slice(0, settings.maxPerRun);
  const deferred = partial ? 0 : ready.length - remove.length;

  const line = (f) => `- ${f.kind} ${f.name} (${f.place}): ${f.why}, ${money(f.monthlyUsd)}, owner: ${f.owner}`;
  const total = round(findings.reduce((s, f) => s + (f.monthlyUsd ?? 0), 0));
  const message = [`Idle resources in ${project}: ${findings.length} new, ${remove.length} ready to remove, ${waiting} waiting. Known cost of the new ones: USD ${total}/month.`,
    ...findings.map(line), ...(partial ? [`Scan incomplete, so nothing will be removed: ${incomplete.join('; ')}.`] : [])].join('\n');
  const vmList = findings.filter((f) => f.kind === 'vm');
  return {
    status: partial ? 'partial' : 'ok', report: findings.length > 0 || partial, findings, remove, vms: vmList, waiting, deferred, message,
    newRows: findings.map((f) => ({ resource: f.key, kind: f.kind, name: f.name, status: 'noticed', monthlyUsd: f.monthlyUsd, at: now })),
    vmText: vmList.map(line).join('\n'),
    approvalText: ['Remove these idle resources? Each disk is snapshotted first. A released IP address may not be available again.', ...remove.map(line)].join('\n'),
  };
};
