# Overdue invoice reminders that check the ledger first

Reads overdue Xero invoices every weekday, sends each customer one message for everything they owe, and hands disputes, unallocated credit, key accounts and final notices to people.

![Flow of Overdue invoice reminders that check the ledger first: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** accounts-receivable, xero, collections, dunning

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/overdue-invoice-dunning/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin overdue-invoice-dunning` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Most reminder flows look at one thing, the due date. So a customer with six late invoices gets six emails, a customer who already paid gets a threat, and a customer who agreed a date last week is asked again today. The reasons not to write sit in other places. A credit note was never allocated. An invoice is in dispute. A key account is in renewal talks. Staff who know this stop trusting the reminders and turn them off, and the debts get older.

**Who it helps:** Accounts receivable teams, Finance managers in small and mid-sized firms, Bookkeepers who collect for clients.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone checks each late invoice for credits and disputes before writing | Credit notes, overpayments, prepayments, disputes and promised dates are checked for every account on every run |
| Six late invoices produce six emails | One message lists every open invoice with one total |
| The tone depends on who writes and when they remember | Four steps at 3, 14, 30 and 45 days. No customer meets a step before the one that comes before it |
| Final notices go out although the customer paid that morning | A controller approves them and the balances are read again before sending |

## How it works

**Trigger.** Weekdays at 08:30, after overnight bank feeds have been matched.

1. **Every weekday** (trigger). Runs once in the morning.
2. **Read the ledger** (fetch). Overdue sales invoices, and every credit note, overpayment and prepayment with credit left on it.
3. **Read rules and history** (store). Holds, key accounts, cheque payers, open disputes and the log of earlier contacts.
4. **Judge each account** (logic). Groups invoices by customer and currency, sets aside disputed and promised ones, then picks the step.
5. **Route by next step** (decision). Email the customer, call them, ask the account owner, or fix the ledger first.
6. **Send reminder** (action). Emails the statement with a link to pay, and notes it in the invoice history in Xero.
7. **Ask the controller** (human). Shows all final notices in one message with amounts and claimable charges.
8. **Read balances again** (decision). Drops any account whose balance changed while the question was open.
9. **Log contact** (store). Records who was contacted, at which step and why. The next run reads it.

### Decision rules

- An account is one customer in one currency. The oldest invoice that can be chased sets the step.
- Set aside an invoice that is in the Disputes tab, or whose Expected Payment Date is after the due date and passed no more than 2 days ago.
- Steps start 3, 14, 30 and 45 days after the due date: reminder, second reminder, call, final notice. Cheque payers get 5 more days.
- A step is never skipped. The highest step possible is one above the last step sent since the oldest invoice fell due.
- A broken promise moves the account up one step.
- At least 7 days pass between two contacts, whatever the step. A refused final notice counts as a contact.
- Unallocated credit of 10% or more of the debt goes to receivables, not to the customer. Smaller credit is mentioned in the email.
- From the second step on, key accounts go to their account owner.
- A final notice in sterling states the statutory claim: 8 points over base rate for each day late, plus 40, 70 or 100 pounds for each invoice by size.
- The days and percentages are starting points. The interest rule and the fixed sums come from UK law.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `invoices` | array of {id, number, contactId, contact, currency, due, amountDue, expected} | Xero Invoices | yes | Sales invoices past their due date with money still owed. expected is Xero's Expected Payment Date |
| `credits` | array of {contactId, currency, amount} | Xero CreditNotes, Overpayments and Prepayments | yes | Credit that nobody has allocated |
| `contacts` | array of {id, email} | Xero Contacts | yes |  |
| `rules` | array of {contactId, segment, ownerEmail, payMethod, hold, holdUntil} | Customers tab | yes | Only customers that need special treatment |
| `disputes` | array of {number, reason, openedOn} | Disputes tab | yes |  |
| `log` | array of {contactId, currency, stage, status, sentOn} | Contact log tab | yes | What earlier runs did |
| `settings` | object | Settings | yes | Step days, spacing, limits and the Bank of England base rate |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `actions` | array | Gmail, Slack and Xero history | One per account. Route is email, call, owner or ledger |
| `finals` | array | Slack approval | Final notices with the late-payment charges that UK law would allow |
| `waiting` | array | Slack summary | Accounts left alone and the reason |
| `staleDisputes` | array | Slack summary | Disputes open for more than 14 days |
| `approvalText and summary` | text | Slack |  |

### Example

recorded run.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T08:30:00.000Z",
  "today": "2026-03-10",
  "invoices": [
    {
      "id": "9e7f0951-61aa-4b0c-8f3d-000000000951",
      "number": "INV-0951",
      "contactId": "5b1c0de6-3f2a-4c7e-9d10-0000000000a6",
      "contact": "Sundial Events",
      "currency": "GBP",
      "due": "2026-01-20",
      "amountDue": 12400,
      "expected": null
    },
    {
      "id": "9e7f0977-61aa-4b0c-8f3d-000000000977",
      "number": "INV-0977",
      "contactId": "5b1c0de6-3f2a-4c7e-9d10-0000000000a6",
      "contact": "Sundial Events",
      "currency": "GBP",
      "due": "2026-02-01",
      "amountDue": 640,
      "expected": null
    },
    {
      "id": "9e7f0990-61aa-4b0c-8f3d-000000000990",
      "number": "INV-0990",
      "contactId": "5b1c0de3-3f2a-4c7e-9d10-0000000000a3",
      "contact": "Oakline Joinery",
      "currency": "GBP",
      "due": "2026-02-05",
      "amountDue": 2300,
      "expected": null
    },
    {
      "id": "9e7f1005-61aa-4b0c-8f3d-000000001005",
      "number": "INV-1005",
      "contactId": "5b1c0de4-3f2a-4c7e-9d10-0000000000a4",
      "contact": "Northgate Clinic",
      "currency": "GBP",
      "due": "2026-02-18",
      "amountDue": 8600,
      "expected": null
    },
    {
      "id": "9e7f1018-61aa-4b0c-8f3d-000000001018",
      "number": "INV-1018",
      "contactId": "5b1c0de2-3f2a-4c7e-9d10-0000000000a2",
      "contact": "Brightwell Print",
      "currency": "GBP",
      "due": "2026-02-20",
      "amountDue": 1250.5,
      "expected": null
    },
    {
      "id": "9e7f1011-61aa-4b0c-8f3d-000000001011",
      "number": "INV-1011",
      "contactId": "5b1c0de5-3f2a-4c7e-9d10-0000000000a5",
      "contact": "Tidewater Foods",
      "currency": "GBP",
      "due": "2026-02-24",
      "amountDue": 900,
      "expected": null
    },
    {
      "id": "9e7f1022-61aa-4b0c-8f3d-000000001022",
      "number": "INV-1022",
      "contactId": "5b1c0de7-3f2a-4c7e-9d10-0000000000a7",
      "contact": "Marlow Studio",
      "currency": "GBP",
... 166 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "actions": [
    {
      "contactId": "5b1c0de3-3f2a-4c7e-9d10-0000000000a3",
      "name": "Oakline Joinery",
      "email": "accounts@oakline-joinery.example.com",
      "ownerEmail": "",
      "currency": "GBP",
      "overdue": 2300,
      "days": 33,
      "invoiceId": "9e7f0990-61aa-4b0c-8f3d-000000000990",
      "invoiceIds": [
        "9e7f0990-61aa-4b0c-8f3d-000000000990"
      ],
      "route": "call",
      "stage": 3,
      "status": "sent",
      "reason": "Two reminders had no effect. Call the customer and agree a date.",
      "subject": "",
      "text": "Oakline Joinery owes GBP 2,300.00, oldest 33 days late. Two reminders had no effect. Call the customer and agree a date.\n- INV-0990, due 2026-02-05, 33 days late: GBP 2,300.00"
    },
    {
      "contactId": "5b1c0de4-3f2a-4c7e-9d10-0000000000a4",
      "name": "Northgate Clinic",
      "email": "accounts@northgate-clinic.example.com",
      "ownerEmail": "amina.yusuf@example.com",
      "currency": "GBP",
      "overdue": 8600,
      "days": 20,
      "invoiceId": "9e7f1005-61aa-4b0c-8f3d-000000001005",
      "invoiceIds": [
        "9e7f1005-61aa-4b0c-8f3d-000000001005"
      ],
      "route": "owner",
      "stage": 2,
      "status": "sent",
      "reason": "This is a key account, so nothing was sent to the customer. Please speak to them (step 2 of 4).",
      "subject": "Key account Northgate Clinic owes GBP 8,600.00",
      "text": "Northgate Clinic owes GBP 8,600.00, oldest 20 days late. This is a key account, so nothing was sent to the customer. Please speak to them (step 2 of 4).\n- INV-1005, due 2026-02-18, 20 days late: GBP 8,600.00"
    },
    {
      "contactId": "5b1c0de2-3f2a-4c7e-9d10-0000000000a2",
      "name": "Brightwell Print",
      "email": "accounts@brightwell-print.example.com",
      "ownerEmail": "",
      "currency": "GBP",
      "overdue": 1550.5,
      "days": 18,
      "invoiceId": "9e7f1018-61aa-4b0c-8f3d-000000001018",
      "invoiceIds": [
... 92 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with three tabs. Customers: contactId, name, segment, ownerEmail, payMethod, hold, holdUntil. Disputes: number, reason, openedOn. Contact log: contactId, name, currency, stage, status, route, overdue, sentOn, reason. Format all dates as plain text, YYYY-MM-DD.
2. Add a row in Customers for each key account (segment: key), cheque payer (payMethod: cheque) and customer on hold.
3. Connect Xero, Google Sheets, Slack and Gmail. Put the Xero tenant ID, sheet ID and channel in Settings.
4. Set baseRatePct to the current Bank of England base rate, and update it when the rate changes.
5. When a customer promises a date, enter it as the Expected Payment Date on the invoice in Xero.
6. Run it for a week with Gmail replaced by drafts and compare its choices with your own.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Read overdue invoices | httpRequest | yes |
| Read credit notes | httpRequest | yes |
| Read overpayments | httpRequest | yes |
| Read prepayments | httpRequest | yes |
| Read customer rules | googleSheets | yes |
| Read disputes | googleSheets | yes |
| Read contact log | googleSheets | yes |
| Wait for the ledger | merge | no |
| Group what is owed | code | no |
| Anything overdue? | if | no |
| Read customer emails | httpRequest | yes |
| Build input | code | no |
| Judge each account | code (logic.js) | no |
| Post run summary | slack | yes |
| One item per account | splitOut | no |
| Route by next step | switch | no |
| Get payment link | httpRequest | yes |
| Send reminder | gmail | yes |
| Note reminder in Xero | httpRequest | yes |
| Post call task | slack | yes |
| Email account owner | gmail | yes |
| Post ledger task | slack | yes |
| Log contact | googleSheets | yes |
| Any final notices? | if | no |
| Ask the controller | slack | yes |
| Approved? | if | no |
| Read balances again | httpRequest | yes |
| Drop changed accounts | code | no |
| One item per final notice | splitOut | no |
| Send final notice | gmail | yes |
| Note final notice in Xero | httpRequest | yes |
| Log final notice | googleSheets | yes |
| Any balance changed? | if | no |
| Report stopped notices | slack | yes |
| Refused notices | code | no |
| Log refusal | googleSheets | yes |
| Hand back to receivables | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `XERO_ACCESS_TOKEN` in the environment.
Optional settings: `BASE_RATE_PCT`, `CHEQUE_GRACE_DAYS`, `CREDIT_BLOCK_PCT`, `DISPUTE_DAYS`, `INTEREST_CURRENCY`, `MIN_AMOUNT`, `MIN_DAYS_BETWEEN`, `PROMISE_GRACE_DAYS`, `SHEET_ID`, `SLACK_CHANNEL`, `STAGE_DAYS`, `XERO_TENANT_ID`.

```bash
python3 automations/finance-accounting/overdue-invoice-dunning/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin overdue-invoice-dunning -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/overdue-invoice-dunning` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every weekday | Scheduler | Schedule by Zapier |
| Read the ledger | Xero | Xero |
| Read rules and history | Google Sheets | Google Sheets |
| Judge each account | HTTP to serve.py | Webhooks to serve.py |
| Route by next step | Router | Paths |
| Send reminder | Gmail, Xero | Gmail, Webhooks by Zapier |
| Ask the controller | Slack | Slack |
| Read balances again | Xero and Filter | Xero and Filter |
| Log contact | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A payment reached the bank but is not in Xero yet | The first reminder asks the customer to ignore it if payment is on its way. Match the bank feed before 08:30 |
| The controller does not answer | After 20 hours it counts as no. The refusal is logged and the question returns after 7 days |
| 1000 or more overdue invoices | The run stops. A cut-off list would give customers a wrong total |
| A reminder bounces | This flow does not see bounces. They arrive in the mailbox that sent it. Correct the address in Xero |
| Xero fails after the email went out | The log row is missing and that customer gets the same reminder on the next run |

**Running it twice.** The contact log is read first and written last. A second run on the same day finds today's contacts and leaves those accounts alone.

**Security and privacy.** The Xero connection needs read access to contacts and transactions, and write access for history notes. It cannot move money. Customer names and balances are posted to one Slack channel, so keep that channel private.

**Limits.** The statutory figures apply to debts between businesses under UK law, and not where the contract sets its own interest rate. Consumers need other wording and other rules. The flow writes in English, does not read replies, and does not add interest to any invoice.

## Measure it

- Days sales outstanding
- Share of accounts paid after each step
- Final notices stopped because the balance changed
- Age of open disputes

## Sources

- [Ordway: mistakes with dunning emails](https://ordwaylabs.com/blog/mistakes-with-dunning-emails.md). One sequence per account, about five extra days for cheques, and no reminders during disputes or after a promise.
- [GOV.UK: charging interest on late commercial payments](https://www.gov.uk/late-commercial-payments-interest-debt-recovery/charging-interest-commercial-debt). Statutory rate and the daily calculation.
- [GOV.UK: claiming debt recovery costs](https://www.gov.uk/late-commercial-payments-interest-debt-recovery/claim-debt-recovery-costs). Fixed sums of 40, 70 and 100 pounds by size of debt.
- [Xero Accounting API, OpenAPI description](https://raw.githubusercontent.com/XeroAPI/Xero-OpenAPI/master/xero_accounting.yaml). Filters, field names, OnlineInvoice and history records.
