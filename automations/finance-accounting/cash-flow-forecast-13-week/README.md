# Rolling 13-week cash forecast from Xero

Rebuilds the cash forecast every Monday from bank balances, open invoices, bills and planned items, compares it with last week's, and proposes which payments could wait when cash runs short.

![Flow of Rolling 13-week cash forecast from Xero: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** cash-flow, xero, treasury, forecasting, working-capital

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/cash-flow-forecast-13-week/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin cash-flow-forecast-13-week` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A 13-week forecast shows a cash gap while there is still time to act. Most small companies keep it in a spreadsheet that takes a morning to refresh, so it is updated only in a crisis. The usual version puts receipts on the invoice due date, although customers pay when they usually pay. It counts rent twice once the bill arrives. Nobody compares last week's forecast with the bank.

**Who it helps:** Owners of growing companies, Finance managers without a treasury team, Outsourced finance directors.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Exports from the ledger are pasted into a spreadsheet every week | Bank balances, invoices, bills and paid invoices are read from Xero each Monday |
| Receipts are placed on the due date | Each customer's own median delay sets the week, and a date promised in Xero wins |
| A shortage leads to a hurried round of calls | The message lists overdue invoices by size and the few bills whose suppliers accept a later date |
| Forecast errors go unnoticed | Cash today is compared with last week's forecast, and a large miss is raised even when cash is fine |

## How it works

**Trigger.** Mondays at 05:00. A week that already has a forecast is not made twice.

1. **Start the week** (trigger). Finds the Monday and stops with a note if its forecast exists.
2. **Collect cash facts** (fetch). Reads bank balances, all open invoices and bills, paid invoices, planned items and supplier terms.
3. **Forecast 13 weeks** (logic). Places every receipt and payment in a week and runs the balance forward twice. The second run has all receipts 10 days later.
4. **Stop on bad data** (decision). Missing balances or an unreadable plan row block the forecast and open a task.
5. **Keep the forecast** (store). Saves 13 rows so that next Monday can compare.
6. **Route by cash risk** (decision). A quiet note, a watch note, a warning to management, or an email to directors with a meeting task.
7. **Send chase list** (action). Gives collections the ten largest overdue invoices.
8. **Ask to move payments** (human). Shows which bills could wait and what that does to the lowest balance.
9. **Set planned dates** (action). Writes the new planned payment date on approved bills and logs every decision.

### Decision rules

- Receipt day = date promised in Xero, else due date + the customer's median delay. With fewer than 3 paid invoices the median of all customers is used.
- An overdue invoice whose usual day has passed is expected next week. More than 90 days overdue is not counted at all.
- Bills are paid on their planned date, else the due date. Late bills are paid this week.
- A planned payment is dropped when a real bill from the same contact falls within 10 days of it.
- Below the floor within 4 weeks is urgent. Below it later is act. Below it only when customers pay 10 days later, or a forecast error above 15%, is watch.
- Bills are proposed for a later date largest first, until the gap at the lowest week is covered. A supplier without an entry in the Suppliers tab is never proposed.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `bank` | array of {name, balance} | Xero bank summary report | yes |  |
| `receivables` | array of {number, contact, amount, dueDate, expectedDate} | Xero invoices | yes | Converted to the home currency with the rate on the invoice |
| `payables` | array of {id, number, contact, amount, dueDate, plannedDate} | Xero bills | yes |  |
| `history` | array of {contact, daysLate} | Paid invoices due in the last 180 days | no |  |
| `plan` | array of {name, direction, amount, firstDate, every, contact} | Plan tab | yes | Payroll, tax, rent, loans and sales that are not invoiced |
| `terms` | array of {contact, maxDeferDays} | Suppliers tab | no |  |
| `previous` | {closing} or null | Forecasts tab | no | What last week's run expected for today |
| `settings` | object | Settings | yes | Cash floor, 90 days doubtful, 10 days slip, 4 weeks urgent, 15% forecast error |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | ok, watch, act, urgent or blocked | Routing |  |
| `weeks` | 13 rows of {madeOn, weekOf, receipts, payments, closing, closingIfLate} | Forecasts tab |  |
| `chase` | array of {number, contact, amount, daysOverdue} | Collections email |  |
| `deferrals` | array of {id, number, contact, amount, from, to} | Management approval and Xero |  |
| `lowest, lowestWeek, lowestIfLate, lowAfter, errorPct` | numbers and a date | Messages |  |

### Example

short within three weeks, one supplier can wait.

<details><summary>Input</summary>

```json
{
  "now": "2026-11-30T05:00:00.000Z",
  "weekStart": "2026-11-30",
  "currency": "USD",
  "previous": {
    "closing": 70000
  },
  "bank": [
    {
      "name": "Operating account",
      "balance": 42400.5
    },
    {
      "name": "Reserve account",
      "balance": 20000
    }
  ],
  "receivables": [
    {
      "number": "INV-201",
      "contact": "Harbour Foods",
      "amount": 30000,
      "dueDate": "2026-12-04",
      "expectedDate": null
    },
    {
      "number": "INV-202",
      "contact": "Lakeside Clinics",
      "amount": 18000,
      "dueDate": "2026-11-20",
      "expectedDate": null
    },
    {
      "number": "INV-190",
      "contact": "Old Mill Hotel",
      "amount": 10000,
      "dueDate": "2026-08-01",
      "expectedDate": null
    },
    {
      "number": "INV-203",
      "contact": "Harbour Foods",
      "amount": 24000,
      "dueDate": "2026-11-10",
      "expectedDate": null
    },
    {
      "number": "INV-210",
      "contact": "Lakeside Clinics",
      "amount": 40000,
      "dueDate": "2027-01-08",
      "expectedDate": "2027-01-20"
    }
  ],
  "payables": [
    {
      "id": "7e1a2c00-0000-4000-8000-000000000011",
      "number": "BILL-88",
      "contact": "Northwind Packaging",
      "amount": 46000,
      "dueDate": "2026-12-10",
      "plannedDate": null
    },
    {
      "id": "7e1a2c00-0000-4000-8000-000000000012",
      "number": "BILL-90",
      "contact": "City Freight",
      "amount": 14000,
      "dueDate": "2026-12-16",
      "plannedDate": null
... 84 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "urgent",
  "weekStart": "2026-11-30",
  "problems": [],
  "opening": 62400.5,
  "lowest": 37400.5,
  "lowestWeek": "2026-12-28",
  "lowestIfLate": 1400.5,
  "errorPct": -10.9,
  "doubtfulTotal": 10000,
  "weeks": [
    {
      "madeOn": "2026-11-30",
      "weekOf": "2026-11-30",
      "receipts": 30000,
      "payments": 30000,
      "closing": 62400.5,
      "closingIfLate": 32400.5
    },
    {
      "madeOn": "2026-11-30",
      "weekOf": "2026-12-07",
      "receipts": 36000,
      "payments": 46000,
      "closing": 52400.5,
      "closingIfLate": 16400.5
    },
    {
      "madeOn": "2026-11-30",
      "weekOf": "2026-12-14",
      "receipts": 42000,
      "payments": 51000,
      "closing": 43400.5,
      "closingIfLate": 1400.5
    },
    {
      "madeOn": "2026-11-30",
      "weekOf": "2026-12-21",
      "receipts": 12000,
      "payments": 0,
      "closing": 55400.5,
      "closingIfLate": 13400.5
    },
    {
      "madeOn": "2026-11-30",
      "weekOf": "2026-12-28",
      "receipts": 12000,
      "payments": 30000,
      "closing": 37400.5,
      "closingIfLate": 25400.5
... 102 more lines in cases.json
```

</details>

## Set it up

1. Create a sheet with four tabs, dates as plain text. Forecasts: madeOn, weekOf, receipts, payments, closing, closingIfLate. Plan: name, direction (in or out), amount, firstDate, every (once, week, 2 weeks, month, quarter, year), contact. Suppliers: contact, maxDeferDays. Deferrals: weekStart, bill, contact, amount, from, to, decision.
2. Connect Xero, Google Sheets, Slack, Gmail and Jira. Put the tenant ID, sheet ID, channels and addresses in Settings.
3. Set minimumCash to the lowest balance you accept, for example one month of payroll.
4. Enter only suppliers who have agreed to flexible dates.
5. Run it beside your own forecast for a few weeks and compare the first four weeks.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Monday morning | scheduleTrigger | no |
| Settings | set | no |
| Read earlier forecasts | googleSheets | yes |
| Check this week | code | no |
| Not made yet? | if | no |
| Say it exists | slack | yes |
| Read bank balances | httpRequest | yes |
| Read open invoices and bills | httpRequest | yes |
| Read paid invoices | httpRequest | yes |
| Read planned items | googleSheets | yes |
| Read supplier terms | googleSheets | yes |
| Wait for all sources | merge | no |
| Build input | code | no |
| Forecast 13 weeks | code (logic.js) | no |
| Data complete? | if | no |
| Explain the gap | slack | yes |
| Open data task | jira | yes |
| One row per week | splitOut | no |
| Save the forecast | googleSheets | yes |
| Route by cash risk | switch | no |
| Post weekly note | slack | yes |
| Post watch note | slack | yes |
| Email directors | gmail | yes |
| Open cash meeting task | jira | yes |
| Warn management | slack | yes |
| Anything overdue? | if | no |
| Send chase list | gmail | yes |
| Bills that can wait? | if | no |
| Ask to move payments | slack | yes |
| One bill per decision | code | no |
| Log each decision | googleSheets | yes |
| Move approved? | if | no |
| Set planned payment date | httpRequest | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `XERO_ACCESS_TOKEN` in the environment.
Optional settings: `COLLECTIONS_EMAIL`, `CURRENCY`, `DIRECTORS_EMAIL`, `DOUBTFUL_AFTER_DAYS`, `FINANCE_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MANAGEMENT_CHANNEL`, `MAX_ERROR_PCT`, `MINIMUM_CASH`, `SHEET_ID`, `SLIP_DAYS`, `URGENT_WEEKS`, `XERO_TENANT_ID`.

```bash
python3 automations/finance-accounting/cash-flow-forecast-13-week/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin cash-flow-forecast-13-week -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/cash-flow-forecast-13-week` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Start the week | Scheduler and Google Sheets | Schedule by Zapier and Google Sheets |
| Collect cash facts | Xero, Google Sheets | Xero, Google Sheets |
| Forecast 13 weeks | HTTP to serve.py | Webhooks to serve.py |
| Stop on bad data | Router | Paths |
| Keep the forecast | Google Sheets | Google Sheets |
| Route by cash risk | Router | Paths |
| Send chase list | Gmail | Gmail |
| Ask to move payments | Slack | Slack |
| Set planned dates | Xero, Google Sheets | Xero, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Xero is down or the token has expired | Three tries and then the run fails. Nothing is saved and the run can be repeated |
| The bank feed in Xero is behind | The balance comes from the ledger, so reconcile before Monday. The comparison with last week shows a large miss |
| Moving bills only shifts the gap | The question shows the lowest balance after the move. That figure can still be under the floor |
| Nobody answers | No date changes. An unanswered question counts as no |
| A new customer with a very large invoice | It gets the median of all customers. Set an expected payment date in Xero when you know better |

**Running it twice.** One forecast per Monday, keyed by madeOn. In n8n the rows are saved before the question. In Python and Rust they are saved last, so a rerun with the answer completes the same week. A crash after a message can send that message twice.

**Security and privacy.** Needs Xero invoice write access only for planned dates, and read access to reports. The messages name customers and suppliers, so use private channels. The flow never makes a payment.

**Limits.** The 90, 10, 4 and 15 limits are starting values, not standards. The forecast has no view of sales that are neither invoiced nor in the Plan tab. Foreign invoices use the rate stored on the invoice. Taxes and loans must be planned by hand. Credit notes and prepayments are not deducted.

## Measure it

- Forecast error for one week ahead
- Weeks of warning before the first breach
- Overdue amount collected after a chase list
- Time spent on the forecast each week

## Sources

- [AFP: Building the cash muscle, the 13-week forecast](https://www.financialprofessionals.org/training-resources/resources/articles/Details/building-the-cash-muscle-how-private-equity-is-elevating-the-13-week-forecast). How a treasury team tracks weekly variance, and why receipts are the uncertain side.
- [Xero accounting API definition](https://raw.githubusercontent.com/XeroAPI/Xero-OpenAPI/master/xero_accounting.yaml). Bank summary layout, invoice fields, 100 invoices per page and the planned payment date on bills.
