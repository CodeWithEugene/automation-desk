# Duplicate supplier bill detector for Xero

Compares open and recently paid bills with a year of history before each payment run, warns inside Xero, asks before it voids a copy, and prepares the letter when money has already left twice.

![Flow of Duplicate supplier bill detector for Xero: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** accounts-payable, duplicates, xero, bills, controls

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/duplicate-invoice-detector/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin duplicate-invoice-detector` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Suppliers send the same invoice twice, as a paper copy and as a PDF, or again as a reminder. Accounting software warns only when the number and the supplier match exactly. It misses 1041 and INV-01041, a swapped digit, or a supplier who exists twice under slightly different names. The second payment is often found months later, when it is harder to get back. Simple checks for equal amounts are no answer either. They flag the rent every month until nobody reads the list.

**Who it helps:** Accounts payable teams, Bookkeepers, Finance managers who release payment runs.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| INV-01041 and 1041 count as two bills | Numbers are compared after prefixes, zeros, copy marks and look-alike letters are removed |
| A supplier with two records hides the copy | Records with the same tax number, bank account or name are treated as one supplier |
| Rent and subscriptions fill the list | Regular series and repeating bills are recognised and left out |
| A paid duplicate is found at the year end | Bills paid in the last 7 days are checked too, and the request for a credit is ready to send |

## How it works

**Trigger.** 06:00 on weekdays, before payments are prepared.

1. **Before the payment run** (trigger). Starts at 06:00 on weekdays.
2. **Read bills and suppliers** (fetch). Reads open bills, bills paid lately and all supplier records.
3. **Group supplier records** (logic). Joins records with the same tax number, bank account or name.
4. **Read paid history** (fetch). A year of paid bills for these suppliers, 40 suppliers in each request, and their credit notes.
5. **Compare bills** (logic). Compares numbers, amounts and dates and finds the strongest match for each bill.
6. **Write note in Xero** (action). Adds a warning to the history of the bill.
7. **Post review list** (action). Shows the uncertain pairs with the reasons.
8. **Ask to void** (human). One question for all unpaid copies that are certain.
9. **Void duplicate** (action). Reads the bills again, then voids approved bills and deletes drafts.
10. **Record findings** (store). Keeps each pair and its verdict, so that it is not reported again.

### Decision rules

- Certain: the same number after tidying and the same amount. Unpaid copies go to the question, paid ones to the letter.
- Likely: the same amount and a number with one slip (two neighbours swapped, or one character more). Or the same number and two swapped digits in the amount. Or the same amount within 10 days when a number is missing.
- Possible: the same amount within 10 days under another number, or the same number within 90 days with another amount.
- Numbers that differ in one digit are not a slip, because 1041 and 1042 are normal neighbours.
- Three or more bills of the same amount, at least 6 days apart, are a series. They count only when the number is the same too, and then only as possible.
- A number that appears on three or more bills is a customer number and proves nothing when the amounts differ.
- Two bills from repeating templates are never compared with each other.
- A supplier credit note for the same amount, dated on or after the first bill, lowers any match to possible.
- The paid bill counts as the original. The unpaid one is the copy, whatever their dates.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `bills` | array of {id, number, contactId, supplier, supplierEmail, group, date, total, currency, status, repeating, updated} | Xero invoices | yes | Open bills, bills paid lately and a year of paid bills. group joins double supplier records |
| `suspects` | array of ids | Xero invoices | yes | Open bills and bills that changed to paid in the last 7 days |
| `credits` | array of {group, date, total, currency} | Xero credit notes | yes |  |
| `reviewed` | array of {pair, verdict} | Findings tab | yes |  |
| `settings` | {sameDays, changeDays} | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `findings` | array of {pair, tier, action, text} | Findings tab |  |
| `voids, askText` | array, text | Slack question and Xero | Unpaid copies with the same number and amount |
| `notes` | array of {billId, text} | Bill history in Xero |  |
| `recoveries` | array of {pair, subject, text} | Email to accounts payable | Contains the letter for the supplier |
| `reviewText` | text | Slack |  |

### Example

recorded run.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T06:00:00.000Z",
  "today": "2026-03-10",
  "bills": [
    {
      "id": "b-1",
      "number": "INV-01041",
      "contactId": "c-2",
      "supplier": "Nordwind Papier",
      "supplierEmail": "",
      "group": "c-1",
      "date": "2026-03-06",
      "total": 1240.5,
      "currency": "EUR",
      "status": "AUTHORISED",
      "repeating": false,
      "updated": 1772755200000
    },
    {
      "id": "b-2",
      "number": "77120",
      "contactId": "c-4",
      "supplier": "Harbor Print LLC",
      "supplierEmail": "billing@harborprint.example.com",
      "group": "c-4",
      "date": "2026-03-05",
      "total": 310,
      "currency": "EUR",
      "status": "SUBMITTED",
      "repeating": false,
      "updated": 1772668800000
    },
    {
      "id": "b-3",
      "number": "LV-2026-03",
      "contactId": "c-3",
      "supplier": "Lakeview Offices Ltd",
      "supplierEmail": "",
      "group": "c-3",
      "date": "2026-03-01",
      "total": 2000,
      "currency": "EUR",
      "status": "AUTHORISED",
      "repeating": false,
      "updated": 1772323200000
    },
    {
      "id": "b-4",
      "number": "77210 copy",
      "contactId": "c-4",
      "supplier": "Harbor Print LLC",
      "supplierEmail": "billing@harborprint.example.com",
      "group": "c-4",
      "date": "2026-03-02",
      "total": 310,
      "currency": "EUR",
      "status": "DRAFT",
      "repeating": false,
      "updated": 1772409600000
    },
    {
      "id": "b-5",
      "number": "88-14",
      "contactId": "c-4",
      "supplier": "Harbor Print LLC",
      "supplierEmail": "billing@harborprint.example.com",
      "group": "c-4",
      "date": "2026-03-04",
      "total": 95.4,
      "currency": "EUR",
... 87 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "findings": [
    {
      "pair": "b-9|b-5",
      "tier": "certain",
      "action": "recover",
      "text": "Harbor Print LLC: bill 88-14 of 2026-03-04 for EUR 95.40 (paid) looks like 8814 of 2026-02-25 for EUR 95.40 (paid): same number, same amount, 7 day(s) apart."
    },
    {
      "pair": "b-4|b-2",
      "tier": "likely",
      "action": "review",
      "text": "Harbor Print LLC: bill 77120 of 2026-03-05 for EUR 310.00 (submitted) looks like 77210 copy of 2026-03-02 for EUR 310.00 (draft): number differs by one slip, same amount, 3 day(s) apart."
    },
    {
      "pair": "b-6|b-1",
      "tier": "certain",
      "action": "void",
      "text": "Nordwind Papier: bill INV-01041 of 2026-03-06 for EUR 1240.50 (authorised) looks like 1041 of 2026-02-20 for EUR 1240.50 (paid): same number, same amount, 14 day(s) apart, two supplier records (Nordwind Papier GmbH and Nordwind Papier)."
    }
  ],
  "voids": [
    {
      "billId": "b-1",
      "pair": "b-6|b-1",
      "supplier": "Nordwind Papier",
      "status": "AUTHORISED",
      "total": 1240.5,
      "isNew": true,
      "closeWith": "VOIDED",
      "text": "Nordwind Papier: bill INV-01041 of 2026-03-06 for EUR 1240.50 (authorised) looks like 1041 of 2026-02-20 for EUR 1240.50 (paid): same number, same amount, 14 day(s) apart, two supplier records (Nordwind Papier GmbH and Nordwind Papier)."
    }
  ],
  "notes": [
    {
      "billId": "b-2",
      "text": "Possible duplicate, please do not pay before it is checked. Harbor Print LLC: bill 77120 of 2026-03-05 for EUR 310.00 (submitted) looks like 77210 copy of 2026-03-02 for EUR 310.00 (draft): number differs by one slip, same amount, 3 day(s) apart."
    },
    {
      "billId": "b-1",
      "text": "Possible duplicate, please do not pay before it is checked. Nordwind Papier: bill INV-01041 of 2026-03-06 for EUR 1240.50 (authorised) looks like 1041 of 2026-02-20 for EUR 1240.50 (paid): same number, same amount, 14 day(s) apart, two supplier records (Nordwind Papier GmbH and Nordwind Papier)."
    }
  ],
  "recoveries": [
    {
      "pair": "b-9|b-5",
      "subject": "Paid twice: Harbor Print LLC, EUR 95.40",
      "text": "Harbor Print LLC: bill 88-14 of 2026-03-04 for EUR 95.40 (paid) looks like 8814 of 2026-02-25 for EUR 95.40 (paid): same number, same amount, 7 day(s) apart.\n\nPlease check both bills. If you agree, send this to billing@harborprint.example.com:\n\nHello,\n\nour records show that we paid 8814 of 2026-02-25 for EUR 95.40 and also 88-14 of 2026-03-04 for EUR 95.40. We believe that these are the same delivery. Please confirm the credit of EUR 95.40 and tell us if you will pay it back or set it off against the next invoice.\n\nThank you."
    }
  ],
... 26 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet. Findings: pair, verdict, on, supplier, detail. Runs: on, checked, toVoid, paidTwice, newFindings.
2. Connect Xero with access to transactions and contacts, and connect Google Sheets, Slack and Gmail.
3. Set the channel, the address of your payables team and the tenant id.
4. The first run may report many old pairs. Answer no to the question until you have gone through the list.
5. Write kept in the verdict column for pairs that are fine.

### n8n

The workflow has 34 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Before the payment run | scheduleTrigger | no |
| Settings | set | no |
| Read open bills | httpRequest | yes |
| Read bills paid lately | httpRequest | yes |
| Read suppliers | httpRequest | yes |
| Wait for bills | merge | no |
| Group supplier records | code | no |
| Any bills? | if | no |
| One item per supplier batch | splitOut | no |
| Read paid history | httpRequest | yes |
| Read supplier credits | httpRequest | yes |
| Read earlier findings | googleSheets | yes |
| Wait for history | merge | no |
| Build input | code | no |
| Compare bills | code (logic.js) | no |
| One item per note | splitOut | no |
| Write note in Xero | httpRequest | yes |
| One item per new finding | splitOut | no |
| Record finding | googleSheets | yes |
| Anything to review? | if | no |
| Post review list | slack | yes |
| One item per double payment | splitOut | no |
| Email credit request draft | gmail | yes |
| Anything to void? | if | no |
| Ask to void | slack | yes |
| Approved? | if | no |
| Read bills again | httpRequest | yes |
| Drop changed bills | code | no |
| One item per duplicate | splitOut | no |
| Void duplicate | httpRequest | yes |
| Record voided | googleSheets | yes |
| Report voided bills | slack | yes |
| Report nothing voided | slack | yes |
| Log run | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `XERO_ACCESS_TOKEN` in the environment.
Optional settings: `CHANGE_DAYS`, `HISTORY_DAYS`, `PAID_DAYS`, `PAYABLES_EMAIL`, `SAME_DAYS`, `SHEET_ID`, `SLACK_CHANNEL`, `XERO_TENANT_ID`.

```bash
python3 automations/finance-accounting/duplicate-invoice-detector/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin duplicate-invoice-detector -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/duplicate-invoice-detector` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Before the payment run | Scheduler | Schedule |
| Read bills and suppliers | Xero | Webhooks by Zapier |
| Group supplier records | HTTP to serve.py | Code by Zapier |
| Read paid history | Iterator, Xero | Looping, Webhooks |
| Compare bills | HTTP to serve.py | Webhooks to serve.py |
| Write note in Xero | Xero | Webhooks by Zapier |
| Post review list | Slack | Slack |
| Ask to void | Slack | Slack |
| Void duplicate | Xero | Webhooks by Zapier |
| Record findings | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Two real deliveries look the same | Nothing is voided without a yes. Write kept in the Findings tab and the pair does not return |
| Somebody pays the bill while the question is open | The bills are read again and changed ones are not touched |
| More than 1000 rows in one answer from Xero | The run stops with an error instead of checking only a part |
| Suppliers share a bank account through a factoring company | They are compared as one supplier. The reasons in the message show both names |
| Nobody answers | After 20 hours it counts as no. The warning stays in the bill history and the question returns |

**Running it twice.** Each pair of bills has one key. Notes, reports and letters are written once for each pair. Only the question about unpaid copies returns until somebody decides.

**Security and privacy.** Give the Xero connection access to transactions and contacts only. Bank details are compared in memory and never written to Slack, the sheet or a log. Voiding needs a yes in Slack, so keep the channel to people who may decide that. The letter goes to your own team, never straight to the supplier.

**Limits.** It compares header data, not line items or PDF files. A duplicate that is split over two bills, or posted in another currency, is not found. A note in the history does not block a payment in Xero. Voiding fails in Xero when the period is locked. History goes back one year.

## Measure it

- Value of copies voided before payment
- Money returned by suppliers
- Share of reported pairs that were real duplicates

## Sources

- [Corpay: duplicate payment detection](https://www.corpay.com/resources/blog/duplicate-payment-detection). Drifting references, double vendor records, checks against closed bills, and why recovery gets harder with time.
- [Docsumo: duplicate invoice detection](https://www.docsumo.com/blog/duplicate-invoice-detection). Near matches, resent invoices and replacements.
- [Xero OpenAPI description](https://raw.githubusercontent.com/XeroAPI/Xero-OpenAPI/master/xero_accounting.yaml). Filters for invoices, contact fields, history records and status values.
