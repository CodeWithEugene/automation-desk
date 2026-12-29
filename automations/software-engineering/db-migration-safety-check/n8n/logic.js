'use strict';

// Splits SQL into statements of lower-case tokens. Comments vanish and string bodies become ' so that no text inside them is read as SQL.
function statements(sql) {
  const out = [];
  let tokens = [], word = '', line = 1, start = 1;
  const flush = () => { if (word) { if (!tokens.length) start = line; tokens.push(word.toLowerCase()); word = ''; } };
  const end = () => { flush(); if (tokens.length) out.push({ line: start, tokens }); tokens = []; };
  const skipTo = (i, close) => {
    const at = sql.indexOf(close, i);
    const stop = at < 0 ? sql.length : at + close.length;
    for (let k = i; k < stop; k += 1) if (sql[k] === '\n') line += 1;
    return stop - 1;
  };
  for (let i = 0; i < sql.length; i += 1) {
    const c = sql[i], two = sql.slice(i, i + 2);
    const tag = c === '$' ? /^\$[A-Za-z_]*\$/.exec(sql.slice(i)) : null;
    if (two === '--') { flush(); i = skipTo(i + 2, '\n'); }
    else if (two === '/*') { flush(); i = skipTo(i + 2, '*/'); }
    else if (c === "'") { flush(); if (!tokens.length) start = line; tokens.push("'"); i = skipTo(i + 1, "'"); }
    else if (tag) { flush(); if (!tokens.length) start = line; tokens.push("'"); i = skipTo(i + tag[0].length, tag[0]); }
    else if (c === '"') { const stop = skipTo(i + 1, '"'); word += sql.slice(i + 1, stop); i = stop; }
    else if (c === ';') end();
    else if (c === '(' || c === ')' || c === ',') { flush(); if (!tokens.length) start = line; tokens.push(c); }
    else if (/\s/.test(c)) { flush(); if (c === '\n') line += 1; }
    else word += c;
  }
  end();
  return out;
}

const has = (t, ...seq) => t.some((_, i) => seq.every((w, k) => t[i + k] === w));
const table = (name) => (name ?? '').replace(/^public\./, '');
// The first name after the keywords, skipping IF [NOT] EXISTS and ONLY.
function after(t, ...skip) {
  let i = 0;
  while (i < t.length && ['if', 'not', 'exists', 'only', ...skip].includes(t[i])) i += 1;
  return table(t[i]);
}
// ALTER TABLE takes several actions separated by commas outside parentheses.
function actions(t) {
  const parts = [[]];
  let depth = 0;
  for (const w of t) {
    if (w === '(') depth += 1;
    if (w === ')') depth -= 1;
    if (w === ',' && depth === 0) parts.push([]); else parts.at(-1).push(w);
  }
  return parts;
}

