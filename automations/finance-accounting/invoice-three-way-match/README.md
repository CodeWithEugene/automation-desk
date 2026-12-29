# Three-way match of supplier invoices

Compares every draft supplier invoice in ERPNext with its purchase order and goods receipt each hour, posts the ones that agree, and sends each mismatch to the person who can fix it.

![Flow of Three-way match of supplier invoices: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** accounts-payable, erpnext, purchase-orders, controls

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/invoice-three-way-match/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin invoice-three-way-match` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A supplier invoice should be paid only when it agrees with what was ordered and what arrived. Checking that by hand means opening three documents for every line. The easy cases hide the hard ones. The invoice arrives before the goods are booked in. Two invoices claim the same delivery. Rejected goods are billed. The supplier invoices in reams what was ordered in boxes. A second copy arrives with its number typed differently. Teams either let these through or hold everything, and suppliers wait.

**Who it helps:** Accounts payable teams, Purchasing teams, Finance managers in firms that hold stock.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A clerk opens the order and the receipt for every invoice line | Clean invoices post without a clerk, and people see only the exceptions |
| An invoice that arrives before its goods sits in an inbox | It is matched again every hour. Stores are asked on day 3 and the buyer on day 7 |
| "Invoice on hold" with no reason leads to a chain of emails | The buyer who raised the order gets the line, the figures and the amount in dispute |
| Small overcharges pass one line at a time | Differences that were let through are added up and capped for each invoice |

## How it works

**Trigger.** Every hour from 07:00 to 18:00 on weekdays. It reads all draft purchase invoices, so an invoice that waited for goods is tried again without anyone reopening it.

1. **Find draft invoices** (trigger). Lists drafts, oldest first, and reads each one in full. Credit notes are left out.
2. **Collect order and receipt** (fetch). Reads the order lines, accepted and rejected quantities, quantities already billed, and a year of invoice numbers.
3. **Recall earlier decisions** (store). Reads the last decision for each invoice so that nobody gets the same message every hour.
4. **Match line by line** (logic). Checks supplier, order state, currency, price, quantity and charges. An invoice that matches uses up its delivery, so the next one cannot claim it.
5. **Route by outcome** (decision). Match, dispute, block or wait. The worst finding on any line decides for the whole invoice.
6. **Post clean invoices** (action). Submits the invoice in ERPNext. This books the payable. It does not pay.
7. **Approve large invoices** (human). Finance sees all large matches in one message. A refusal is remembered. No answer within 45 minutes means the question is asked again in the next run.
8. **Send mismatches to their owner** (action). Puts the invoice on hold with the reason, then writes to the buyer or to accounts payable. Missing receipts go to stores first.
9. **Record the decision** (store). Saves status and reasons after the action has worked.

### Decision rules

- Block: duplicate or missing invoice number, no order on a line, an order of another supplier, a draft, closed, held or cancelled order, or a different currency.
- Numbers are compared without punctuation or case, so KT/097 and KT-097 are the same document.
- Dispute a price that is more than 2% or more than 500 KES per line above the order. Both limits must hold, because a percentage alone lets a large line drift and an amount alone lets a small line double. A lower price passes.
- Quantity that may be billed is accepted goods, less returns, less what is already billed. Rejected goods never count.
- If the quantity is more than was ordered and not yet billed, dispute. If rejected goods explain the gap, dispute. Otherwise wait for the receipt.
- Item groups listed as services need no receipt and are matched to the order only.
- Tax and charges may exceed the order's own ratio by up to 500 KES. All tolerated differences on one invoice may add up to 1,000 KES.
- A match of 500,000 KES or more needs a person. The limits are starting points. Set your own.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `invoices` | array of {name, supplier, billNo, billDate, currency, conversionRate, charges, total, lines} | ERPNext Purchase Invoice | yes | Quantities and prices are per stock unit, so boxes and pieces compare correctly |
| `orderLines` | array of {line, order, supplier, currency, status, buyer, itemGroup, qty, price, orderNet, orderCharges} | ERPNext Purchase Order | yes |  |
| `receipts` | array of {poLine, accepted, rejected} | ERPNext Purchase Receipt | yes | Returns to the supplier are negative |
| `billed` | array of {poLine, qty} | Posted purchase invoices | yes | Quantity already invoiced on the same order lines |
| `posted` | array of {name, supplier, billNo} | Posted purchase invoices | yes | The last 365 days, for the duplicate check |
| `earlier` | array of {invoice, status, stage, reasons} | Postgres | yes | Last decision for each invoice |
| `settings` | object | Settings | yes | Tolerances, approval amount, chase days and addresses |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `changes` | array | ERPNext, Gmail and Slack | Invoices with something new to do. Each has a route: post, dispute, block, chase or quiet |
| `approvals` | array | Slack approval | Matched invoices at or above the approval amount |
| `results` | array | Audit | Every invoice with its status, reasons and the money value of tolerated differences |
| `approvalText and summary` | text | Slack |  |

### Example

One of each outcome on a normal morning.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-12T07:00:00.000Z",
  "settings": {
    "companyCurrency": "KES",
    "priceTolerancePct": 2,
    "qtyTolerancePct": 1,
    "toleranceAmount": 500,
    "maxToleratedAmount": 1000,
    "approvalAmount": 500000,
    "chaseAfterDays": 3,
    "escalateAfterDays": 7,
    "serviceItemGroups": [
      "Services"
    ],
    "receivingEmail": "stores@example.com",
    "financeEmail": "ap@example.com"
  },
  "invoices": [
    {
      "name": "ACC-PINV-2026-00036",
      "supplier": "KILIMA",
      "supplierName": "Kilima Traders",
      "billNo": "KT/097",
      "billDate": "2026-03-02",
      "currency": "KES",
      "conversionRate": 1,
      "charges": 1280,
      "total": 9280,
      "lines": [
        {
          "item": "PAPER-A4",
          "qty": 100,
          "price": 80,
          "order": "PUR-ORD-2026-00012",
          "poLine": "pol-101"
        }
      ]
    },
    {
      "name": "ACC-PINV-2026-00041",
      "supplier": "KILIMA",
      "supplierName": "Kilima Traders",
      "billNo": "KT-118",
      "billDate": "2026-03-05",
      "currency": "KES",
      "conversionRate": 1,
      "charges": 6440,
      "total": 46690,
      "lines": [
        {
          "item": "PAPER-A4",
          "qty": 500,
          "price": 80.5,
          "order": "PUR-ORD-2026-00012",
          "poLine": "pol-101"
        }
      ]
    },
    {
      "name": "ACC-PINV-2026-00043",
      "supplier": "KILIMA",
      "supplierName": "Kilima Traders",
      "billNo": "KT-121",
      "billDate": "2026-03-08",
      "currency": "KES",
      "conversionRate": 1,
      "charges": 9600,
      "total": 69600,
      "lines": [
        {
... 180 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "results": [
    {
      "invoice": "ACC-PINV-2026-00036",
      "status": "block",
      "stage": 0,
      "route": "block",
      "reasons": [
        "same supplier and invoice number as ACC-PINV-2026-00019"
      ],
      "tolerated": 0,
      "days": 10,
      "to": "amina@example.com",
      "subject": "Invoice on hold: KT/097, Kilima Traders",
      "head": "Kilima Traders invoice KT/097 (ACC-PINV-2026-00036), 9280 KES",
      "text": "Kilima Traders invoice KT/097 (ACC-PINV-2026-00036), 9280 KES.\n- same supplier and invoice number as ACC-PINV-2026-00019\nThe invoice is on hold and cannot be matched. Please check it before anything is posted."
    },
    {
      "invoice": "ACC-PINV-2026-00041",
      "status": "match",
      "stage": 0,
      "route": "post",
      "reasons": [],
      "tolerated": 250,
      "days": 7,
      "to": "amina@example.com",
      "subject": "Invoice on hold: KT-118, Kilima Traders",
      "head": "Kilima Traders invoice KT-118 (ACC-PINV-2026-00041), 46690 KES",
      "text": "Kilima Traders invoice KT-118 (ACC-PINV-2026-00041), 46690 KES"
    },
    {
      "invoice": "ACC-PINV-2026-00043",
      "status": "wait",
      "stage": 1,
      "route": "chase",
      "reasons": [
        "TONER-85A: 8 of 20 not booked in yet"
      ],
      "tolerated": 0,
      "days": 4,
      "to": "stores@example.com",
      "subject": "Goods not booked in: KT-121, Kilima Traders",
      "head": "Kilima Traders invoice KT-121 (ACC-PINV-2026-00043), 69600 KES",
      "text": "Kilima Traders invoice KT-121 (ACC-PINV-2026-00043), 69600 KES.\n- TONER-85A: 8 of 20 not booked in yet\nIf the goods arrived, please book the receipt. The invoice is matched again every hour."
    },
    {
      "invoice": "ACC-PINV-2026-00044",
      "status": "match",
      "stage": 0,
      "route": "approve",
... 132 more lines in cases.json
```

</details>

## Set it up

1. Create the table: CREATE TABLE ap_match_log (id bigserial PRIMARY KEY, invoice text NOT NULL, status text NOT NULL, stage int NOT NULL, reasons text NOT NULL, decided_at timestamptz NOT NULL).
2. In ERPNext, create an API user with the access described under Security. Store the header Authorization: token KEY:SECRET as a Header Auth credential.
3. Create draft purchase invoices from the order or receipt, so that each line keeps its Purchase Order link.
4. Put your ERPNext address, Slack channel, tolerances and addresses in Settings. For Python and Rust, MATCH_RULES holds the same rules as JSON.
5. Start with the approval amount at 0, so that a person confirms every match. Raise it once you trust the results.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every working hour | scheduleTrigger | no |
| Settings | set | no |
| List draft invoices | httpRequest | yes |
| Any drafts? | if | no |
| One item per draft | splitOut | no |
| Read invoice | httpRequest | yes |
| Plan lookups | code | no |
| Read orders | httpRequest | yes |
| Read receipts | httpRequest | yes |
| Read billed lines | httpRequest | yes |
| Read posted numbers | httpRequest | yes |
| Read earlier decisions | postgres | yes |
| Wait for all records | merge | no |
| Build input | code | no |
| Match three documents | code (logic.js) | no |
| Anything new? | if | no |
| One item per change | splitOut | no |
| Route by outcome | switch | no |
| Post run summary | slack | yes |
| Post invoice | httpRequest | yes |
| Hold disputed invoice | httpRequest | yes |
| Email buyer | gmail | yes |
| Hold blocked invoice | httpRequest | yes |
| Alert accounts payable | slack | yes |
| Chase the receipt | gmail | yes |
| Save decision | postgres | yes |
| Any large matches? | if | no |
| Ask finance | slack | yes |
| Decision made? | if | no |
| Approved? | if | no |
| Approved invoices | code | no |
| Post approved invoice | httpRequest | yes |
| Save approval | postgres | yes |
| Save refusal | postgres | yes |
| Confirm refusal | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `ERPNEXT_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ERPNEXT_URL`, `MATCH_RULES`, `SLACK_CHANNEL`.

```bash
python3 automations/finance-accounting/invoice-three-way-match/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin invoice-three-way-match -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/invoice-three-way-match` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Find draft invoices | HTTP | Webhooks by Zapier |
| Collect order and receipt | HTTP | Webhooks by Zapier |
| Recall earlier decisions | PostgreSQL | PostgreSQL |
| Match line by line | HTTP to serve.py | Webhooks to serve.py |
| Route by outcome | Router | Paths |
| Post clean invoices | HTTP | Webhooks by Zapier |
| Approve large invoices | Slack | Slack |
| Send mismatches to their owner | HTTP, Gmail, Slack | Webhooks, Gmail, Slack |
| Record the decision | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The goods arrived but nobody booked the receipt | The invoice waits. Stores are emailed after 3 days and the buyer after 7 |
| ERPNext refuses to post the invoice | The run stops with ERPNext's message and nothing is logged for that invoice, so it is tried again next hour |
| A lookup returns 1000 rows or more | The run stops. A cut-off list of receipts or invoice numbers could turn a duplicate into a match |
| The order was raised by a user without an email address | The message goes to accounts payable |
| A dispute is settled | Correct the order, receipt or invoice. The next run matches it and posts it. Clear On Hold yourself, because this flow never lifts a hold |

**Running it twice.** Only drafts are read, so a posted invoice cannot be posted twice. Messages go out only when the status, the reasons or the chase stage changes. If a run dies between a message and its log entry, that message is sent once more.

**Security and privacy.** The ERPNext user needs read access to orders and receipts, and write and submit access to purchase invoices. It must not be able to create payments. Buyers receive only invoices on their own orders.

**Limits.** It trusts the lines on the draft. Reading the PDF is a separate job. Credit notes, landed costs, blanket orders and invoices billed by amount are not matched. One run reads the 50 oldest drafts, so a large pile of unresolved drafts must be cleared or the limit raised.

## Measure it

- Share of invoices posted without a person
- Days from invoice date to posting
- Amount disputed and recovered each month
- Invoices waiting for a receipt, by warehouse

## Sources

- [Microsoft Dynamics 365: Accounts payable invoice matching validation](https://learn.microsoft.com/en-us/dynamics365/finance/accounts-payable/tasks/set-up-accounts-payable-invoice-matching-validation). Two-way and three-way matching, charges matching, and limits by percentage and amount across several invoices for one order line.
- [SAP Learning: Entering invoices with variances](https://learning.sap.com/courses/invoice-verification-in-sap-s-4hana/entering-invoices-with-variances-1). Open quantity is delivered less already invoiced. A variance on one item blocks the whole invoice, and a price below the limit only warns.
- [Ramp: SAP 3-way match](https://ramp.com/blog/sap-3-way-match). The usual exceptions and who resolves them.
- [Frappe REST API](https://docs.frappe.io/framework/user/en/api/rest). List, read and update calls, and token authentication.
- [ERPNext: Purchase Invoice](https://docs.frappe.io/erpnext/user/manual/en/purchase-invoice). On Hold keeps an invoice out of payment. Field names were checked against the version 15 source, where the order's received quantity includes rejected goods.
