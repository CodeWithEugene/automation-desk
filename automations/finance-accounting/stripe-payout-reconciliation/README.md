# Stripe payout reconciliation to QuickBooks

Opens every Stripe payout into its payments, refunds, disputes and fees, proves that they add up, finds the payout on the bank statement, checks the sales ledger and books one journal per payout.

![Flow of Stripe payout reconciliation to QuickBooks: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** stripe, quickbooks, reconciliation, payments, bookkeeping

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/stripe-payout-reconciliation/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin stripe-payout-reconciliation` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Stripe pays out one net amount. Behind it are many sales, minus fees, refunds and disputes. If the bank amount is booked as sales, revenue and fees are both too low, and nobody sees a payment that never reached the books. Doing it by hand means downloading a report for each payout and adding it up in a spreadsheet. Payouts can also fail days after they were marked as paid, when the journal is already booked.

**Who it helps:** Bookkeepers of online shops, Finance teams of subscription companies, Accountants with clients on Stripe.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A report is downloaded and summed for each payout | The entries of each payout are read from Stripe and must add up to the payout to the cent |
| Net deposits are booked as sales | Sales, fees, refunds and disputes go to their own accounts through a clearing account |
| Missing sales are found at year end | Each payment is looked up in the sales ledger before the payout is booked |
| A payout that fails after booking goes unnoticed | Three weeks of payouts are checked again every morning, and a late failure names the journal to reverse |

## How it works

**Trigger.** Every morning at 07:00. Stripe has an event for a finished reconciliation, but the n8n Stripe trigger does not offer it, and a daily check also finds payouts that never finish.

1. **List payouts** (trigger). Reads three weeks of payouts and what earlier runs decided about them.
2. **Open each payout** (fetch). Reads every balance transaction of a payout, 100 per page.
3. **Read ledger and bank** (fetch). Loads the recorded sales for these payments and the unused bank lines.
4. **Reconcile** (logic). Adds up by category, matches the bank line, compares each payment and builds the journal.
5. **Route payouts** (decision). Each payout is booked, asked about, handed over or left for tomorrow.
6. **Book the journal** (action). Looks for the document number in QuickBooks first and creates the journal only when it is missing.
7. **Ask the accountant** (human). Shows payouts whose payments differ from the sales ledger. Approved payouts are booked by the next run.
8. **Hand over** (action). Failed, manual, unbalanced or missing payouts go to Slack and one Jira issue.
9. **Remember** (store). Saves the state of each payout, its bank line and its journal.

### Decision rules

- The net amounts of all entries must equal the payout exactly. One cent of difference stops it.
- The bank line must have the same amount and currency, dated from 1 day before to 5 days after the arrival date. A line with the trace number wins, then one that names Stripe. Any other line needs a person.
- A payment that is missing from the sales ledger or has another amount there needs approval.
- Only sales, refunds, disputes and fees are booked. Reserves, transfers and other categories go to a person.
- Manual and instant payouts go to a person because Stripe does not link payments to them.
- A payout still being prepared after 3 days, or missing at the bank after 5 days, is reported. Before that it waits.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `payouts` | array of {id, amount, currency, status, arrivalDate, reconciliation, failureCode, traceId, record, lines} | Stripe payouts and balance transactions | yes | Amounts in the smallest unit, such as cents. record is what earlier runs decided |
| `bankLines` | array of {id, date, amount, currency, description} | Postgres table bank_lines | yes | Only lines no other payout has used |
| `ledger` | array of {chargeId, amount} | Postgres table sales_ledger | yes | What your shop or billing system recorded |
| `homeCurrency` | text | Settings | yes |  |
| `settings` | {bankWindowDays, waitDays, accounts} | Settings | yes | QuickBooks account IDs |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `post` | array of {payoutId, bankLineId, journal} | QuickBooks journal entries |  |
| `ask` | array of {payoutId, detail} | Slack approval |  |
| `stop` | array of {payoutId, detail} | Slack and Jira |  |
| `wait` | array of payout IDs | Checked again tomorrow |  |
| `known` | array of payout IDs | Already reported and unchanged |  |

### Example

one clean payout, one with ledger gaps, one failed after booking, one manual, one on its way.

<details><summary>Input</summary>

```json
{
  "now": "2026-11-30T07:00:00.000Z",
  "today": "2026-11-30",
  "homeCurrency": "usd",
  "payouts": [
    {
      "id": "po_1SampleSampleSamplePay03",
      "amount": 50000,
      "currency": "usd",
      "status": "failed",
      "arrivalDate": "2026-11-20",
      "reconciliation": "completed",
      "failureCode": "account_closed",
      "traceId": null,
      "record": {
        "state": "posted",
        "detail": null,
        "journalId": "902"
      },
      "lines": []
    },
    {
      "id": "po_1SampleSampleSamplePay01",
      "amount": 180495,
      "currency": "usd",
      "status": "paid",
      "arrivalDate": "2026-11-26",
      "reconciliation": "completed",
      "failureCode": null,
      "traceId": "TRC0099881",
      "record": null,
      "lines": [
        {
          "category": "charge",
          "amount": 125000,
          "fee": 3655,
          "net": 121345,
          "currency": "usd",
          "source": "ch_a1"
        },
        {
          "category": "charge",
          "amount": 80000,
          "fee": 2350,
          "net": 77650,
          "currency": "usd",
          "source": "py_a2"
        },
        {
          "category": "refund",
          "amount": -5000,
          "fee": 0,
          "net": -5000,
          "currency": "usd",
          "source": "re_a3"
        },
        {
          "category": "dispute",
          "amount": -10000,
          "fee": 1500,
          "net": -11500,
          "currency": "usd",
          "source": "dp_a4"
        },
        {
          "category": "fee",
          "amount": -2000,
          "fee": 0,
          "net": -2000,
          "currency": "usd",
... 119 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "post": [
    {
      "payoutId": "po_1SampleSampleSamplePay01",
      "bankLineId": "bl-501",
      "journal": {
        "DocNumber": "ST-SampleSamplePay01",
        "TxnDate": "2026-11-27",
        "PrivateNote": "Stripe payout po_1SampleSampleSamplePay01, bank line bl-501",
        "Line": [
          {
            "Description": "Payout received",
            "Amount": 1804.95,
            "DetailType": "JournalEntryLineDetail",
            "JournalEntryLineDetail": {
              "PostingType": "Debit",
              "AccountRef": {
                "value": "35"
              }
            }
          },
          {
            "Description": "Stripe fees",
            "Amount": 95.05,
            "DetailType": "JournalEntryLineDetail",
            "JournalEntryLineDetail": {
              "PostingType": "Debit",
              "AccountRef": {
                "value": "93"
              }
            }
          },
          {
            "Description": "Refunds",
            "Amount": 50,
            "DetailType": "JournalEntryLineDetail",
            "JournalEntryLineDetail": {
              "PostingType": "Debit",
              "AccountRef": {
                "value": "94"
              }
            }
          },
          {
            "Description": "Disputes",
            "Amount": 100,
            "DetailType": "JournalEntryLineDetail",
            "JournalEntryLineDetail": {
              "PostingType": "Debit",
              "AccountRef": {
... 43 more lines in cases.json
```

</details>

## Set it up

1. Create the tables: payout_checks (payout_id text primary key, state text, detail text, bank_line_id text, journal_id text, updated_at timestamptz), payout_runs (id bigserial primary key, ran_at timestamptz, posted int, asked int, stopped int, waiting int), bank_lines (id text primary key, booked_on date, amount numeric, currency text, description text), sales_ledger (charge_id text primary key, amount_minor bigint).
2. Fill bank_lines from your bank feed and sales_ledger from your shop or billing system before 07:00. charge_id is the Stripe ch_ or py_ ID.
3. In QuickBooks create a Stripe clearing account and accounts for fees, refunds and disputes. Put their IDs in Settings.
4. Connect Stripe, Postgres, QuickBooks, Slack and Jira. Set the company ID and channel in Settings.
5. Turn off any other Stripe sync into QuickBooks. Otherwise every payout is booked twice.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| List recent payouts | httpRequest | yes |
| Read earlier results | postgres | yes |
| Wait for both lists | merge | no |
| Choose payouts | code | no |
| Anything open? | if | no |
| Log quiet day | postgres | yes |
| One item per payout | splitOut | no |
| Fetch payout contents | httpRequest | yes |
| Join the pages | code | no |
| Read sales ledger | postgres | yes |
| Read bank lines | postgres | yes |
| Wait for ledger and bank | merge | no |
| Build input | code | no |
| Reconcile payouts | code (logic.js) | no |
| Log this run | postgres | yes |
| Ready to book? | if | no |
| Books disagree? | if | no |
| Needs a person? | if | no |
| One item per journal | splitOut | no |
| Look for the journal | httpRequest | yes |
| Compare with QuickBooks | code | no |
| Already booked? | if | no |
| Create journal | httpRequest | yes |
| Wait for all journals | merge | no |
| Pair payouts and journals | code | no |
| Remember booked payouts | postgres | yes |
| Tell finance | slack | yes |
| Record questions | postgres | yes |
| One question for all | code | no |
| Ask the accountant | slack | yes |
| Save the answer | postgres | yes |
| Record findings | postgres | yes |
| Warn finance | slack | yes |
| Open payout issue | jira | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `QUICKBOOKS_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `STRIPE_API_KEY` in the environment.
Optional settings: `ACCOUNTS`, `BANK_WINDOW_DAYS`, `HOME_CURRENCY`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LOOKBACK_DAYS`, `QUICKBOOKS_COMPANY_ID`, `SLACK_CHANNEL`, `WAIT_DAYS`.

```bash
python3 automations/finance-accounting/stripe-payout-reconciliation/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin stripe-payout-reconciliation -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/stripe-payout-reconciliation` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| List payouts | Stripe and PostgreSQL | Webhooks to Stripe and PostgreSQL |
| Open each payout | HTTP to Stripe | Webhooks to Stripe |
| Read ledger and bank | PostgreSQL | PostgreSQL |
| Reconcile | HTTP to serve.py | Webhooks to serve.py |
| Route payouts | Router | Paths |
| Book the journal | QuickBooks | QuickBooks Online |
| Ask the accountant | Slack | Slack |
| Hand over | Slack, Jira | Slack, Jira |
| Remember | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Stripe or QuickBooks is down | Reads are tried three times. Then the run fails and the next one picks up the same payouts |
| The run crashes after booking | The next run finds the journal by its document number and only saves the result |
| The payout fails after it was booked | A person gets the journal number to reverse. The flow does not reverse it |
| Two payouts have the same amount | A bank line is used once. The trace number decides when the bank shows it |
| Nobody answers the question | It counts as no, and the payout is not booked. Set its state to approved in payout_checks to book it later |

**Running it twice.** payout_checks holds one row per payout. The journal number is made from the payout ID, and QuickBooks is searched for it before anything is created. A question or finding is repeated only when its text changes.

**Security and privacy.** Use a restricted Stripe key that can only read payouts and balance transactions. No card data or customer names are read. The flow can create journals in QuickBooks but never changes or deletes one.

**Limits.** Works with automatic payouts in your home currency and up to 100 payouts in three weeks. It assumes your sales are already booked against the Stripe clearing account. Tax on Stripe fees is not split out. Settlement across currencies and Connect accounts needs a person.

## Measure it

- Payouts booked without a person
- Days from arrival to booking
- Payments missing from the sales ledger
- Balance left on the clearing account

## Sources

- [Stripe: Payout reconciliation](https://docs.stripe.com/payouts/reconciliation). How to list the transactions of an automatic payout, and when the list is complete.
- [Stripe: Payout object](https://docs.stripe.com/api/payouts/object). Status, late failures, reconciliation status and trace ID.
- [Stripe: Reporting categories](https://docs.stripe.com/reports/reporting-categories). The categories used to split a payout.
- [QuickBooks community: Stripe payouts reconciliation](https://quickbooks.intuit.com/learn-support/en-us/banking/stripe-payouts-reconciliation/01/836529). How bookkeepers handle this today, and why booking the net deposit hides fees and refunds.
- [Apideck: Payment reconciliation](https://www.apideck.com/blog/payment-reconciliation). Clearing accounts and common causes of differences.
