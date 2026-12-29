'use strict';

const SENSITIVE = ['refund', 'compensation', 'legal', 'contract', 'cancel', 'guarantee', 'liability'];

// Order numbers, amounts, email addresses and links: the parts a translation must copy exactly.
const protectedParts = (text) => (text.match(/[A-Za-z0-9@._:\/#?=&%+-]+/g) ?? [])
  .map((w) => w.replace(/^[._:\/#?=&%+-]+|[._:\/#?=&%+-]+$/g, ''))
  .filter((w) => /[0-9@]/.test(w) || w.startsWith('http'));

module.exports = function run({ message, target, translation, check, settings }) {
  const outbound = message.direction === 'outbound';
  const marker = `[tx:${message.id}]`;
  const source = String(translation.sourceLanguage ?? '').toLowerCase().split('-')[0];
  const done = (action, reasons, extra = {}) => ({ action, reasons, direction: message.direction, language: source, target, messageId: message.id, reply: '', note: '', review: '', ...extra });
  const held = (reasons) => done('hold', reasons, {
    note: `${marker} ${outbound ? 'NOT SENT' : 'NOT TRANSLATED'}: ${reasons.join('; ')}.${translation.text ? `\n\nDraft translation:\n${translation.text}` : ''}`,
  });

  if (translation.error) return held([`translation failed: ${translation.error}`]);
  if (message.cut) return held(['the message is too long to translate in one piece']);
  if (!settings.supported.includes(target) || !settings.supported.includes(source)) return held([`language ${settings.supported.includes(source) ? target : source || 'unknown'} is not on the supported list`]);
  const same = source === target;
  if (same && !outbound) return done('none', ['already in the agent language'], { note: '' });

  const text = same ? message.text : translation.text;
  const reasons = [];
  if (!same) {
    if (!check || check.error) reasons.push('the second check did not run');
    else {
      if (check.meaningChanged) reasons.push('the second check says the meaning changed');
      reasons.push(...check.issues.slice(0, 3));
    }
    const missing = protectedParts(message.text).filter((p) => !text.includes(p));
    if (missing.length) reasons.push(`not copied exactly: ${missing.join(', ')}`);
    const ratio = text.length / message.text.length;
    // Short messages vary a lot in length between languages, so only longer ones are measured.
    if (message.text.length >= 40 && (ratio < settings.minLengthRatio || ratio > settings.maxLengthRatio)) reasons.push('the length differs too much from the original');
  }

  if (!outbound) {
    const warning = reasons.length ? `\nCHECK THE ORIGINAL: ${reasons.join('; ')}.` : '';
    return done('note', reasons, { note: `${marker} From ${source}:${warning}\n\n${text}` });
  }
  if (reasons.length) return held(reasons);
  const back = same ? message.text : check.backTranslation;
  const risky = SENSITIVE.filter((w) => message.text.toLowerCase().includes(w));
  const sent = `${marker} Sent in ${target}.${same ? '' : `\nBack-translation:\n${back}`}`;
  if (risky.length) {
    return done('approve', [`mentions ${risky.join(', ')}`], { reply: text, note: sent,
      review: `Send this reply on ticket ${message.ticketId}?\n\nYou wrote:\n${message.text}\n\nCustomer gets (${target}):\n${text}\n\nRead back:\n${back}` });
  }
  return done('send', [], { reply: text, note: sent });
};
