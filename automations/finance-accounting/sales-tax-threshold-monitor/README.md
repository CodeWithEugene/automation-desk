# Sales tax threshold monitor for US states

Each month it totals sales by state from Shopify and other channels, applies each state's own threshold and measuring period, and tells finance which states are near, crossed or charging tax without a registration.

![Flow of Sales tax threshold monitor for US states: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** sales-tax, economic-nexus, shopify, finance, compliance

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/sales-tax-threshold-monitor/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin sales-tax-threshold-monitor` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Each US state sets its own economic nexus threshold. Some count dollars, some also count orders, one wants both, and they measure over different periods. A spreadsheet with one rule for all states gives wrong answers, and a crossing noticed months late can leave tax owed that was never collected.

**Who it helps:** Online sellers, Controllers and bookkeepers, Outsourced accountants.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone exports orders and pivots them by state | A monthly query returns sales, orders and tax by state and month |
| One threshold is applied to every state | Each state has its own row with figure, order count, and/or, period and basis |
| Marketplace and offline sales are forgotten | They are read from a second tab and counted where the state counts them |
| The same warning arrives every month until it is ignored | A state is raised again only when its status gets worse |

## How it works

**Trigger.** Monthly on the 3rd, covering complete months from 1 January of the previous year.

1. **Read rules and history** (fetch). Rules, registrations, other sales and last month's status.
2. **Query sales** (fetch). Runs a ShopifyQL report by state and month. A parse error stops the run and is posted.
3. **Judge every state** (logic). Applies each state's rule over its own period.
4. **Raise what is new** (action). Ticket and Slack for tax charged without registration, ticket and email for crossings, a heads-up for near states.
5. **Accountant decides** (human). Registration is always a person's decision.
6. **Remember and report** (store). Saves each state's status, emails the table and asks for stale rules to be rechecked.

### Decision rules

- A rule with salesOp 'over' needs more than the figure; 'atleast' is met at the figure.
- An order count is met at the count. With join 'and' both must be met; otherwise either.
- Periods: previous calendar year; current or previous year; last 12 complete months; or New York's last four sales tax quarters.
- Near means 80% or more. For an 'and' rule that is the lower of the two ratios, otherwise the higher.
- With three or more complete months, a straight-line pace above the figure this year is raised as projected.
- Marketplace sales count only where the rule says so. A rule may use gross or net sales.
- Tax charged last month in a state with no recorded registration is reported every month.
- A status is raised only when it is worse than last recorded: projected, then near, then crossed.
- Rules not verified for more than 180 days, or never, are listed for rechecking.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `rules` | array of state rules | Rules tab | yes | state, salesThreshold, salesOp (over or atleast), txnThreshold, join, window, basis, marketplaceCounts, checkedOn |
| `registrations` | array of state names | Registrations tab | yes |  |
| `sales` | array of {state, month, gross, net, taxes, orders, channel} | ShopifyQL and Other sales tab | yes |  |
| `memory` | array of {state, status} | Status tab | no |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `states` | array | Status tab and email |  |
| `alerts` | array of {kind, state, text} | Slack, Jira and the accountant |  |
| `stale` | array | Slack | Rules not verified recently |
| `unmapped` | array | Email | Regions with sales and no rule |

### Example

Recorded run: two crossings, one near, tax charged with no registration.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-03T06:00:00.000Z",
  "rules": [
    {
      "state": "California",
      "salesThreshold": 500000,
      "salesOp": "over",
      "txnThreshold": 0,
      "join": "or",
      "window": "current_or_previous_year",
      "basis": "gross",
      "marketplaceCounts": true,
      "checkedOn": "2026-01-15"
    },
    {
      "state": "Texas",
      "salesThreshold": 500000,
      "salesOp": "atleast",
      "txnThreshold": 0,
      "join": "or",
      "window": "rolling_12",
      "basis": "gross",
      "marketplaceCounts": true,
      "checkedOn": "2026-01-15"
    },
    {
      "state": "New York",
      "salesThreshold": 500000,
      "salesOp": "over",
      "txnThreshold": 101,
      "join": "and",
      "window": "ny_quarters",
      "basis": "gross",
      "marketplaceCounts": true,
      "checkedOn": "2026-01-15"
    },
    {
      "state": "Georgia",
      "salesThreshold": 100000,
      "salesOp": "over",
      "txnThreshold": 200,
      "join": "or",
      "window": "current_or_previous_year",
      "basis": "gross",
      "marketplaceCounts": true,
      "checkedOn": "2026-01-15"
    },
    {
      "state": "Washington",
      "salesThreshold": 100000,
      "salesOp": "over",
      "txnThreshold": 0,
      "join": "or",
      "window": "current_or_previous_year",
      "basis": "gross",
      "marketplaceCounts": true,
      "checkedOn": "2026-01-15"
    },
    {
      "state": "Florida",
      "salesThreshold": 100000,
      "salesOp": "over",
      "txnThreshold": 0,
      "join": "or",
      "window": "previous_year",
      "basis": "gross",
      "marketplaceCounts": false,
      "checkedOn": "2025-05-01"
    }
  ],
... 120 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "states": [
    {
      "state": "California",
      "status": "registered",
      "window": "2026",
      "sales": 430000,
      "orders": 1850,
      "percent": 86
    },
    {
      "state": "Texas",
      "status": "crossed",
      "window": "last 12 months",
      "sales": 510000,
      "orders": 700,
      "percent": 102
    },
    {
      "state": "New York",
      "status": "near",
      "window": "last four sales tax quarters",
      "sales": 520000,
      "orders": 90,
      "percent": 89
    },
    {
      "state": "Georgia",
      "status": "crossed",
      "window": "2026",
      "sales": 30000,
      "orders": 210,
      "percent": 105
    },
    {
      "state": "Washington",
      "status": "ok",
      "window": "2026",
      "sales": 45000,
      "orders": 70,
      "percent": 45
    },
    {
      "state": "Florida",
      "status": "ok",
      "window": "2025",
      "sales": 20000,
      "orders": 50,
      "percent": 20
    }
... 36 more lines in cases.json
```

</details>

## Set it up

1. Create tabs Rules, Registrations, Other sales (state, month, sales, orders, marketplace), Status (runAt, state, status, window, sales, orders, percent) and Runs (runAt, result).
2. Fill Rules from each state's guidance. Use the state names Shopify reports. txnThreshold is the lowest count that meets the test, so 'more than 100' is 101.
3. Give the Shopify app read_reports and request Level 2 customer data access, then set the shop name.
4. Compare the first table with Shopify's own tax liability page.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Monthly on the 3rd | scheduleTrigger | no |
| Settings | set | no |
| Set period | code | no |
| Read state rules | googleSheets | yes |
| Read registrations | googleSheets | yes |
| Read other channels | googleSheets | yes |
| Read last status | googleSheets | yes |
| Wait for the tabs | merge | no |
| One request only | code | no |
| Query Shopify sales | httpRequest | yes |
| Query worked? | if | no |
| Report broken query | slack | yes |
| Log failed run | googleSheets | yes |
| Build input | code | no |
| Check thresholds | code (logic.js) | no |
| Anything to raise? | if | no |
| One item per alert | splitOut | no |
| Route alert | switch | no |
| Warn about tax collected | slack | yes |
| Ticket the collected tax | jira | yes |
| Ticket the registration | jira | yes |
| Ask the accountant | gmail | yes |
| Heads-up in Slack | slack | yes |
| One row per state | splitOut | no |
| Save status | googleSheets | yes |
| Email the monthly table | gmail | yes |
| Rules out of date? | if | no |
| Ask to recheck rules | slack | yes |
| Log run | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SHOPIFY_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ACCOUNTANT_EMAIL`, `FINANCE_EMAIL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MIN_MONTHS_TO_PROJECT`, `NEAR_RATIO`, `SHEET_ID`, `SHOPIFY_SHOP`, `SLACK_CHANNEL`, `STALE_RULE_DAYS`.

```bash
python3 automations/finance-accounting/sales-tax-threshold-monitor/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin sales-tax-threshold-monitor -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/sales-tax-threshold-monitor` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read rules and history | Google Sheets | Google Sheets |
| Query sales | HTTP | Webhooks by Zapier |
| Judge every state | HTTP to serve.py | Webhooks to serve.py |
| Raise what is new | Jira, Gmail, Slack | Jira, Gmail, Slack |
| Accountant decides | Email | Email |
| Remember and report | Google Sheets, Gmail | Google Sheets, Gmail |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| ShopifyQL rejects the query or access | The error is posted and the run is logged as failed |
| A state name in the data has no rule | It is listed in the monthly email |
| A rule row has no figure or an unknown period | It is listed as unreadable and not judged |
| A state changes its rule | The table is yours to maintain. Old checkedOn dates trigger a reminder |
| A run fails after the alerts | Status is saved afterwards, so the alerts are sent again next run |

**Running it twice.** The last saved status per state stops repeat alerts. Tax charged without a registration is repeated on purpose until a registration is recorded.

**Security and privacy.** Only totals by state and month are read and stored. The ShopifyQL query needs read_reports and Level 2 protected customer data access, so keep that token separate and in the credential store.

**Limits.** Not tax advice. It does not know physical nexus, local taxes, product taxability or exempt sales, so a state that counts only taxable sales is overstated. It reads complete months, so a crossing is seen up to a month late. Verify every rule row with the state before relying on it; the sample rows are examples.

## Measure it

- Days between crossing a threshold and the accountant hearing
- States crossed and unregistered
- Rule rows older than six months

## Sources

- [Shopify shopifyqlQuery](https://shopify.dev/docs/api/admin-graphql/latest/queries/shopifyqlQuery). Scope, customer data level and response fields.
- [ShopifyQL sales schema](https://shopify.dev/docs/api/shopifyql/latest/schemas/sales_revenue/sales). shipping_region and the sales metrics.
- [Streamlined Sales Tax: remote seller state guidance](https://www.streamlinedsalestax.org/for-businesses/remote-seller-faqs/remote-seller-state-guidance). Figures, order counts and periods by state. General guidance, not law.
- [Shopify Help: US tax liability](https://help.shopify.com/en/manual/taxes/us/us-tax-liability). The built-in 80% monitoring view and what it leaves out.