const VOLATILE = ['random', 'clock_timestamp', 'gen_random_uuid', 'uuid_generate_v4', 'nextval', 'timeofday'];
const RULES = {
  'edited-migration': ['breaking', 'a migration that already exists was changed or removed, so databases that ran it will differ', 'add a new migration instead'],
  'concurrently-in-transaction': ['breaking', 'CONCURRENTLY cannot run inside a transaction', 'run it outside BEGIN and COMMIT'],
  'drop-table': ['breaking', 'dropping a table destroys its data', 'stop all reads and writes first and keep a backup'],
  'drop-column': ['breaking', 'dropping a column destroys data and breaks running code that selects it', 'remove the code first, drop in a later release'],
  'rename': ['breaking', 'running code still uses the old name', 'add the new name, move the code, then remove the old one'],
  'truncate': ['breaking', 'TRUNCATE destroys every row', 'delete in batches, or confirm the data is disposable'],
  'write-without-where': ['lock', 'an UPDATE or DELETE without WHERE rewrites the whole table in one transaction', 'work in batches with a WHERE clause'],
  'index-not-concurrent': ['lock', 'building an index blocks writes until it finishes', 'use CREATE INDEX CONCURRENTLY'],
  'drop-index-not-concurrent': ['lock', 'dropping an index takes an exclusive lock', 'use DROP INDEX CONCURRENTLY'],
  'required-column': ['breaking', 'NOT NULL without a default fails when rows exist and breaks old inserts', 'add it nullable, backfill, then enforce'],
  'volatile-default': ['lock', 'a volatile default rewrites the table under an exclusive lock', 'add the column without a default, then backfill in batches'],
  'type-change': ['lock', 'changing a type usually rewrites the table and its indexes under an exclusive lock', 'add a new column and backfill'],
  'set-not-null': ['lock', 'SET NOT NULL scans the table under an exclusive lock', 'add CHECK (col IS NOT NULL) NOT VALID, VALIDATE it, then SET NOT NULL'],
  'constraint-without-not-valid': ['lock', 'adding the constraint scans the table while blocking writes', 'add it NOT VALID, then VALIDATE CONSTRAINT'],
  'unique-without-index': ['lock', 'the index is built while the table is locked', 'CREATE UNIQUE INDEX CONCURRENTLY, then ADD CONSTRAINT USING INDEX'],
  'full-rewrite': ['lock', 'VACUUM FULL, CLUSTER and plain REINDEX lock the table while rewriting it', 'use REINDEX CONCURRENTLY or an online repack tool'],
};

// Rules that apply to one statement: [rule, table name or null].
function inspect(t, inTransaction, indexes) {
  const found = [];
  const head = `${t[0]} ${t[1] ?? ''}`;
  if (t.includes('concurrently') && inTransaction) found.push(['concurrently-in-transaction', null]);
  if (head === 'create index' || (head === 'create unique' && t[2] === 'index')) {
    if (!t.includes('concurrently')) found.push(['index-not-concurrent', after(t.slice(t.indexOf('on') + 1))]);
  } else if (head === 'drop index') {
    if (!t.includes('concurrently')) found.push(['drop-index-not-concurrent', indexes.get(after(t.slice(2))) ?? after(t.slice(2))]);
  } else if (head === 'drop table') found.push(['drop-table', after(t.slice(2))]);
  else if (t[0] === 'truncate') found.push(['truncate', after(t.slice(1), 'table')]);
  else if ((t[0] === 'update' || head === 'delete from') && !t.includes('where')) found.push(['write-without-where', after(t.slice(t[0] === 'update' ? 1 : 2))]);
  else if ((t[0] === 'vacuum' && t.includes('full')) || t[0] === 'cluster' || (t[0] === 'reindex' && !t.includes('concurrently'))) found.push(['full-rewrite', t.length > 1 ? table(t.at(-1)) : null]);
  else if (head === 'alter table') {
    let i = 2;
    while (['if', 'exists', 'only'].includes(t[i])) i += 1;
    const name = table(t[i]);
    for (const a of actions(t.slice(i + 1))) {
      const add = (rule) => found.push([rule, name]);
      const constraint = a[0] === 'add' && ['constraint', 'foreign', 'check', 'unique', 'primary'].includes(a[1]);
      if (a[0] === 'rename') add('rename');
      else if (constraint) {
        if ((a.includes('references') || a.includes('check')) && !has(a, 'not', 'valid')) add('constraint-without-not-valid');
        if ((a.includes('unique') || a.includes('primary')) && !has(a, 'using', 'index')) add('unique-without-index');
      } else if (a[0] === 'add') {
        if (has(a, 'not', 'null') && !a.includes('default') && !a.includes('generated')) add('required-column');
        const value = a.includes('default') ? a.slice(a.indexOf('default') + 1) : [];
        if (value.some((w) => VOLATILE.includes(w)) || a.some((w) => w === 'serial' || w === 'bigserial')) add('volatile-default');
        if (a.includes('unique') || a.includes('primary')) add('unique-without-index');
      } else if (a[0] === 'drop') {
        if (!['constraint', 'default', 'not'].includes(a[1])) add('drop-column');
      } else if (a[0] === 'alter') {
        if (has(a, 'set', 'not', 'null')) add('set-not-null');
        else if (a.includes('type')) add('type-change');
      }
    }
  }
  return found;
}

