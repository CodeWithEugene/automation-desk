# Failed payment recovery for Stripe subscriptions

Finds out why a subscription payment failed, writes to the customer only when that helps, follows the invoice until it is settled, and lets a person decide before a subscription ends.

![Flow of Failed payment recovery for Stripe subscriptions: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** stripe, dunning, subscriptions, churn, payments

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/failed-payment-recovery/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin failed-payment-recovery` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A failed card payment is not one problem. A technical fault between banks is solved by the next retry. An expired card never is, however often you try. A customer whose bank wants a confirmation needs a link today, not a third reminder. Most setups send the same email for all of them. Some even tell a customer that the card was reported stolen, which Stripe asks you not to do. And when the retries end, the subscription is cancelled by a setting that nobody has looked at since it was made.

**Who it helps:** Subscription businesses, Billing and support teams, Account managers with larger customers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| One email text for every kind of failure | The decline code decides who acts, what the text says, and whether an email is needed at all |
| Customers get mail about failures that solve themselves | Technical failures stay quiet while a retry is planned, and nobody gets two messages within 3 days |
| Waiting for retries that cannot succeed | Failures that need a new card get a follow-up with two messages in 8 days |
| Important customers are cancelled by a timer | Their owner is told first and a person decides about the subscription |

## How it works

**Trigger.** Stripe sends invoice.payment_failed. The event is read back from Stripe before anything happens, and each event is handled once.

1. **Stripe event** (trigger). Checks the shape of the event and answers at once.
2. **Read event from Stripe** (fetch). Proves that the event is real. A claim in Postgres keeps out second copies.
3. **Look at the present state** (fetch). Reads the invoice, its last payment, subscriptions, open invoices, the owner and earlier messages.
4. **Classify failure** (logic). Turns decline and advice codes into a cause, a route and the right words.
5. **Who acts** (decision). The risk team, the account owner, the customer or nobody.
6. **Email customer** (action). Sends the reason in safe words and the payment page of Stripe.
7. **Follow up** (logic). Waits, reads the invoice again, reminds once and waits again.
8. **Ask to end subscription** (human). Only if nothing was paid. The invoice is read once more after the answer.
9. **End subscription at period close** (action). Sets cancel_at_period_end. It can be undone until then.
10. **Record the result** (store). Saves recovered, closed without payment, open debt or subscription ending.

### Decision rules

- Codes for possible fraud go to the risk team, and the customer hears nothing yet.
- Lost, stolen and restricted cards get the same neutral words as an unknown reason. The team message says not to disclose it.
- After a hard decline, or the advice do_not_try_again, Stripe retries only with a new payment method. The message then promises no retry.
- A technical failure is quiet while a retry is planned.
- With a retry planned, a customer gets at most one message in 3 days, over all invoices.
- The first payment of a new subscription is quiet, because the customer still sees the checkout page.
- Customers in the Accounts tab, and customers without an email address, go to a person instead of an automatic email.
- Without a useful retry there are two messages, 4 days apart, and another 4 days before anybody asks about the subscription. That stays inside the two weeks that Stripe suggests for retries.
- A subscription that is already ending, or is no longer active, is not touched.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `invoice` | {id, number, customerId, email, name, currency, amount, attempt, nextAttemptOn, payUrl, reason} | Stripe invoice | yes | amount is what is still open, in the smallest currency unit |
| `failure` | {code, advice} or null | Stripe PaymentIntent | yes | Decline code and advice code. null when there was no payment method |
| `subscription` | {id, status, ending} or null | Stripe subscriptions | yes |  |
| `others` | array of {number, amount, currency} | Stripe invoices | yes | Other open invoices of the customer |
| `account` | {owner} or null | Accounts tab | yes | Customers that a person looks after |
| `notices` | array of {invoiceId, followUp, sentAt} | Postgres | yes | Messages of the last 30 days |
| `settings` | {minDaysBetween, followUpDays, supportEmail} | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `route` | review, owner, customer or quiet | Routing |  |
| `cause` | missing, risk, secret, confirm, card, technical, funds or bank | Postgres |  |
| `retryOn` | date or null | Messages | Only when a retry can succeed |
| `followUp, canEnd` | boolean | Routing |  |
| `customerText, reminderText, teamText and askText` | text | Gmail and Slack |  |

### Example

recorded run.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T09:30:00.000Z",
  "eventId": "evt_1001",
  "invoice": {
    "id": "in_501",
    "number": "NW-0042",
    "customerId": "cus_77",
    "email": "mira.lang@example.com",
    "name": "Mira Lang",
    "currency": "EUR",
    "amount": 4900,
    "attempt": 1,
    "nextAttemptOn": "2026-03-13",
    "payUrl": "https://invoice.stripe.com/i/acct_example/in_501",
    "reason": "subscription_cycle"
  },
  "failure": {
    "code": "expired_card",
    "advice": "do_not_try_again"
  },
  "subscription": {
    "id": "sub_9",
    "status": "past_due",
    "ending": false
  },
  "others": [
    {
      "number": "NW-0031",
      "amount": 1250,
      "currency": "EUR"
    }
  ],
  "account": null,
  "notices": [
    {
      "invoiceId": "in_480",
      "followUp": false,
      "sentAt": "2026-02-20T10:00:00Z"
    }
  ],
  "settings": {
    "minDaysBetween": 3,
    "followUpDays": 4,
    "supportEmail": "billing@example.com"
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "route": "customer",
  "cause": "card",
  "retryOn": null,
  "followUp": true,
  "note": "",
  "amountText": "EUR 49.00",
  "canEnd": true,
  "subject": "Your payment of EUR 49.00 did not go through",
  "customerText": "Hello Mira Lang,\n\nwe could not collect EUR 49.00 for invoice NW-0042. The card details on file need an update.\n\nWe will not try this payment method again. Please pay here:\nhttps://invoice.stripe.com/i/acct_example/in_501\n\nAlso open: NW-0031 (EUR 12.50).\n\nIf you have paid in the meantime, you can ignore this message. If you have a question, write to billing@example.com.",
  "reminderText": "Hello Mira Lang,\n\ninvoice NW-0042 for EUR 49.00 is still open. We cannot collect it with the payment method on file. Please pay here:\nhttps://invoice.stripe.com/i/acct_example/in_501\n\nIf you have paid in the meantime, you can ignore this message. If you have a question, write to billing@example.com.",
  "teamText": "There is no email address for this customer. Please find a contact.\nMira Lang: EUR 49.00 for invoice NW-0042 failed (attempt 1).\nReason: expired_card, advice do_not_try_again. No automatic retry can solve this.\nAlso open: NW-0031 (EUR 12.50).\nPayment page: https://invoice.stripe.com/i/acct_example/in_501",
  "askText": "Mira Lang has not paid EUR 49.00 for invoice NW-0042. 8 days and two messages have passed.\nEnd subscription sub_9 when its current period ends?"
}
```

</details>

## Set it up

1. Create the table: CREATE TABLE payment_failures (event_id text PRIMARY KEY, invoice_id text NOT NULL, customer_id text NOT NULL, status text NOT NULL, route text, cause text, follow_up boolean, note text, received_at timestamptz NOT NULL, closed_at timestamptz).
2. Create a Google Sheet with the tab Accounts: customerId (cus_...), owner.
3. Add a webhook endpoint in Stripe for invoice.payment_failed only.
4. In the Stripe billing settings, turn off the Stripe emails about failed payments, or customers get both. Let subscriptions stay past due after the last retry.
5. Test in a Stripe sandbox with the test cards for declined payments before you use a live key.
6. Connect Stripe, Google Sheets, Postgres, Gmail and Slack, and set the two channels and the support address.

### n8n

The workflow has 48 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Stripe event | webhook | yes |
| Settings | set | no |
| Check event id | code | no |
| Usable event? | if | no |
| Answer bad request | respondToWebhook | no |
| Answer Stripe | respondToWebhook | no |
| Read event from Stripe | httpRequest | yes |
| Genuine failure? | if | no |
| Claim event | postgres | yes |
| First delivery? | if | no |
| Read invoice | httpRequest | yes |
| Still unpaid? | if | no |
| Read last payment | httpRequest | yes |
| Read subscriptions | httpRequest | yes |
| Read open invoices | httpRequest | yes |
| Read managed accounts | googleSheets | yes |
| Read earlier notices | postgres | yes |
| Wait for facts | merge | no |
| Build input | code | no |
| Classify failure | code (logic.js) | no |
| Save decision | postgres | yes |
| Who acts | switch | no |
| Ask risk team | slack | yes |
| Tell account owner | slack | yes |
| Email customer | gmail | yes |
| Needs follow-up? | if | no |
| Give time to pay | wait | no |
| Read invoice after notice | httpRequest | yes |
| Settled after notice? | if | no |
| Customer has owner? | if | no |
| Remind owner | slack | yes |
| Email reminder | gmail | yes |
| Give more time | wait | no |
| Read invoice after reminder | httpRequest | yes |
| Settled after reminder? | if | no |
| Subscription to end? | if | no |
| Ask to end subscription | slack | yes |
| Approved? | if | no |
| Read invoice before ending | httpRequest | yes |
| Settled at the last moment? | if | no |
| End subscription at period close | httpRequest | yes |
| Report ending | slack | yes |
| Save as ending | postgres | yes |
| Hand over open debt | slack | yes |
| Save as open debt | postgres | yes |
| Is it paid | code | no |
| Save result | postgres | yes |
| Report result | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `STRIPE_API_KEY` in the environment.
Optional settings: `FOLLOW_UP_DAYS`, `MIN_DAYS_BETWEEN`, `RISK_CHANNEL`, `SHEET_ID`, `SUPPORT_EMAIL`, `TEAM_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/finance-accounting/failed-payment-recovery/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin failed-payment-recovery -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/failed-payment-recovery` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Stripe event | Custom webhook | Catch Hook |
| Read event from Stripe | HTTP, PostgreSQL | Webhooks, PostgreSQL |
| Look at the present state | Stripe, Google Sheets | Stripe, Google Sheets |
| Classify failure | HTTP to serve.py | Webhooks to serve.py |
| Who acts | Router | Paths |
| Email customer | Gmail | Gmail |
| Follow up | Sleep, HTTP | Delay, Webhooks |
| Ask to end subscription | Slack | Slack |
| End subscription at period close | Stripe | Webhooks by Zapier |
| Record the result | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The webhook was not sent by Stripe | The event cannot be found in Stripe, so the run ends |
| The customer pays while a message is waiting | The invoice is read again before every step |
| Nobody answers the question about the subscription | After 3 days it counts as no. The subscription stays and the open debt is handed to the team |
| Stripe, Postgres or Google fails after the answer to Stripe | The run stops with an error and Stripe does not send the event again. Set an error workflow in n8n and run it again from the failed step |
| Your Stripe settings cancel the subscription first | The request to end it then fails visibly. Set Stripe to leave the subscription past due after the last retry |

**Running it twice.** The Stripe event id is the key. A second copy of an event finds the claim and stops. Only one follow-up runs for an invoice at a time.

**Security and privacy.** Nothing from the webhook is used except the event id. Use a restricted Stripe key that reads events, invoices, payments and subscriptions and writes subscriptions only. The payment page link lets anyone who has it pay and see the invoice, so keep the Slack channels private. The answer 200 does not reveal whether an event exists.

**Limits.** It does not retry charges itself and does not change the retry schedule. Bank debits such as SEPA fail with other codes and get the neutral text. Texts are in English. It lists up to 100 open invoices and subscriptions for a customer. The Python and Rust versions wait by sleeping for days, so use n8n for the follow-up, or run them under a service that keeps them alive.

## Measure it

- Share of failed invoices that were recovered
- Days from failure to payment by cause
- Subscriptions ended after a person agreed

## Sources

- [Stripe: decline codes](https://docs.stripe.com/declines/codes). What each code means, and which reasons must not be told to the customer.
- [Stripe: Smart Retries](https://docs.stripe.com/billing/revenue-recovery/smart-retries). Hard declines, and 8 retries in 2 weeks as the suggested schedule.
- [Stripe: card declines](https://docs.stripe.com/declines/card). Advice codes for retries.
- [Stripe: InvoicePayment object](https://docs.stripe.com/api/invoice-payment/object). How an invoice leads to its PaymentIntent.
- [Stripe: webhooks](https://docs.stripe.com/webhooks). Fast answers, repeated events and no fixed order.
- [Stripe: cancel subscriptions](https://docs.stripe.com/billing/subscriptions/cancel). cancel_at_period_end, and how to take it back.
