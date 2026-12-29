# Customer renewal radar

Watches the last day on which each customer can still leave, scores the risk from usage, tickets and unpaid invoices, and starts the renewal work on time.

![Flow of Customer renewal radar: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** renewals, churn, hubspot, stripe, customer-success

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/renewal-radar/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin renewal-radar` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Most renewal reminders count down to the contract end date. The date that decides the renewal is earlier: the last day on which the customer can give notice. A reminder based only on dates also treats a healthy account and one that has stopped using the product in the same way. Usage, open tickets and unpaid invoices sit in three other systems, so nobody sees the trouble until the customer has already decided.

**Who it helps:** Customer success managers, Account managers, Heads of revenue.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Reminders are set by hand for the end date | Each alert counts down to the notice deadline, which is worked out from the contract terms |
| Somebody opens the CRM, analytics, help desk and billing for each account | One line per account lists the risk signs with their numbers |
| Renewals are missing from the forecast until somebody remembers them | A renewal deal and a dated task are created at the first alert |
| Leadership hears about a lost account afterwards | High-risk renewals due within 60 days are put to a manager, who can assign a sponsor |

## How it works

**Trigger.** Every day at 06:00. An account is mentioned again only when it reaches the next milestone, its risk rises to high, or it has been lapsed for another week.

1. **Every morning** (trigger). Finds companies whose contract ends soon or ended recently.
2. **Collect evidence** (fetch). Reads active users from the product database, open tickets and renewal deals from HubSpot, and open invoices from Stripe.
3. **Score the risk** (logic). Gives points for each risk sign and keeps the reason with the number behind it.
4. **Choose what is new** (decision). Compares the notice deadline with the milestones and with earlier alerts. A missed day is caught up with one alert.
5. **Start the renewal** (action). Creates the missing renewal deal, a task for the owner and one Slack message per owner.
6. **Remember and report** (store). Saves which milestone was announced. On Mondays the manager gets totals by risk.
7. **Ask for a sponsor** (human). Shows high-risk renewals within 60 days. Yes creates sponsor tasks, no is remembered, and silence is asked again the next day.

### Decision rules

- The decision date is the end date less the notice period if the contract renews by itself, otherwise the end date. A missing notice period counts as 60 days and is pointed out.
- Usage: 4 points if nobody was active in 28 days, 3 if active users fell by 30% or more against the 28 days before, 1 for a fall of 15% or more, and 1 if there is no data. Using less than half of the paid seats adds 2.
- Support and billing: 2 points for an urgent open ticket, 1 for a ticket open over 14 days, 1 for an overdue invoice and 2 when it is over 30 days late.
- 5 points or more is high risk and 2 to 4 is medium. One sign alone never makes an account high risk.
- Alerts go out at 90, 60, 30, 14 and 7 days. High-risk accounts are also announced at 180 and 120 days.
- A renewal deal won within 180 days before the end date stops the countdown and asks for the new end date.
- After the deadline, a contract that renews by itself is reported once. One that does not has lapsed, and is reported every 7 days.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `accounts` | array of {id, name, ownerId, endDate, noticeDays, autoRenews, value, seats, usage, tickets, unpaidSince, renewal, last} | HubSpot, Postgres and Stripe | yes | Contracts that end from 60 days ago to 270 days ahead |
| `owners` | array of {id, name} | HubSpot owners | yes | Only active owners. Accounts of people who left go to the manager |
| `rules` | object | Settings | yes | Milestones, risk limits and the weekday of the summary |
| `now` | time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `accounts` | array | Audit | Risk points with reasons, decision date and chosen action for every account |
| `newDeals` | array | HubSpot | Renewals that have no open deal |
| `tasks` | array | HubSpot | Due in two days, or today in the last week |
| `messages` | array | Slack | One per owner, and one for accounts without an owner |
| `sponsor` | {text, accounts} | Manager approval | High-risk renewals inside 60 days |
| `summary` | text or null | Slack | Mondays only |
| `saves` | array | Postgres | Stops repeated alerts |

### Example

Monday run: one account at high risk, one lapsed, one renewed but not updated.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-02T06:00:00.000Z",
  "owners": [
    {
      "id": "101",
      "name": "Amina Otieno"
    },
    {
      "id": "102",
      "name": "Brian Mwangi"
    }
  ],
  "accounts": [
    {
      "id": "503",
      "name": "Baraka Clinics",
      "ownerId": "999",
      "endDate": "2026-02-20",
      "noticeDays": null,
      "autoRenews": false,
      "value": 12500,
      "seats": 10,
      "usage": {
        "now": 9,
        "before": 10
      },
      "tickets": [],
      "unpaidSince": [
        "2026-01-10"
      ],
      "renewal": {
        "open": true,
        "wonOn": null
      },
      "last": {
        "milestone": 0,
        "level": "medium",
        "alertedOn": "2026-02-21",
        "sponsor": null
      }
    },
    {
      "id": "502",
      "name": "Kilele Tours",
      "ownerId": "102",
      "endDate": "2026-04-15",
      "noticeDays": null,
      "autoRenews": false,
      "value": 20000,
      "seats": 25,
      "usage": {
        "now": 22,
        "before": 20
      },
      "tickets": [],
      "unpaidSince": [],
      "renewal": {
        "open": true,
        "wonOn": null
      },
      "last": {
        "milestone": 60,
        "level": "low",
        "alertedOn": "2026-02-14",
        "sponsor": null
      }
    },
    {
      "id": "504",
      "name": "Tamu Retail",
... 93 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "accounts": [
    {
      "id": "503",
      "name": "Baraka Clinics",
      "stage": "lapsed",
      "level": "medium",
      "points": 2,
      "reasons": [
        "invoice 51 days overdue"
      ],
      "decisionDate": "2026-02-20",
      "daysLeft": -10,
      "milestone": 0,
      "action": "lapsed"
    },
    {
      "id": "504",
      "name": "Tamu Retail",
      "stage": "renewed",
      "level": "low",
      "points": 0,
      "reasons": [],
      "decisionDate": "2026-04-01",
      "daysLeft": 30,
      "milestone": -1,
      "action": "renewed"
    },
    {
      "id": "502",
      "name": "Kilele Tours",
      "stage": "open",
      "level": "low",
      "points": 0,
      "reasons": [],
      "decisionDate": "2026-04-15",
      "daysLeft": 44,
      "milestone": 60,
      "action": "none"
    },
    {
      "id": "501",
      "name": "Umoja & Sons",
      "stage": "open",
      "level": "high",
      "points": 7,
      "reasons": [
        "active users down 44% (25 to 14)",
        "14 of 40 seats used",
        "1 urgent ticket open"
... 111 more lines in cases.json
```

</details>

## Set it up

1. Add company properties in HubSpot: contract_end_date (date), notice_days (number), auto_renews (checkbox), contract_value (number), contract_seats (number) and stripe_customer_id (text).
2. Create the table: renewal_alerts(company_id text, end_date date, milestone int, level text, alerted_on date, sponsor text, primary key (company_id, end_date)). The usage query expects product_events(company_id text, user_id text, occurred_at timestamptz) with the HubSpot company ID.
3. In Settings, enter the Slack channels, the renewal pipeline and its first stage, and the sponsor's HubSpot owner ID.
4. Connect HubSpot, Stripe, Slack and Postgres. Set the n8n workflow timezone to UTC.
5. For the first week, send the messages to a private channel and check the notice deadlines against ten real contracts.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Find contracts | httpRequest | yes |
| Contract list | code | no |
| Read product usage | postgres | yes |
| Read alert history | postgres | yes |
| List owners | httpRequest | yes |
| One item per account | splitOut | no |
| Find open tickets | httpRequest | yes |
| Find renewal deals | httpRequest | yes |
| One item per billed account | splitOut | no |
| Fetch open invoices | httpRequest | yes |
| Wait for evidence | merge | no |
| Build input | code | no |
| Judge every renewal | code (logic.js) | no |
| One item per missing deal | splitOut | no |
| Create renewal deal | httpRequest | yes |
| One item per task | splitOut | no |
| Create owner task | httpRequest | yes |
| One item per owner | splitOut | no |
| Tell account owners | slack | yes |
| Wait for actions | merge | no |
| Rows to save | code | no |
| Save alert history | postgres | yes |
| Weekly summary due? | if | no |
| Post weekly summary | slack | yes |
| Sponsor needed? | if | no |
| Ask for a sponsor | slack | yes |
| Sponsor agreed? | if | no |
| One item per sponsored account | code | no |
| Create sponsor task | httpRequest | yes |
| Record sponsor decision | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `HUBSPOT_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `STRIPE_API_KEY` in the environment.
Optional settings: `CHANNEL`, `HORIZON_DAYS`, `MANAGER_CHANNEL`, `RENEWAL_PIPELINE`, `RENEWAL_STAGE`, `RULES`, `SPONSOR_OWNER_ID`.

```bash
python3 automations/sales-crm/renewal-radar/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin renewal-radar -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/renewal-radar` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every morning | Scheduler and HubSpot | Schedule and HubSpot |
| Collect evidence | PostgreSQL, HubSpot and Stripe | PostgreSQL, HubSpot and Stripe |
| Score the risk | HTTP to serve.py | Webhooks to serve.py |
| Choose what is new | Router | Paths |
| Start the renewal | HubSpot and Slack | HubSpot and Slack |
| Remember and report | PostgreSQL and Slack | PostgreSQL and Slack |
| Ask for a sponsor | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Contract dates in the CRM are wrong or blank | Companies without an end date are not found. Run a monthly HubSpot list of customers with a blank contract_end_date |
| One of the lookups fails | The run stops before any message. The next run catches up, because milestones are compared with what was announced |
| The run stops after the messages but before the history is saved | The next run repeats those alerts and tasks. A repeated alert is better than a missing one |
| More than 200 contracts in the window | The run stops with an explanation. Shorten the window or add paging |
| The account owner has left | The task is created without an owner and the account is posted to the manager channel |

**Running it twice.** The last milestone for each company and end date is kept in Postgres. Running twice on the same day sends nothing new, except the Monday summary and an unanswered sponsor question. A new end date starts a fresh countdown.

**Security and privacy.** Uses company data, counts of active users and invoice dates. No message to a customer is sent. Give HubSpot access to companies, deals, tickets, tasks and owners only, Stripe a restricted key that can read invoices, and Postgres a role that reads product_events and writes renewal_alerts.

**Limits.** The points are a starting set, not a trained churn model. Compare them with the renewals you lost last year before relying on the levels. The flow does not read contract documents, see a competitor evaluation, or notice that a champion has left.

## Measure it

- Share of renewals with a deal at least 60 days before the decision date
- Renewal rate by risk level
- Days between the first alert and first customer contact
- Lapsed contracts still in use

## Sources

- [Rework: Renewal Timeline and Process, the 90-Day Renewal Playbook](https://resources.rework.com/libraries/post-sale-management/renewal-timeline-process). Milestones from 90 days down to 7, an early start at 180 days for accounts in trouble, and the usual risk signs.
- [n8n template: Monitor contract renewal risk with HubSpot, Asana, Slack, and Gmail](https://n8n.io/workflows/16270). A public flow for the same need. This one adds notice deadlines, memory between runs and billing evidence.
- [HubSpot: Search the CRM](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm.md). BETWEEN filters, association filters, the page size of 200 and the search rate limit.
- [HubSpot: Associate records](https://developers.hubspot.com/docs/api-reference/latest/crm/associations/associate-records/guide.md). Type 341 links a deal to a company and 192 a task to a company.
- [Stripe API: List all invoices](https://docs.stripe.com/api/invoices/list). Filters by customer and status, and the due_date field.
