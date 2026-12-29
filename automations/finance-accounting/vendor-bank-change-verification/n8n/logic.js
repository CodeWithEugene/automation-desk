'use strict';

const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const plain = (s) => s.toUpperCase().replace(/[^A-Z0-9]/g, '');
const daysBetween = (from, to) => Math.floor((Date.parse(to.slice(0, 10)) - Date.parse(from.slice(0, 10))) / 86400000);
const phoneKey = (s) => s.replace(/[^0-9]/g, '').slice(-9);
const COMPANY_WORDS = ['LTD', 'LIMITED', 'LLC', 'INC', 'PLC', 'COMPANY', 'THE', 'AND', 'GMBH'];

// ISO 13616: move the first four characters to the end, letters become 10 to 35, and the number modulo 97 must be 1.
function ibanValid(iban) {
  if (!/^[A-Z]{2}[0-9]{2}[A-Z0-9]{11,30}$/.test(iban)) return false;
  return [...(iban.slice(4) + iban.slice(0, 4))].flatMap((c) => [...String(parseInt(c, 36))]).reduce((rest, d) => (rest * 10 + Number(d)) % 97, 0) === 1;
}

function editDistance(a, b) {
  let row = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    const next = [i];
    for (let j = 1; j <= b.length; j++) next[j] = Math.min(row[j] + 1, next[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    row = next;
  }
  return row[b.length];
}

// The part a company registers: "mail.kilima.co.ke" gives "kilima.co.ke".
function registered(address) {
  const labels = address.toLowerCase().split('@').at(-1).split('.');
  const two = labels.length > 2 && labels.at(-1).length === 2 && ['co', 'or', 'com', 'ac', 'go', 'ne', 'org', 'net', 'gov'].includes(labels.at(-2));
  return labels.slice(two ? -3 : -2).join('.');
}

function lookalike(domain, onFile) {
  const [a, b] = [domain.split('.')[0], onFile.split('.')[0]];
  return a === b || (b.length >= 5 && (a.includes(b) || editDistance(a, b) <= 2));
}

function judgeEmail({ email, reading, emailsOnFile, account, contact, now, s }, red, amber) {
  if (!email) return void amber.push('No request email was found in the last 30 days. Ask who supplied the new details');
  const domain = registered(email.address);
  const domains = emailsOnFile.map(registered).filter((d) => !s.freeMailDomains.includes(d));
  const known = domains.includes(domain) || emailsOnFile.some((e) => e.toLowerCase() === email.address.toLowerCase());
  if (known) {
    if (email.dmarc === 'fail') red.push(`The email claims to come from ${domain} but failed its DMARC check`);
    else if (email.dmarc !== 'pass') amber.push(`The email from ${domain} could not be authenticated`);
  } else {
    const twin = domains.find((d) => lookalike(domain, d));
    if (twin) red.push(`The sender domain ${domain} imitates ${twin}`);
    else amber.push(`The sender ${email.address} is not on file for this supplier`);
    const age = email.domainCreated ? daysBetween(email.domainCreated, now) : null;
    if (age !== null && age < s.youngDomainDays) red.push(`The sender domain was registered ${age} days ago`);
  }
  if (email.replyTo && registered(email.replyTo) !== domain) amber.push(`Replies go to another domain, ${registered(email.replyTo)}`);
  if (!reading || reading.error) return void amber.push('The request email could not be read automatically. Read it yourself before you call');
  if (!reading.asksForChange) amber.push('The latest email about this supplier does not ask for a bank change');
  if (reading.discouragesCall) red.push('The email asks you not to call or to keep it quiet');
  if (reading.pressure) amber.push('The email presses for a quick payment');
  const named = reading.accountNumbers.map(plain).filter(Boolean);
  if (named.length && !named.some((n) => [plain(account.number), plain(account.iban)].includes(n))) amber.push('The email names a different account from the one that was entered');
  if (reading.phones.some((p) => phoneKey(p) !== phoneKey(contact?.phone ?? ''))) amber.push('The email offers its own phone number. Do not use it');
}

module.exports = function run({ now, settings: s, account, supplier, contact, others, reusedBy, employees, paid, open, email, reading }) {
  const [red, amber, fix] = [[], [], []];
  const [number, iban] = [plain(account.number), plain(account.iban)];
  if (!number && !iban) fix.push('There is no account number and no IBAN');
  if (iban && !ibanValid(iban)) fix.push('The IBAN fails its checksum, so at least one character is wrong');

  for (const party of reusedBy) red.push(`The same account is on file for ${party}`);
  for (const id of employees) red.push(`The same account is on file for employee ${id}`);
  for (const p of paid) red.push(`${round(p.amount)} was already paid to this account on ${p.date} (${p.name})`);

  const words = supplier.displayName.toUpperCase().split(/[^A-Z0-9]+/).filter((w) => w.length >= 3 && !COMPANY_WORDS.includes(w));
  const holder = account.holder.toUpperCase().split(/[^A-Z0-9]+/);
  if (words.filter((w) => holder.includes(w)).length * 2 < words.length) amber.push(`The account holder "${account.holder}" does not look like ${supplier.displayName}`);
  const countries = others.map((o) => plain(o.iban).slice(0, 2)).filter(Boolean);
  if (iban && countries.length && !countries.includes(iban.slice(0, 2))) amber.push(`The account moves from ${countries[0]} to ${iban.slice(0, 2)}`);

  const age = contact ? daysBetween(contact.modified, now) : null;
  const phoneTrusted = Boolean(contact?.phone) && age >= s.contactSettledDays;
  if (contact?.phone && !phoneTrusted) amber.push(`The contact record was changed ${age} days ago, so its phone number is not safe to use`);
  judgeEmail({ email, reading, emailsOnFile: supplier.emails, account, contact, now, s }, red, amber);

  const level = red.length ? 'stop' : fix.length ? 'fix' : amber.length ? 'caution' : 'routine';
  const exposure = round(open.reduce((t, i) => t + i.amount, 0));
  const dueSoon = round(open.filter((i) => daysBetween(now, i.due) <= s.dueSoonDays).reduce((t, i) => t + i.amount, 0));
  const ending = (number || iban).slice(-4);
  const what = `${supplier.displayName}: ${account.bank}, account ending ${ending}, held by ${account.holder}. ${others.length ? 'It replaces or joins an earlier account.' : 'It is the first account on file.'} Entered by ${account.enteredBy}.`;
  const money = `Payments to this supplier are on hold. ${exposure} is open, of which ${dueSoon} is due within ${s.dueSoonDays} days.`;
  const list = (items) => items.map((x) => `- ${x}`);
  const call = phoneTrusted ? `Call ${contact.phone} (${contact.name}). This number was on file before the change.` : 'There is no safe phone number on file. Take one from the signed contract, never from the email.';

  return {
    level, red, amber, fix, phoneTrusted, exposure, dueSoon, ending,
    recall: paid.length > 0,
    liftHold: !supplier.heldBefore,
    callChannel: level === 'caution' ? s.controllerChannel : s.payablesChannel,
    approveChannel: level === 'caution' ? s.cfoChannel : s.controllerChannel,
    callText: [`Bank change to verify. ${what}`, money, ...(amber.length ? ['Points to clear up:', ...list(amber)] : ['No warning signs. The call is still required.']), call, 'Let them name the payee, the bank and the last four digits before you do. Did an authorised person confirm the change? If you cannot reach anyone, leave this open and call again. After 48 hours the change is refused.'].join('\n'),
    approvalText: [`The supplier confirmed by phone. ${what}`, ...(amber.length ? ['Known before the call:', ...list(amber)] : []), 'You must not be the person who made the call or entered the account. Approve the account and release payments?'].join('\n'),
    securityText: [`Possible payment diversion. ${what}`, ...list([...red, ...amber, ...fix]), money, 'The new account is switched off. Do not answer the email and do not call a number from it.'].join('\n'),
    deniedText: [`A bank change was not confirmed. The supplier denied it, or nobody finished the call in 48 hours. ${what}`, ...list(amber), money, 'Ask the caller which it was. If the supplier denied it, treat the request as attempted fraud. Check which mailbox was used and whether the old account is still the default.'].join('\n'),
    fixText: [`The new bank account could not be checked. ${what}`, ...list(fix), 'It is switched off. Check it with the supplier, correct it, and clear Disabled when you save. That starts the check again.'].join('\n'),
    recallText: [`Money may have gone to a fraudster. ${what}`, ...paid.map((p) => `- ${p.name}: ${round(p.amount)} on ${p.date}`), 'Call our bank now on its official number. Report the payment, ask for a recall and note the case number. Then report it to the police.'].join('\n'),
    supplierText: `Dear ${supplier.displayName},\n\nWe have changed the bank account we pay you to. The new account ends in ${ending}.\n\nIf you did not ask for this, call us at once on the number in our contract. Please do not send bank details in a reply.`,
  };
};
