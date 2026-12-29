# Sales commission calculator

Fixes the commission of each won deal, releases it as the customer pays, takes it back when an invoice is credited, and emails statements after finance agrees.

![Flow of Sales commission calculator: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** commission, hubspot, stripe, finance, postgres

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/commission-calculator/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin commission-calculator` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Commission is worked out once a month in a spreadsheet that only one person understands. Deals that cross a quota tier get one rate for the whole amount, splits add up to 90%, and people are paid for deals whose customers never paid. When an invoice is credited later, nobody remembers to take the commission back. Reps cannot see how their number came about, so they keep a second spreadsheet and argue about the difference.

**Who it helps:** Finance teams, Revenue operations, Sales managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| One person spends days on a spreadsheet | The whole month is ready for one decision on the second of the next month |
| The rate of a deal changes when somebody edits an old deal | The commission is fixed once in a ledger. Later changes are reported, not applied |
| Commission is paid on deals that are never paid for | Each payment releases its share and each credit note takes its share back |
| Reps get a number without an explanation | Each statement lists every invoice, every tier and the distance to the next one |

## How it works

**Trigger.** The second of each month at 06:00, for the month before.

1. **Choose the month** (trigger). Takes the last full month and its quarter. Stops when the month is already saved.
2. **Collect plans and won deals** (fetch). Reads the plans and all deals won in the quarter.
3. **Collect cash** (fetch). Reads all pages of paid invoices and credit notes and removes tax.
4. **Read the ledger** (fetch). Reads fixed commissions, earlier payments and carried balances.
5. **Calculate commission** (logic). Fixes new deals tier by tier, then releases or takes back a share for each payment and credit.
6. **Report what does not add up** (action). Sends wrong splits, missing links and changed amounts to sales operations.
7. **Ask finance** (human). Shows each amount and marks unusual ones. No, or no answer in five days, saves nothing.
8. **Save the month** (store). Writes all entries in one statement.
9. **Send statements** (action). Emails each person and adds the payable amounts to the payroll sheet. Nobody is paid by this workflow.

### Decision rules

- Tiers are marginal. A deal that crosses a tier earns the lower rate up to the border and the higher rate above it.
- Attainment counts the deals of the quarter in the order in which they were won. The close date decides.
- A split must add up to 100% and name people with a plan. Otherwise the deal earns nothing until it is corrected.
- Commission is earned on cash without tax. A customer who paid half releases half, and paying more than the deal amount releases nothing more.
- A credit note after payment takes back its share up to 365 days after the deal was won. A credit before payment changes nothing.
- A negative month is carried over and never charged to the person.
- An amount above 2.5 times the average of the last six statements is marked, if there are at least three.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `plans` | array of {repId, name, email, quota, tiers} | Plans tab | yes | Quarterly quota, and tiers such as 0:8, 100:10, 130:12 |
| `deals` | array of {id, name, amount, currency, closedOn, ownerId, split} | HubSpot | yes | Won deals of the quarter. Amount without tax |
| `events` | array of {id, kind, dealId, on, cash, currency, number} | Stripe | yes | Paid invoices and credit notes of the last 90 days, in cents and without tax |
| `ledger` | array of {entryId, kind, repId, dealId, amount, basis, on, details} | Postgres | yes | Fixed commissions, earlier payments and balances |
| `rules` | object | Settings | yes | Currency, clawback window and the limit for an unusual amount |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `statements` | array | Gmail and payroll sheet | One for each person |
| `entries` | array | Postgres | Every amount with the invoice or deal behind it |
| `approval` | text | Finance | Total and one line for each person |
| `problems` | array of text | Sales operations | Deals and invoices that are left out |

### Example

Two statements, one clawback, one carried balance and four corrections.

<details><summary>Input</summary>

```json
{
  "now": "2026-10-02T06:00:00.000Z",
  "period": "2026-09",
  "from": "2026-09-01",
  "to": "2026-10-01",
  "quarterStart": "2026-07-01",
  "deals": [
    {
      "id": "700",
      "name": "Kilimo Tools",
      "amount": 90000,
      "currency": "USD",
      "closedOn": "2026-07-20",
      "ownerId": "101",
      "split": ""
    },
    {
      "id": "701",
      "name": "Pwani Hotels",
      "amount": 40000,
      "currency": "USD",
      "closedOn": "2026-09-10",
      "ownerId": "101",
      "split": "101:75, 102:25"
    },
    {
      "id": "702",
      "name": "Ziwa Fish",
      "amount": 20000,
      "currency": "USD",
      "closedOn": "2026-09-15",
      "ownerId": "102",
      "split": ""
    },
    {
      "id": "703",
      "name": "Mlima Bank",
      "amount": 15000,
      "currency": "USD",
      "closedOn": "2026-09-18",
      "ownerId": "101",
      "split": "101:50, 102:40"
    },
    {
      "id": "704",
      "name": "Jua Power",
      "amount": 12000,
      "currency": "USD",
      "closedOn": "2026-09-22",
      "ownerId": "999",
      "split": ""
    }
  ],
  "events": [
    {
      "id": "in_702",
      "kind": "payment",
      "dealId": "702",
      "on": "2026-09-30",
      "cash": 2000000,
      "currency": "USD",
      "number": "A-0109"
    },
    {
      "id": "in_none",
      "kind": "payment",
      "dealId": null,
      "on": "2026-09-28",
      "cash": 50000,
      "currency": "USD",
... 153 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "statements": [
    {
      "entryId": "statement:2026-09:101",
      "repId": "101",
      "name": "Amina Otieno",
      "email": "amina@example.com",
      "earned": 500000,
      "carriedIn": 0,
      "payable": 500000,
      "carriedOut": 0,
      "attainment": 120,
      "unusual": false,
      "subject": "Your commission for September 2026: USD 5000.00",
      "text": "Hello Amina Otieno,\n\nYour commission for September 2026 is USD 5000.00.\n\nCustomers paid:\n- Pwani Hotels, invoice A-0105 of 2026-09-20: USD 20000.00 without tax, USD 1400.00 commission\n- Kilimo Tools, invoice A-0107 of 2026-09-25: USD 45000.00 without tax, USD 3600.00 commission\n\nNew deals. This commission is paid when the customer pays:\n- Pwani Hotels: USD 2800.00 (8% of USD 10000.00 and 10% of USD 20000.00)\n\nYour deals this quarter: USD 120000.00, which is 120% of your quota of USD 100000.00.\nAfter USD 10000.00 more, you earn 12%.\n\nIs something wrong? Reply to this email within ten days."
    },
    {
      "entryId": "statement:2026-09:102",
      "repId": "102",
      "name": "Brian Mwangi",
      "email": "brian@example.com",
      "earned": 160000,
      "carriedIn": -5000,
      "payable": 155000,
      "carriedOut": 0,
      "attainment": 50,
      "unusual": false,
      "subject": "Your commission for September 2026: USD 1550.00",
      "text": "Hello Brian Mwangi,\n\nYour commission for September 2026 is USD 1550.00.\n\nCustomers paid:\n- Pwani Hotels, invoice A-0105 of 2026-09-20: USD 20000.00 without tax, USD 400.00 commission\n- Ziwa Fish, invoice A-0109 of 2026-09-30: USD 20000.00 without tax, USD 1600.00 commission\n\nTaken back, because an invoice was credited:\n- Duka Online, credit note A-0051-CN-01 of 2026-09-18: -USD 5000.00 without tax, -USD 400.00 commission\n\nNew deals. This commission is paid when the customer pays:\n- Pwani Hotels: USD 800.00 (8% of USD 10000.00)\n- Ziwa Fish: USD 1600.00 (8% of USD 20000.00)\n\nCarried over from last month: -USD 50.00\n\nYour deals this quarter: USD 30000.00, which is 50% of your quota of USD 60000.00.\nAfter USD 30000.00 more, you earn 10%.\n\nIs something wrong? Reply to this email within ten days."
    }
  ],
  "total": 655000,
  "problems": [
    "Mlima Bank: the split adds up to 90%, not 100%. No commission was fixed",
    "Jua Power: there is no usable plan for 999. No commission was fixed",
    "Invoice A-0106 of 2026-09-22: deal 703 has no fixed commission yet",
    "Invoice A-0108 of 2026-09-28: it has no deal_id, so nobody gets commission"
  ],
  "entries": [
    {
      "entryId": "rate:701:101",
      "kind": "rate",
      "repId": "101",
      "dealId": "701",
      "amount": 280000,
      "basis": 3000000,
      "on": "2026-09-10",
      "details": {
        "name": "Pwani Hotels",
        "contract": 4000000,
... 136 more lines in cases.json
```

</details>

## Set it up

1. Create the table commission_ledger (entry_id text PRIMARY KEY, kind text, period text, rep_id text, deal_id text, amount bigint, basis bigint, on_date date, details jsonb).
2. Create a Google Sheet with two tabs. Plans: repId, name, email, quota, tiers. Payouts: period, repId, name, amount, currency. repId is the HubSpot owner ID. Format tiers as plain text.
3. Add a text property commission_split to deals in HubSpot, for example 101:75, 102:25. Leave it empty when one person owns the deal.
4. Write the HubSpot deal ID into the metadata of every Stripe invoice as deal_id.
5. Load the ledger once with a rate entry, and the payments so far, for each older deal that is not fully paid. Otherwise their payments are reported as unknown.
6. Connect HubSpot, Stripe, Postgres, Google Sheets, Slack and Gmail. Compare one month with your spreadsheet before you send anything.

### n8n

The workflow has 27 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Second of each month | scheduleTrigger | no |
| Settings | set | no |
| Choose month | code | no |
| Look for saved statements | postgres | yes |
| Already saved? | if | no |
| Say it is saved | slack | yes |
| Read plans | googleSheets | yes |
| Find won deals | httpRequest | yes |
| List paid invoices | httpRequest | yes |
| List credit notes | httpRequest | yes |
| Wait for all sources | merge | no |
| Payments and credits | code | no |
| Read ledger | postgres | yes |
| Build input | code | no |
| Calculate commission | code (logic.js) | no |
| Anything to correct? | if | no |
| Report corrections | slack | yes |
| Any statements? | if | no |
| Say there is nothing | slack | yes |
| Ask finance | slack | yes |
| Approved? | if | no |
| Say nothing was saved | slack | yes |
| Save the month | postgres | yes |
| Statements saved now | code | no |
| Email each statement | gmail | yes |
| Payroll rows | code | no |
| Add to payroll sheet | googleSheets | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `STRIPE_API_KEY` in the environment.
Optional settings: `CHANNEL`, `DEAL_CHANNEL`, `RULES`, `SHEET_ID`.

```bash
python3 automations/sales-crm/commission-calculator/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin commission-calculator -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/commission-calculator` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Choose the month | Scheduler and Postgres | Schedule and Postgres |
| Collect plans and won deals | Google Sheets and HubSpot | Google Sheets and HubSpot |
| Collect cash | Stripe | Webhooks to Stripe |
| Read the ledger | Postgres | Postgres |
| Calculate commission | HTTP to serve.py | Webhooks to serve.py |
| Report what does not add up | Slack | Slack |
| Ask finance | Slack | Slack |
| Save the month | Postgres | Postgres |
| Send statements | Gmail and Google Sheets | Gmail and Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| An invoice has no deal_id in its metadata | It is reported with its number. After the correction the next run picks it up, for up to 90 days |
| Somebody changes the amount of a won deal | The fixed commission stays and the change is reported. Finance decides on a correction in the ledger |
| The run stops after the ledger is saved but before all emails are sent | The next run finds the month saved and does nothing. The statements are in the ledger and in the execution, so send the missing ones by hand |
| There are more than 200 won deals in a quarter | The run stops with an error instead of calculating with half of the deals |

**Running it twice.** Every amount has an entry ID made of the invoice or deal and the person. The ledger refuses the same ID twice, a saved month is not calculated again, and only statements saved in this run are emailed.

**Security and privacy.** Pay is personal data. Use a private finance channel, limit the sheet and the table to finance, and send each statement only to its owner. The Stripe key needs read access to invoices and credit notes only.

**Limits.** One currency, quarterly quotas and one plan per person. It does not handle draws, bonuses, team overrides or people who leave. Refunds without a credit note are not seen. Check the rules against your signed plans and local employment law before you use the numbers.

## Measure it

- Days from month end to statement
- Questions per statement
- Deals left out for wrong data
- Commission taken back

## Sources

- [Salesforce Trailhead: Understanding Marginal Commission Rates in Sales](https://trailhead.salesforce.com/content/learn/modules/salesforce-spiff-marginal-payout-rules/explore-marginal-commission-rates). Each part of a deal earns the rate of its own tier.
- [Lovable: How to Build a Commission Calculator That Matches Your Comp Plan](https://lovable.dev/guides/how-to-build-a-commission-calculator-that-matches-your-comp-plan). Splits that total 100%, clawback windows and the date that decides.
- [QuotaPath: How to calculate sales commissions](https://www.quotapath.com/blog/how-to-calculate-sales-commissions/). How often commission leads to a dispute.
- [Stripe: List invoices](https://docs.stripe.com/api/invoices/list). Filters and paging.
- [Stripe: List credit notes](https://docs.stripe.com/api/credit_notes/list). Amounts credited before and after payment.
