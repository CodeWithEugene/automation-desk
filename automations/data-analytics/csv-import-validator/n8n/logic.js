'use strict';

const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const normalise = (s) => String(s ?? '').toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '');

// Comma, semicolon or tab: whichever appears most often outside quotes in the header line.
function delimiterOf(text) {
  const counts = { ',': 0, ';': 0, '\t': 0 };
  let quoted = false;
  for (const c of text) {
    if (c === '"') quoted = !quoted;
    else if (!quoted && (c === '\n' || c === '\r')) break;
    else if (!quoted && c in counts) counts[c] += 1;
  }
  return [',', ';', '\t'].reduce((best, d) => (counts[d] > counts[best] ? d : best), ',');
}

// RFC 4180: quoted fields may hold delimiters, line breaks and doubled quotes.
function parse(text, delimiter) {
  const records = [];
  let record = [], field = '', quoted = false;
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i];
    if (quoted) {
      if (c !== '"') field += c;
      else if (text[i + 1] === '"') { field += '"'; i += 1; } else quoted = false;
    } else if (c === '"' && field === '') quoted = true;
    else if (c === delimiter) { record.push(field); field = ''; }
    else if (c === '\n' || c === '\r') {
      if (c === '\r' && text[i + 1] === '\n') i += 1;
      record.push(field); records.push(record); record = []; field = '';
    } else field += c;
  }
  if (field !== '' || record.length) { record.push(field); records.push(record); }
  return { records, unterminated: quoted };
}