module.exports = function run({ pr, settings, files, tables, indexes, approved }) {
  const rows = new Map(tables.map((x) => [x.name, x.rows]));
  const onTable = new Map(indexes.map((x) => [x.index, x.table]));
  const parsed = files.map((f) => ({ ...f, list: f.sql === null ? [] : statements(f.sql) }));
  const created = new Set(parsed.flatMap((f) => f.list.filter((s) => has(s.tokens, 'create', 'table')).map((s) => after(s.tokens.slice(s.tokens.indexOf('table') + 1)))));
  const findings = [];
  for (const file of parsed) {
    const report = (rule, name, line) => {
      const [kind, why, fix] = RULES[rule];
      // A table made in this pull request has no rows and no readers yet.
      if (name && created.has(name)) return;
      const size = name && rows.has(name) && rows.get(name) >= 0 ? rows.get(name) : null;
      // Locks on a small table are over in moments. Lost data and broken code do not depend on size.
      const level = kind === 'lock' && size !== null && size < settings.smallRows ? 'warning' : 'blocking';
      findings.push({ file: file.path, line, rule, table: name, rows: size, level, why, fix });
    };
    if (file.status !== 'added') report('edited-migration', null, 1);
    if (file.sql === null) continue;
    let inTransaction = false, timeout = false;
    for (const { line, tokens } of file.list) {
      if (tokens[0] === 'begin' || has(tokens, 'start', 'transaction')) inTransaction = true;
      if (tokens[0] === 'commit') inTransaction = false;
      if (tokens[0] === 'set' && tokens.some((w) => w === 'lock_timeout' || w.startsWith('lock_timeout='))) timeout = true;
      const found = inspect(tokens, inTransaction, onTable);
      for (const [rule, name] of found) report(rule, name, line);
      const locked = tokens[0] === 'alter' && tokens[1] === 'table' ? found[0]?.[1] ?? table(tokens[2]) : null;
      if (locked && !timeout && !created.has(locked) && !(rows.get(locked) >= 0 && rows.get(locked) < settings.smallRows)) {
        findings.push({ file: file.path, line, rule: 'no-lock-timeout', table: locked, rows: rows.get(locked) >= 0 ? rows.get(locked) : null, level: 'warning',
          why: 'waiting for the lock makes every later query on the table queue behind it', fix: "start with SET lock_timeout = '5s'" });
      }
    }
  }
  const blocking = findings.filter((f) => f.level === 'blocking').length;
  const warnings = findings.length - blocking;
  const verdict = blocking ? (approved ? 'approved' : 'blocked') : warnings ? 'warn' : 'clean';
  const description = verdict === 'approved' ? `Approved by a database reviewer despite ${blocking} blocking finding(s).`
    : blocking ? `${blocking} blocking and ${warnings} other finding(s). A database reviewer must approve.`
      : warnings ? `${warnings} warning(s), nothing blocking.` : `${files.length} migration(s), no risky statements found.`;
  const size = (f) => (f.table === null ? '' : ` on \`${f.table}\` (${f.rows === null ? 'size unknown' : `about ${f.rows} rows`})`);
  const comment = findings.length
    ? `**Migration check:** ${description}\n${findings.map((f) => `- ${f.level === 'blocking' ? '**Blocking**' : 'Warning'} \`${f.file}\` line ${f.line}, ${f.rule}${size(f)}: ${f.why}. Instead: ${f.fix}.`).join('\n')}` : '';
  return { repo: pr.repo, number: pr.number, sha: pr.sha, verdict, state: verdict === 'blocked' ? 'failure' : 'success', description, findings, blocking, warnings, comment };
};
