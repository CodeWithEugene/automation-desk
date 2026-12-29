# M-PESA paybill payments matched to invoices

Checks each paybill payment against M-PESA's own transaction list, matches it to open QuickBooks invoices even when the account number is mistyped, books the sure ones and asks an accountant about the rest.

![Flow of M-PESA paybill payments matched to invoices: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** m-pesa, daraja, quickbooks, reconciliation, kenya

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/mpesa-payment-reconciliation/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin mpesa-payment-reconciliation` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Customers pay a paybill from their phones and type the account number by hand. They swap digits, enter their own phone number, or write a shop name. They pay part of an invoice, or several at once. The callback that reports a payment hides most of the phone number, sometimes never arrives, and can be sent by anyone who learns the address. Staff then compare an M-PESA statement with the open invoices line by line, while customers who paid still get reminders.

**Who it helps:** Kenyan businesses that invoice and collect by paybill, Wholesalers and distributors, Schools, landlords and service firms, Bookkeepers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Statement lines are compared with invoices by hand | Payments with a clear match are booked within minutes, and the customer gets a receipt with the balance |
| A mistyped account number means a phone call | One wrong digit is accepted when phone and amount both agree. Otherwise a person sees the likely invoice |
| A missed callback is found at month end | Every run asks M-PESA for the payments since the last known one and picks up what was missed |
| A forged callback could release goods | Nothing is booked unless M-PESA lists the same receipt and amount |

## How it works

**Trigger.** M-PESA calls the confirmation address for each payment. The payment is stored and acknowledged at once. One minute later it is checked against M-PESA's list, together with everything else still open.

1. **Receive the confirmation** (trigger). Checks the shape and the paybill number, stores the payment, then acknowledges it. A repeat is acknowledged and ignored.
2. **Ask M-PESA for its list** (fetch). Pulls all payments since the last known one, up to 47 hours back. This proves the callback and finds missed ones.
3. **Read the ledger** (fetch). Open invoices, customer phone numbers, and payments already booked.
4. **Match the payment** (logic). Tries the invoice number, then one wrong digit, then the phone number, then the amount. Each step down needs more support to count as sure.
5. **Book sure matches** (action). Creates the QuickBooks payment against one or more invoices. Any extra stays as customer credit.
6. **Ask about likely matches** (human). The accountant sees payer, account text, reason and plan. A no, or no answer in a day, parks the money in suspense.
7. **Send the receipt** (action). Tells the customer what was applied and what is still due.
8. **Report exceptions** (action). Lists payments nobody can place, callbacks M-PESA does not know, and amounts that differ.
9. **Save the outcome** (store). Every payment ends as settled, booked, suspense, suspect or mismatch, with the reason.

### Decision rules

- A payment counts only when M-PESA lists the same receipt number and amount. If it is still missing after 120 minutes it is suspect.
- Sure: the typed text or its last group of digits is exactly one open invoice. Spaces, dashes, case and leading zeros are ignored.
- Sure: the number is one digit off (wrong, missing, extra or swapped), and both the payer's phone and the exact amount fit. Invoice numbers run in sequence, so one digit off alone proves nothing.
- Sure: the phone belongs to one customer, and the amount equals one of their invoices or all of them together.
- Likely, so a person decides: one digit off with only phone or amount, a known phone with another amount, or an amount that fits exactly one invoice.
- Everything else goes to suspense. It is never guessed.
- Part payments leave the rest due. Overpayments become credit on the customer's account and are reported.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `payments` | array of {transId, amount, reference, payer, paidAt, receivedAt} | Stored callbacks | yes | Those not settled yet |
| `known` | array of receipt numbers | Postgres | yes | All payments seen in the last 47 hours |
| `pulled` | array of {transId, amount, reference, phone, payer, paidAt} | Daraja Pull Transactions | yes |  |
| `invoices` | array of {id, number, customerId, customerName, balance, dueDate, email} | QuickBooks Online | yes | Open invoices only |
| `customers` | array of {id, name, phones, email} | QuickBooks Online | yes |  |
| `booked` | array of receipt numbers | QuickBooks payments of the last 7 days | yes | Receipts that a clerk entered by hand |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `post` | array | QuickBooks and Gmail | Sure matches, with the payment request and the customer's receipt text |
| `suggest` | array | Slack approval | Likely matches with the reason and the plan |
| `close` | array | Postgres | Suspense, suspect, wrong amount, or already booked |
| `alertText` | text | Slack |  |
| `waiting` | number | Next run | Payments M-PESA does not list yet |

### Example

A swapped digit, two missed callbacks and a forged one.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-12T07:21:00.000Z",
  "settings": {
    "currency": "KES",
    "unverifiedAfterMinutes": 120,
    "pageSize": 100,
    "depositAccountId": "35"
  },
  "payments": [
    {
      "transId": "SCC1ZZ90QP",
      "amount": 50000,
      "reference": "1042",
      "payer": "A B",
      "paidAt": "20260312080000",
      "receivedAt": "2026-03-12T05:00:00Z"
    },
    {
      "transId": "SCC7QX41BM",
      "amount": 15000,
      "reference": "inv 1024",
      "payer": "JUMA OTIENO",
      "paidAt": "20260312101955",
      "receivedAt": "2026-03-12T07:20:00Z"
    }
  ],
  "known": [
    "SCC1ZZ90QP",
    "SCC2AA11BB",
    "SCC7QX41BM"
  ],
  "pulled": [
    {
      "transId": "SCC2AA11BB",
      "amount": 3000,
      "reference": "1031",
      "phone": "711000009",
      "payer": "MERCY N",
      "paidAt": "20260312085500"
    },
    {
      "transId": "SCC6PW30AK",
      "amount": 8000,
      "reference": "MAMA OIL",
      "phone": "733000002",
      "payer": "",
      "paidAt": "20260312094012"
    },
    {
      "transId": "SCC6RT55LD",
      "amount": 1200,
      "reference": "school",
      "phone": "744000003",
      "payer": "PETER K",
      "paidAt": "20260312095230"
    },
    {
      "transId": "SCC7QX41BM",
      "amount": 15000,
      "reference": "inv 1024",
      "phone": "722000001",
      "payer": "JUMA OTIENO",
      "paidAt": "20260312101955"
    }
  ],
  "invoices": [
    {
      "id": "201",
      "number": "INV-1039",
      "customerId": "59",
... 46 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "decisions": [
    {
      "transId": "SCC1ZZ90QP",
      "outcome": "suspect",
      "recovered": false,
      "why": "M-PESA does not list it after 141 minutes. Do not release goods against it",
      "lines": [],
      "credit": 0,
      "email": "",
      "receipt": "",
      "payment": null,
      "text": "SCC1ZZ90QP: KES 50000 from A B, account \"1042\". M-PESA does not list it after 141 minutes. Do not release goods against it.",
      "row": {
        "trans_id": "SCC1ZZ90QP",
        "amount": 50000,
        "reference": "1042",
        "payer": "A B",
        "paid_at": "20260312080000",
        "status": "suspect",
        "note": "M-PESA does not list it after 141 minutes. Do not release goods against it",
        "qbo_id": ""
      }
    },
    {
      "transId": "SCC6PW30AK",
      "outcome": "suggest",
      "recovered": true,
      "why": "The phone belongs to Wanjiku Stores, but no invoice number or exact amount fits. Oldest invoice first",
      "lines": [
        {
          "invoiceId": "201",
          "number": "INV-1039",
          "amount": 6000,
          "stillDue": 0
        },
        {
          "invoiceId": "206",
          "number": "INV-1044",
          "amount": 2000,
          "stillDue": 2500
        }
      ],
      "credit": 0,
      "email": "wanjiku@example.com",
      "receipt": "We received KES 8000 by M-PESA on 2026-03-12, receipt SCC6PW30AK.\nInvoice INV-1039: 6000 applied, 0 still due.\nInvoice INV-1044: 2000 applied, 2500 still due.",
      "payment": {
        "TotalAmt": 8000,
        "TxnDate": "2026-03-12",
        "PaymentRefNum": "SCC6PW30AK",
... 285 more lines in cases.json
```

</details>

## Set it up

1. Create the table: CREATE TABLE mpesa_payments (trans_id text PRIMARY KEY, amount numeric NOT NULL, reference text, payer text, paid_at text NOT NULL, received_at timestamptz NOT NULL, status text NOT NULL, note text, qbo_id text).
2. In the Daraja portal, go live with C2B and Pull Transactions. Register the webhook address as ConfirmationURL. Register the paybill once for pulling.
3. Safaricom refuses addresses that contain words such as mpesa, safaricom or query. The path here avoids them.
4. Connect the Daraja consumer key and secret as Basic Auth, and QuickBooks Online as OAuth2 with the accounting scope.
5. Put the paybill, the QuickBooks company address, the ID of your M-PESA bank account and the Slack channel in Settings. In Python and Rust, MATCH_RULES holds the rules as JSON.
6. Print "Account number: your invoice number" on every invoice. It is the cheapest improvement you can make.
7. Check the Pull Transactions query in the sandbox. This flow sends POST, but a public copy of Safaricom's page also says GET. Safaricom does not publish the page size there, so if more payments can arrive in 48 hours than one answer returns, set pageSize to that number and check the portal when warned.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Payment confirmation | webhook | yes |
| Settings | set | no |
| Check the call | code | no |
| Well formed? | if | no |
| Refuse the call | respondToWebhook | no |
| Store payment | postgres | yes |
| Acknowledge | respondToWebhook | no |
| First time seen? | if | no |
| Give M-PESA a minute | wait | no |
| Load recent payments | postgres | yes |
| Plan the pull | code | no |
| Get M-PESA token | httpRequest | yes |
| Pull transactions | httpRequest | yes |
| Read open invoices | httpRequest | yes |
| Read customers | httpRequest | yes |
| Read booked payments | httpRequest | yes |
| Wait for all sources | merge | no |
| Build input | code | no |
| Match payments | code (logic.js) | no |
| Any sure matches? | if | no |
| Any suggestions? | if | no |
| Any to close? | if | no |
| Any alerts? | if | no |
| Mark as asked | postgres | yes |
| Reduce to one message | code | no |
| Ask accountant | slack | yes |
| Approved? | if | no |
| Park the money | postgres | yes |
| Confirm parking | slack | yes |
| Payments to book | code | no |
| Book payment | httpRequest | yes |
| Save booking | postgres | yes |
| Customer has email? | if | no |
| Email receipt | gmail | yes |
| Save closed payments | postgres | yes |
| Alert receivables | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `MPESA_CONSUMER_KEY`, `MPESA_CONSUMER_SECRET`, `QBO_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `MATCH_RULES`, `MPESA_SHORTCODE`, `QBO_COMPANY_URL`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/finance-accounting/mpesa-payment-reconciliation/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin mpesa-payment-reconciliation -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/mpesa-payment-reconciliation` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the confirmation | Webhooks | Webhooks by Zapier |
| Ask M-PESA for its list | HTTP | Webhooks by Zapier |
| Read the ledger | QuickBooks | QuickBooks Online |
| Match the payment | HTTP to serve.py | Webhooks to serve.py |
| Book sure matches | QuickBooks | QuickBooks Online |
| Ask about likely matches | Slack | Slack |
| Send the receipt | Gmail | Gmail |
| Report exceptions | Slack | Slack |
| Save the outcome | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A callback never arrives | The next callback pulls everything since the last known payment. After a quiet period this can take until the next customer pays |
| M-PESA lists the payment late | It stays open and is checked again with the next callback |
| Pull Transactions is down or not registered | The run fails after the payment is stored. Nothing is booked until a later run can verify it |
| The run stops between booking and saving | The next run finds the receipt number in QuickBooks and only marks it |
| Two customers share a phone number | The phone is then ignored as evidence |
| More than one page of payments | Only the first page is read. At 100 rows or more an alert asks you to check the portal |

**Running it twice.** The receipt number is unique in the payments table. It is also the QuickBooks request ID, so a repeated booking returns the first result, and it is compared with payments entered by hand. A repeated event stops at once. If the first run failed, the payment stays open and the next payment's run picks it up.

**Security and privacy.** The confirmation address cannot be authenticated, so a callback is treated as a hint and M-PESA's list as proof. Phone numbers are read from M-PESA for matching and are not stored. Payer names are stored, so set a retention period that fits the Data Protection Act.

**Limits.** Reversals after booking are not detected. Two payments for one invoice within the same minute can run side by side, so limit the workflow to one execution at a time. In Python and Rust an open question has no time limit. A rerun with --approve or --reject handles every payment that was asked about, using the balances at that moment. One currency only. Only the first page of Pull Transactions is read (OffSetValue 0).

## Measure it

- Share of payments booked without a person
- Minutes from payment to booking
- Money in suspense at month end
- Payments recovered after a missed callback

## Sources

- [Safaricom Daraja: C2B Register URL (public mirror)](https://github.com/JacksCodeVault/mpesa-daraja-mcp/blob/main/daraja_docs_v3/docs/CustomerToBusinessRegisterURL.md). Callback fields, the masked phone number, the reply Safaricom expects and its rules for addresses. The official portal needs a login.
- [Safaricom Daraja: Pull Transactions (public mirror)](https://github.com/JacksCodeVault/mpesa-daraja-mcp/blob/main/daraja_docs_v3/docs/PullTransaction.md). Lists payments of the last 48 hours, including those whose callback failed. The page is unclear about GET or POST. This automation uses POST, as open-source clients do.
- [PayBill Kenya: M-PESA C2B integration guide](https://paybillke.com/guides/mpesa-c2b-integration-2026). Retries, duplicate bookings, and why the typed account number is untrusted.
- [Shunli Solutions: M-PESA reconciliation in Kenya](https://shunli-website.pages.dev/insights/mpesa-reconciliation-kenya/). How businesses do it today, and the usual causes of a mismatch.
- [QuickBooks PHP SDK: Payment](https://raw.githubusercontent.com/intuit/QuickBooks-V3-PHP-SDK/master/src/Data/IPPPayment.php). Intuit's own definition of the payment fields used here.
- [Apideck: QuickBooks gotchas](https://developers.apideck.com/apis/accounting/quickbooks/gotchas). How the request ID prevents a second booking, and how long it is kept.