function realDate(v) {
  const m = /^([0-9]{4})-([0-9]{2})-([0-9]{2})$/.exec(v);
  if (!m) return false;
  const [y, month, day] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const leap = (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0;
  return month >= 1 && month <= 12 && day >= 1 && day <= [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
}

// Returns { value } or { problem }.
function check(column, raw, delimiter) {
  const v = raw.trim();
  if (v === '') return column.required ? { problem: 'is required' } : { value: null };
  if (column.type === 'integer' || column.type === 'decimal') {
    // Semicolon files usually come from locales that write 12,5.
    const text = column.type === 'decimal' && delimiter === ';' ? v.replace(/^(-?[0-9]+),([0-9]+)$/, '$1.$2') : v;
    const shape = column.type === 'integer' ? /^-?[0-9]{1,15}$/ : /^-?[0-9]{1,12}(\.[0-9]{1,6})?$/;
    if (!shape.test(text)) return { problem: column.type === 'integer' ? 'is not a whole number' : 'is not a plain number' };
    const n = Number(text);
    if (column.min !== null && n < column.min) return { problem: `is below the minimum ${column.min}` };
    if (column.max !== null && n > column.max) return { problem: `is above the maximum ${column.max}` };
    return { value: n };
  }
  if (column.type === 'date') return realDate(v) ? { value: v } : { problem: 'is not a real date written YYYY-MM-DD' };
  if (column.type === 'phone') return /^\+?[0-9 ()-]{7,20}$/.test(v) ? { value: v } : { problem: 'is not a phone number' };
  if (column.allowed.length) {
    const hit = column.allowed.find((a) => a.toLowerCase() === v.toLowerCase());
    return hit === undefined ? { problem: `is not one of ${column.allowed.join(', ')}` } : { value: hit };
  }
  if (/^[=+\-@]/.test(v)) return { problem: 'starts like a spreadsheet formula' };
  if (column.type === 'email') return /^[^@ ]+@[^@ ]+\.[^@ ]+$/.test(v) ? { value: v.toLowerCase() } : { problem: 'is not an email address' };
  return { value: v };
}

function mapHeader(header, contract) {
  const map = [], errors = [], ignored = [], used = new Set();
  header.forEach((name, i) => {
    const key = normalise(name);
    const column = contract.find((c) => [c.column, ...c.aliases].some((a) => normalise(a) === key));
    if (!column) { if (key) ignored.push(name.trim()); return; }
    if (used.has(column.column)) errors.push(`two headers map to ${column.column}`);
    used.add(column.column);
    map.push({ i, column });
  });
  for (const c of contract) if ((c.required || c.unique) && !used.has(c.column)) errors.push(`required column ${c.column} is missing`);
  return { map, errors, ignored };
}

function median(values) {
  const s = [...values].sort((a, b) => a - b);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
}

module.exports = function run({ file, text, contract, existingKeys, previousRows, settings }) {
  const clean = text.replace(/^\uFEFF/, '');
  const fileErrors = [];
  const delimiter = delimiterOf(clean);
  if (clean.includes('\uFFFD')) fileErrors.push('the file is not valid UTF-8');
  const { records, unterminated } = parse(clean, delimiter);
  if (unterminated) fileErrors.push('a quoted field is never closed');
  if (!contract.length) fileErrors.push(`there is no contract for dataset ${file.dataset}`);
  const header = records[0] ?? [];
  const { map, errors, ignored } = mapHeader(header, contract);
  if (contract.length) fileErrors.push(...errors);
  const body = records.slice(1).map((fields, i) => ({ fields, line: i + 2 })).filter((r) => r.fields.some((f) => f.trim() !== ''));
  if (!body.length) fileErrors.push('the file has no data rows');
  if (body.length > settings.maxRows) fileErrors.push(`the file has ${body.length} rows, the limit is ${settings.maxRows}`);

  const rejected = [], parsed = [];
  if (!fileErrors.length) {
    const keys = contract.filter((c) => c.unique).map((c) => c.column);
    for (const { fields, line } of body) {
      if (fields.length !== header.length) { rejected.push({ line, column: '', value: '', problem: `has ${fields.length} fields, the header has ${header.length}` }); continue; }
      const data = {}, problems = [];
      for (const { i, column } of map) {
        const result = check(column, fields[i], delimiter);
        if (result.problem) problems.push({ line, column: column.column, value: fields[i].slice(0, 80), problem: result.problem });
        else data[column.column] = result.value;
      }
      if (problems.length) rejected.push(...problems);
      else parsed.push({ line, data, key: keys.length ? keys.map((k) => String(data[k]).toLowerCase()).join('|') : `${file.id}:${line}` });
    }
  }

  // Exact copies keep the first one. Copies that disagree are all held back: nobody can know which is right.
  const groups = new Map();
  for (const row of parsed) groups.set(row.key, [...(groups.get(row.key) ?? []), row]);
  const known = new Set(existingKeys.map((k) => k.toLowerCase()));
  const rows = [];
  for (const [key, copies] of groups) {
    const signature = (r) => map.map(({ column }) => JSON.stringify(r.data[column.column])).join(',');
    const same = copies.every((r) => signature(r) === signature(copies[0]));
    copies.forEach((r, i) => {
      const problem = known.has(key) ? 'is already in the table' : !same ? 'repeats a key with different values' : i > 0 ? `repeats line ${copies[0].line}` : null;
      if (problem) rejected.push({ line: r.line, column: 'key', value: key.slice(0, 80), problem });
      else rows.push({ key, data: r.data });
    });
  }
  rejected.sort((a, b) => a.line - b.line);

  const totalRows = body.length;
  const badRows = fileErrors.length ? totalRows : new Set(rejected.map((r) => r.line)).size;
  const badPct = totalRows ? round((badRows / totalRows) * 100) : 0;
  const reasons = [...fileErrors];
  let status = 'clean';
  if (fileErrors.length) status = 'reject';
  else if (!rows.length) { status = 'reject'; reasons.push('no row passed the checks'); }
  else if (badPct > settings.rejectBadPct) { status = 'reject'; reasons.push(`${badPct}% of rows failed, above ${settings.rejectBadPct}%`); }
  else {
    if (badPct > settings.maxBadPct) reasons.push(`${badPct}% of rows failed, above ${settings.maxBadPct}%`);
    if (previousRows.length >= 3) {
      const usual = median(previousRows);
      if (totalRows < usual * (1 - settings.sizeDropPct / 100)) reasons.push(`${totalRows} rows against a usual ${usual}: the export may be cut off`);
    }
    status = reasons.length ? 'approve' : badRows ? 'partial' : 'clean';
  }
  const accepted = status === 'reject' ? [] : rows;
  const counts = `${totalRows} row(s), ${accepted.length} ready to load, ${badRows} held back`;
  const lines = rejected.slice(0, 20).map((r) => `Line ${r.line}${r.column ? ` ${r.column}` : ''}: ${r.problem}${r.value ? ` (${r.value})` : ''}`);
  if (rejected.length > 20) lines.push(`and ${rejected.length - 20} more, listed in the Rejected sheet`);
  return {
    status,
    route: status === 'reject' ? 'reject' : status === 'approve' ? 'approve' : 'load',
    totalRows, badRows, badPct, reasons, rows: accepted,
    rejected: rejected.map((r) => ({ fileId: file.id, fileName: file.name, ...r })),
    ignoredColumns: ignored,
    message: `${file.name} (${file.dataset}): ${counts}.`,
    report: [...reasons.map((r) => `- ${r}`), ...lines].join('\n'),
  };
};
