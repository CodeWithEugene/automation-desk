'use strict';

const round = (n, d) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const minutes = (from, to) => (Date.parse(to) - Date.parse(from)) / 60000;

function checkBackup({ now, backup, settings }) {
  if (!backup) return [['fail', 'There is no backup to restore']];
  const found = [];
  const age = round(minutes(backup.createdAt, now) / 60, 1);
  if (age > settings.rpoHours) found.push(['fail', `The newest backup is ${age} h old (limit ${settings.rpoHours} h)`]);
  if (backup.previousSizeGb > 0) {
    const share = round((backup.sizeGb / backup.previousSizeGb) * 100, 0);
    if (share < settings.minSizePct) found.push(['warn', `The backup is only ${share}% of the size of the one before (limit ${settings.minSizePct}%)`]);
  }
  if (backup.alreadyTested) found.push(['warn', 'This backup was tested in an earlier drill, so no new copy was made']);
  return found;
}

// Compares one table. The source was counted only up to the time of the backup, so both sides describe the same moment.
function checkTable(name, source, restored, settings) {
  const row = { name, sourceRows: source?.count ?? null, restoredRows: restored?.count ?? null, gapPct: null };
  if (row.sourceRows === null) return [row, ['warn', `${name} is not in the source. Check the table list`]];
  if (row.restoredRows === null) return [row, ['fail', `${name} is missing from the copy`]];
  const [want, got] = [row.sourceRows, row.restoredRows];
  if (want > 0) row.gapPct = round(((want - got) / want) * 100, 2);
  if (want > 0 && got === 0) return [row, ['fail', `${name} is empty in the copy, but the source has ${want} rows`]];
  if (row.gapPct > settings.maxRowGapPct) return [row, ['fail', `${name} lacks ${row.gapPct}% of its rows (${got} of ${want})`]];
  const late = source.newest && restored.newest ? Math.floor(minutes(restored.newest, source.newest)) : 0;
  if (late > settings.maxLagMinutes) return [row, ['fail', `${name}: the newest row in the copy is ${late} min older than in the source`]];
  if (row.gapPct < -settings.maxRowGapPct) return [row, ['warn', `${name} has ${-row.gapPct}% more rows than the source has for that time. Rows were probably deleted since`]];
  return [row, null];
}

function checkObjects(source, restored) {
  const found = [];
  for (const { kind, name, count } of source.filter((r) => r.kind === 'objects')) {
    const got = restored.find((r) => r.kind === kind && r.name === name)?.count ?? 0;
    if (name === 'invalid indexes') { if (got > count) found.push(['warn', `The copy has ${got} invalid index(es), the source ${count}`]); }
    else if (got < count) found.push(['warn', `Only ${got} of ${count} ${name} are in the copy`]);
  }
  return found;
}

module.exports = function run(input) {
  const { now, cluster, backup, restore, source, restored, earlier, leftovers, settings } = input;
  const findings = checkBackup(input);
  const tables = [];
  if (restore && !restore.online) findings.push(['fail', `The copy was not usable after ${restore.minutes} min`]);
  if (restore?.online) {
    if (restore.minutes > settings.rtoMinutes) findings.push(['warn', `The copy was seen ready after ${restore.minutes} min (target ${settings.rtoMinutes} min)`]);
    const pick = (rows, name) => rows.find((r) => r.kind === 'table' && r.name === name);
    for (const { name } of settings.tables) {
      const [row, finding] = checkTable(name, pick(source, name), pick(restored, name), settings);
      tables.push(row);
      if (finding) findings.push(finding);
    }
    findings.push(...checkObjects(source, restored));
  }

  const status = findings.some(([level]) => level === 'fail') ? 'fail' : findings.length ? 'degraded' : 'pass';
  const streak = earlier.findIndex((d) => d.status !== 'fail');
  const failuresInRow = status === 'fail' ? 1 + (streak < 0 ? earlier.length : streak) : 0;
  const lastGood = earlier.find((d) => d.status !== 'fail');
  const age = backup ? round(minutes(backup.createdAt, now) / 60, 1) : null;

  const title = { pass: 'passed', degraded: 'passed with warnings', fail: 'FAILED' }[status];
  const lines = [`Restore drill for ${cluster.name} ${title}.`];
  if (backup) lines.push(`Backup from ${backup.createdAt}, ${age} h old, ${backup.sizeGb} GB.`);
  if (restore?.online) lines.push(`Copy ready within ${restore.minutes} min. ${tables.length} table(s) compared.`);
  if (failuresInRow > 1) lines.push(`This is failure ${failuresInRow} in a row.`);
  if (status === 'fail') lines.push(lastGood ? `Last drill that worked: ${lastGood.startedAt}.` : 'No earlier drill on record has worked.');
  lines.push(...findings.map(([level, text]) => `- ${level === 'fail' ? 'Problem' : 'Warning'}: ${text}`));
  if (leftovers.length) lines.push(`Old test copies still cost money: ${leftovers.map((c) => `${c.name} (since ${c.createdAt.slice(0, 10)})`).join(', ')}. Delete them by hand.`);

  return {
    status, backupAgeHours: age, restoreMinutes: restore?.online ? restore.minutes : null, failuresInRow, escalate: failuresInRow >= settings.escalateAfter,
    copyId: restore?.copyId ?? null, findings: findings.map(([level, text]) => ({ level, text })), tables, message: lines.join('\n'),
  };
};
