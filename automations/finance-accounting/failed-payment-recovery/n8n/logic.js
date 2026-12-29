'use strict';

// Decline codes from the Stripe documentation, grouped by who can solve the problem.
const RISK = ['fraudulent', 'merchant_blacklist'];
const SECRET = ['lost_card', 'stolen_card', 'pickup_card', 'restricted_card', 'lost_or_stolen_card'];
const CONFIRM = ['authentication_required', 'authentication_not_handled'];
const CARD = ['expired_card', 'incorrect_number', 'invalid_number', 'incorrect_cvc', 'invalid_cvc', 'invalid_expiry_month', 'invalid_expiry_year', 'incorrect_zip', 'incorrect_address'];
const TECHNICAL = ['processing_error', 'issuer_not_available', 'reenter_transaction', 'approve_with_id', 'try_again_later'];
const FUNDS = ['insufficient_funds', 'card_velocity_exceeded', 'withdrawal_count_limit_exceeded'];
// After these, Stripe retries only when there is a new payment method.
const HARD = ['incorrect_number', 'lost_card', 'pickup_card', 'stolen_card', 'revocation_of_authorization', 'revocation_of_all_authorizations', 'authentication_required', 'highest_risk_level', 'transaction_not_allowed'];
const NO_CENTS = ['BIF', 'CLP', 'DJF', 'GNF', 'JPY', 'KMF', 'KRW', 'MGA', 'PYG', 'RWF', 'VND', 'VUV', 'XAF', 'XOF', 'XPF'];
const THOUSANDTHS = ['BHD', 'JOD', 'KWD', 'OMR', 'TND'];

function money(minor, currency) {
  const places = NO_CENTS.includes(currency) ? 0 : THOUSANDTHS.includes(currency) ? 3 : 2;
  return `${currency} ${(minor / 10 ** places).toFixed(places)}`;
}

function causeOf(failure) {
  if (!failure) return 'missing';
  const groups = { risk: RISK, secret: SECRET, confirm: CONFIRM, card: CARD, technical: TECHNICAL, funds: FUNDS };
  const cause = Object.keys(groups).find((g) => groups[g].includes(failure.code)) ?? 'bank';
  return cause === 'bank' && failure.advice === 'confirm_card_data' ? 'card' : cause;
}

const REASON = {
  missing: 'There is no working payment method on file.',
  confirm: 'Your bank asks you to confirm this payment.',
  card: 'The card details on file need an update.',
  technical: 'There was a technical problem between the banks.',
  funds: 'Your bank did not approve the payment this time.',
  // The same words for a stolen card and for an unknown reason, so that nobody learns more than they should.
  bank: 'Your bank did not accept the payment. Please use another payment method, or ask your bank.',
};
REASON.secret = REASON.bank;
REASON.risk = REASON.bank;

module.exports = function run({ now, invoice, failure, subscription, others, account, notices, settings }) {
  const days = (iso) => (Date.parse(now) - Date.parse(iso)) / 86400000;
  const cause = causeOf(failure);
  const hard = !failure || HARD.includes(failure.code) || failure.advice === 'do_not_try_again';
  const retryOn = hard ? null : invoice.nextAttemptOn;
  const amount = money(invoice.amount, invoice.currency);
  const running = notices.some((n) => n.invoiceId === invoice.id && n.followUp && days(n.sentAt) < 2 * settings.followUpDays);
  const recent = notices.some((n) => days(n.sentAt) < settings.minDaysBetween);

  let [route, note] = [account || !invoice.email ? 'owner' : 'customer', ''];
  if (cause === 'risk') [route, note] = ['review', 'possible fraud, so nobody writes to the customer before a person has looked'];
  else if (invoice.reason === 'subscription_create') [route, note] = ['quiet', 'first payment of a new subscription, the checkout page shows the error'];
  else if (running) [route, note] = ['quiet', 'a follow-up for this invoice is already running'];
  else if (retryOn && cause === 'technical') [route, note] = ['quiet', `technical problem, Stripe tries again on ${retryOn}`];
  else if (retryOn && recent) [route, note] = ['quiet', `the customer had a message less than ${settings.minDaysBetween} days ago`];

  const othersText = others.map((o) => `${o.number} (${money(o.amount, o.currency)})`).join(', ');
  const alsoOpen = others.length ? `\n\nAlso open: ${othersText}.` : '';
  const hello = `Hello${invoice.name ? ` ${invoice.name}` : ''},`;
  const bye = `If you have paid in the meantime, you can ignore this message. If you have a question, write to ${settings.supportEmail}.`;
  const next = retryOn ? `We will try again on ${retryOn}. You can also pay now or change the payment method here:` : 'We will not try this payment method again. Please pay here:';
  const code = failure ? `${failure.code}${failure.advice ? `, advice ${failure.advice}` : ''}` : 'no payment method';
  const facts = [`${invoice.name || invoice.email || invoice.customerId}: ${amount} for invoice ${invoice.number} failed (attempt ${invoice.attempt}).`,
    `Reason: ${code}. ${retryOn ? `Stripe tries again on ${retryOn}.` : 'No automatic retry can solve this.'}`,
    ...(others.length ? [`Also open: ${othersText}.`] : []), ...(SECRET.includes(failure?.code) || cause === 'risk' ? ['Do not tell the customer the reason.'] : []), `Payment page: ${invoice.payUrl}`].join('\n');
  const toOwner = account ? `${account.owner}, please contact your customer.` : 'There is no email address for this customer. Please find a contact.';
  const followUp = ['owner', 'customer'].includes(route) && retryOn === null;
  return {
    route, cause, retryOn, followUp, note, amountText: amount,
    canEnd: followUp && subscription !== null && !subscription.ending && ['active', 'past_due', 'unpaid'].includes(subscription.status),
    subject: `Your payment of ${amount} did not go through`,
    customerText: `${hello}\n\nwe could not collect ${amount} for invoice ${invoice.number}. ${REASON[cause]}\n\n${next}\n${invoice.payUrl}${alsoOpen}\n\n${bye}`,
    reminderText: `${hello}\n\ninvoice ${invoice.number} for ${amount} is still open. We cannot collect it with the payment method on file. Please pay here:\n${invoice.payUrl}\n\n${bye}`,
    teamText: route === 'review' ? `Please check this payment for fraud.\n${facts}` : `${toOwner}\n${facts}`,
    askText: `${invoice.name || invoice.customerId} has not paid ${amount} for invoice ${invoice.number}. ${2 * settings.followUpDays} days and two messages have passed.\nEnd subscription ${subscription?.id ?? ''} when its current period ends?`,
  };
};
