'use strict';

const dayOf = (d) => Date.parse(`${d.slice(0, 10)}T00:00:00Z`) / 864e5;
const tidy = (s) => s.replace(/[\u200b\ufeff]/g, '').split(/\s+/).filter(Boolean).join(' ');
const safe = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const count = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;
const fix = (to, rule) => ({ to, rule });
const ask = (issue) => ({ issue });

const findCountry = (value, countries) => countries.find((c) => c.names.includes(tidy(value).toLowerCase()));

// Writes a number as + and digits when the country is certain. Anything else goes to a person.
function phone(value, home, countries) {
  const text = tidy(value);
  if (/(ext\.?|x|#) ?[0-9]+$/i.test(text)) return ask('has an extension');
  if (/[a-z]/i.test(text)) return ask('contains letters');
  const fits = (c, rest) => rest.length >= c.min && rest.length <= c.max;
  let digits = text.replace(/[^0-9]/g, '');
  if (text.startsWith('+') || digits.startsWith('00')) {
    digits = (text.startsWith('+') ? text.replace('(0)', '').replace(/[^0-9]/g, '') : digits.slice(2));
    const matches = countries.filter((c) => digits.startsWith(c.dial));
    if (!matches.length) return ask('has an unknown country code');
    return matches.some((c) => fits(c, digits.slice(c.dial.length))) ? fix(`+${digits}`, 'international format') : ask('has the wrong number of digits');
  }
  if (!home) return ask('has no country code, and the country is not known');
  const local = home.trunk && digits.startsWith(home.trunk) ? digits.slice(home.trunk.length) : digits;
  if (fits(home, local)) return fix(`+${home.dial}${local}`, `country code of ${home.name}`);
  if (digits.startsWith(home.dial) && fits(home, digits.slice(home.dial.length))) return fix(`+${digits}`, 'international format');
  return ask(`has the wrong number of digits for ${home.name}`);
}

function domain(value, rules) {
  const host = tidy(value).toLowerCase().replace(/^https?:\/\//, '').split(/[/?#]/)[0].replace(/^www\./, '').replace(/\.$/, '');
  if (!/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(host)) return ask('is not a web domain');
  return rules.freeDomains.includes(host) ? ask('is a free mail domain') : fix(host, 'domain only');
}

function email(value, rules) {
  const text = tidy(value);
  if (!/^[^\s@]+@[^\s@.]+(\.[^\s@.]+)+$/.test(text)) return ask('is not a valid address');
  const typo = rules.domainTypos[text.split('@')[1].toLowerCase()];
  return typo ? ask(`looks like a typing mistake for ${typo}`) : fix(text, 'extra spaces');
}

function check(field, value, record, { countries, rules }) {
  if (field === 'phone') return phone(value, findCountry(record.values.country, countries), countries);
  if (field === 'domain') return domain(value, rules);
  if (field === 'email') return email(value, rules);
  if (field === 'country') { const c = findCountry(value, countries); return c ? fix(c.name, 'one spelling for each country') : ask('is not in the country table'); }
  const text = tidy(value);
  const capitals = field !== 'name' && text.length > 3 && text === text.toUpperCase() && text !== text.toLowerCase();
  return capitals && text === value ? ask('is written in capitals') : fix(text, 'extra spaces');
}

module.exports = function run(input) {
  const { now, records, owners, earlier, known, rules } = input;
  const today = dayOf(now);
  const names = new Map(owners.map((o) => [o.id, o.name]));
  const [fixes, issues, conflicts] = [[], [], []];
  const filled = {};
  const same = (a, b) => a.kind === b.kind && a.id === b.id && a.field === b.field;
  const link = (r) => {
    const v = r.values;
    const label = tidy(r.kind === 'companies' ? v.name : `${v.firstname} ${v.lastname}`) || tidy(v.email ?? v.domain) || 'no name';
    return `<https://app.hubspot.com/contacts/${rules.portalId}/record/${r.kind === 'companies' ? '0-2' : '0-1'}/${r.id}|${safe(label)}>`;
  };

  for (const r of records) {
    for (const [field, value] of Object.entries(r.values)) {
      const base = { kind: r.kind, id: r.id, field };
      const report = (issue) => issues.push({ ...base, issue, ownerId: names.has(r.ownerId) ? r.ownerId : null, line: `• ${link(r)}: ${field}${tidy(value) ? ` "${safe(tidy(value))}"` : ''} ${issue}.` });
      if (!tidy(value)) {
        if (rules.required[r.stage]?.[r.kind]?.includes(field)) report(`is missing for this ${r.stage}`);
        continue;
      }
      filled[`${r.kind} ${field}`] = (filled[`${r.kind} ${field}`] ?? 0) + 1;
      const result = check(field, value, r, input);
      if (result.issue) { report(result.issue); continue; }
      if (result.to === value) continue;
      const before = earlier.find((e) => same(e, base));
      if (before && before.from === value && before.to === result.to && today - dayOf(before.on) <= rules.conflictDays) {
        const issue = 'was changed back';
        if (!known.some((k) => same(k, base) && k.issue === issue)) conflicts.push({ ...base, issue, line: `• ${link(r)}: ${field} went from "${safe(result.to)}" back to "${safe(value)}".` });
        issues.push({ ...base, issue, conflict: true });
      } else fixes.push({ ...base, from: value, to: result.to, rule: result.rule });
    }
  }

  // Two companies in this batch that end up with one domain are probably duplicates.
  const domains = new Map();
  for (const r of records.filter((x) => x.kind === 'companies')) {
    const cleaned = r.values.domain ? domain(r.values.domain, rules) : {};
    if (!cleaned.to) continue;
    const twin = domains.get(cleaned.to);
    if (twin) issues.push({ kind: r.kind, id: r.id, field: 'domain', issue: `is the same as in company ${twin}`, ownerId: names.has(r.ownerId) ? r.ownerId : null, line: `• ${link(r)}: domain "${cleaned.to}" is the same as in company ${twin}.` });
    else domains.set(cleaned.to, r.id);
  }

  const isKnown = (i) => known.some((k) => same(k, i) && k.issue === i.issue);
  const fresh = issues.filter((i) => !isKnown(i));
  const key = (i) => ({ kind: i.kind, id: i.id, field: i.field, issue: i.issue });
  const people = fresh.filter((i) => !i.conflict);
  const groups = [...new Set(people.map((i) => i.ownerId))].sort((a, b) => (a === null) - (b === null) || (a < b ? -1 : 1));
  const messages = groups.map((id) => {
    const lines = people.filter((i) => i.ownerId === id).map((i) => i.line);
    const more = lines.length - rules.maxPerOwner;
    return { ownerId: id, text: [`*${id === null ? 'No active owner' : safe(names.get(id))}*: ${count(lines.length, 'field')} to check in HubSpot`, ...lines.slice(0, rules.maxPerOwner), ...(more > 0 ? [`and ${more} more`] : [])].join('\n') };
  });

  // A sudden wave of changes points to a bad import or a bad rule, so a person looks first.
  const perField = {};
  for (const f of fixes) (perField[`${f.kind} ${f.field}`] ??= []).push(f);
  const waves = Object.keys(perField).filter((k) => filled[k] >= rules.minForShare && (perField[k].length / filled[k]) * 100 > rules.maxSharePct);
  const hold = fixes.length > rules.maxFixes || waves.length ? [
    `*${count(fixes.length, 'automatic change')} on hold.* ${waves.length ? `Unusually many records would change in: ${waves.join(', ')}.` : `The limit is ${rules.maxFixes} a night.`}`,
    ...Object.entries(perField).map(([k, list]) => `• ${k}: ${list.length} of ${filled[k]}, for example ${list.slice(0, 3).map((f) => `"${safe(f.from)}" to "${safe(f.to)}"`).join('; ')}`), '', 'Write them?'].join('\n') : null;
  return {
    fixes, conflicts, newIssues: fresh.map(key), messages, hold,
    solved: known.filter((k) => records.some((r) => r.kind === k.kind && r.id === k.id) && !issues.some((i) => same(i, k) && i.issue === k.issue)),
  };
};
