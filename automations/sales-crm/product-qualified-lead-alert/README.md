# Product qualified lead alerts with follow-up

Scores each customer domain on real product use each weekday, gives the right person a task with the reasons, stays quiet about accounts already raised, and escalates follow-ups nobody did.

![Flow of Product qualified lead alerts with follow-up: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** plg, sales, posthog, hubspot, lead-scoring

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/product-qualified-lead-alert/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin product-qualified-lead-alert` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Product-led companies see who is ready to buy in their usage data, but sales does not look there. The first alert that gets built fires on single events and on personal email addresses, repeats every day, lands on accounts that already have an open deal, and nobody checks whether anyone called. Reps mute it.

**Who it helps:** Product-led B2B software companies, Revenue operations, Sales and customer success teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A rep hears about a fast-growing account weeks later | A task reaches the owner the next weekday morning |
| Alerts fire for every event and every personal address | Accounts are scored by domain, with a minimum of two active people |
| The same account is raised again and again | An account is quiet for 14 days unless its score jumps |
| Nobody knows whether the alert was followed up | An open task is escalated to the sales lead once after 3 days |

## How it works

**Trigger.** Weekdays at 07:00.

1. **Weekday schedule** (trigger). Starts the run.
2. **Query usage** (fetch). One HogQL query groups 14 days of events by email domain.
3. **Add CRM context** (fetch). Reads companies, their deals, owners, the alert log and earlier task status.
4. **Score accounts** (logic). Named points, routing by deal and customer stage, cooldown and rep load.
5. **Check freshness** (decision). Stops and says so when tracking has gone quiet.
6. **Create tasks** (action). Makes a task linked to the company and logs its ID.
7. **Post notes** (action). Tells deal owners about their accounts and flags unknown companies.
8. **Escalate** (action). Sends overdue follow-ups to the sales lead once.

### Decision rules

- Points: 35 for 8 or more active people or 25 for 3 to 7; 15 for growth of half again and at least 2 people; 15 for 2 or more invitations; 15 for an integration; 20 for hitting a limit; 10 for 2 or more pricing visits; 10 for 20 to 2000 employees.
- An account qualifies at 50 points with at least 2 active people. Free mail and your own domains are excluded.
- At 70 points the task is high priority and due at once, otherwise due the next day.
- An account raised in the last 14 days stays quiet unless its score rose by 20.
- An open deal means a note to its owner, not a new task. A customer is raised only on a limit hit or growth, to customer success.
- Without an active owner the task goes to the rep with the fewest recent tasks, at most 5 per rep a run.
- A task still open 3 days after it was made is escalated once.
- If the newest usage is more than 24 hours old, nothing is raised and the lead is told.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `usage` | array of {domain, active7, prev7, invites, integrations, limits, pricing, lastUser, lastSeen} | PostHog HogQL query | yes |  |
| `companies and deals` | arrays | HubSpot | no | A domain without a company is flagged |
| `owners` | array of {id, name, active} | HubSpot | yes |  |
| `ledger` | array of {domain, action, score, ownerId, taskId, at} | Google Sheet | yes |  |
| `tasks` | array of {id, status} | HubSpot | no |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `tasks` | array | HubSpot | New business to the company owner, expansion to customer success |
| `dealNotes` | array | Slack | Accounts with an open deal |
| `unknown` | array | Slack | Qualified domains missing from the CRM |
| `escalations` | array | Sales lead | Tasks left open |

### Example

recorded run: new, expansion, open deal, stranger and an overdue task.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-28T07:00:00.000Z",
  "truncated": false,
  "usage": [
    {
      "domain": "acme.example.com",
      "active7": 9,
      "prev7": 4,
      "invites": 3,
      "integrations": 1,
      "limits": 0,
      "pricing": 0,
      "lastUser": "ana@acme.example.com",
      "lastSeen": "2026-12-28T06:00:00.000000Z"
    },
    {
      "domain": "globex.example.com",
      "active7": 4,
      "prev7": 4,
      "invites": 0,
      "integrations": 0,
      "limits": 1,
      "pricing": 3,
      "lastUser": "ana@globex.example.com",
      "lastSeen": "2026-12-28T06:00:00.000000Z"
    },
    {
      "domain": "initech.example.com",
      "active7": 5,
      "prev7": 2,
      "invites": 2,
      "integrations": 0,
      "limits": 0,
      "pricing": 0,
      "lastUser": "ana@initech.example.com",
      "lastSeen": "2026-12-28T06:00:00.000000Z"
    },
    {
      "domain": "umbrella.example.com",
      "active7": 3,
      "prev7": 3,
      "invites": 2,
      "integrations": 0,
      "limits": 0,
      "pricing": 2,
      "lastUser": "ana@umbrella.example.com",
      "lastSeen": "2026-12-28T06:00:00.000000Z"
    },
    {
      "domain": "gmail.com",
      "active7": 40,
      "prev7": 30,
      "invites": 5,
      "integrations": 1,
      "limits": 1,
      "pricing": 9,
      "lastUser": "ana@gmail.com",
      "lastSeen": "2026-12-28T06:00:00.000000Z"
    }
  ],
  "companies": [
    {
      "id": "11",
      "name": "Acme",
      "domain": "acme.example.com",
      "stage": "lead",
      "ownerId": null,
      "employees": 120
    },
    {
... 83 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "ok",
  "tasks": [
    {
      "domain": "acme.example.com",
      "companyId": "11",
      "kind": "new",
      "ownerId": "102",
      "ownerName": "Sam Okafor",
      "score": 90,
      "priority": "HIGH",
      "dueAt": "2026-12-28T07:00:00.000Z",
      "subject": "Product qualified: Acme (score 90)",
      "body": "9 people active this week, up from 4 people the week before, 3 invitations sent, connected an integration, 120 employees. Last active user: ana@acme.example.com."
    },
    {
      "domain": "globex.example.com",
      "companyId": "12",
      "kind": "expansion",
      "ownerId": "201",
      "ownerName": "Noor Haddad",
      "score": 65,
      "priority": "MEDIUM",
      "dueAt": "2026-12-29T07:00:00.000Z",
      "subject": "Expansion: Globex (score 65)",
      "body": "4 people active this week, hit a plan limit, 3 visits to pricing, 400 employees. Last active user: ana@globex.example.com."
    }
  ],
  "dealNotes": [
    {
      "domain": "initech.example.com",
      "score": 65,
      "text": "Dana Reyes: usage is up on your open deal Initech rollout. Initech, score 65. 5 people active this week, up from 2 people the week before, 2 invitations sent, 50 employees. Last active user: ana@initech.example.com."
    }
  ],
  "unknown": [
    {
      "domain": "umbrella.example.com",
      "score": 50,
      "text": "Not in the CRM: umbrella.example.com, score 50. 3 people active this week, 2 invitations sent, 2 visits to pricing. Last active user: ana@umbrella.example.com. Create the company if it fits."
    }
  ],
  "escalations": [
    {
      "domain": "hooli.example.com",
      "taskId": "9001",
      "ownerId": "101",
      "score": 60,
      "text": "Still open after 6 days: the follow-up for hooli.example.com (score 60), owner Dana Reyes."
    }
... 22 more lines in cases.json
```

</details>

## Set it up

1. Send events named user invited, integration connected and usage limit reached to PostHog with the person's email, or edit the query.
2. Create a Google Sheet tab named Alerts with columns domain, action, score, ownerId, taskId, at.
3. Connect the PostHog key as an Authorization header, and HubSpot, Sheets and Slack.
4. Set project, channels, rep owner IDs, the customer success owner ID and your own domain in Settings.
5. Run for two weeks in a test channel and tune the weights in the logic.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Weekday mornings | scheduleTrigger | no |
| Settings | set | no |
| Query product usage | httpRequest | yes |
| Usage rows | code | no |
| Search companies | httpRequest | yes |
| Company ids | code | no |
| Link deals | httpRequest | yes |
| Deal ids | code | no |
| Read deals | httpRequest | yes |
| List owners | httpRequest | yes |
| Read alert log | googleSheets | yes |
| Earlier task ids | code | no |
| Check earlier tasks | httpRequest | yes |
| Build input | code | no |
| Score accounts | code (logic.js) | no |
| Usage fresh? | if | no |
| Report broken tracking | slack | yes |
| Post summary | slack | yes |
| One task per account | splitOut | no |
| Create follow-up task | httpRequest | yes |
| Task log rows | code | no |
| Log tasks | googleSheets | yes |
| One note per open deal | splitOut | no |
| Tell the deal owner | slack | yes |
| One note per unknown company | splitOut | no |
| Flag missing company | slack | yes |
| One row per note | splitOut | no |
| Log notes | googleSheets | yes |
| One item per overdue task | splitOut | no |
| Tell the sales lead | slack | yes |
| Escalation rows | code | no |
| Log escalations | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_ACCESS_TOKEN`, `POSTHOG_API_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `COOLDOWN_DAYS`, `ESCALATE_DAYS`, `EXCLUDED_DOMAINS`, `HOT_SCORE`, `LEAD_CHANNEL`, `MAX_PER_REP`, `MIN_ACTIVE`, `MIN_SCORE`, `POSTHOG_HOST`, `POSTHOG_PROJECT`, `REPS`, `RESCORE_JUMP`, `SALES_CHANNEL`, `SHEET_ID`, `STALE_HOURS`, `SUCCESS_OWNER`.

```bash
python3 automations/sales-crm/product-qualified-lead-alert/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin product-qualified-lead-alert -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/product-qualified-lead-alert` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekday schedule | Scheduler | Schedule by Zapier |
| Query usage | HTTP | Webhooks by Zapier |
| Add CRM context | HubSpot, Google Sheets | HubSpot, Google Sheets |
| Score accounts | HTTP to serve.py | Webhooks to serve.py |
| Check freshness | Router | Paths |
| Create tasks | HubSpot | HubSpot |
| Post notes | Slack | Slack |
| Escalate | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Event tracking breaks | The run reports stale data instead of an empty list |
| Two company records share a domain | The customer record is used, then an owned one, then the oldest |
| A HubSpot search or batch read fails | The run continues with what it has, so accounts may look unknown. Check the Slack notes before creating companies |
| All reps are at their cap | The account is listed as waiting and scored again next run |

**Running it twice.** Each task is logged with its ID and starts the cooldown. A run that stops between creating tasks and writing the log can create those tasks again.

**Security and privacy.** The PostHog key needs query read only. The HubSpot app needs to read companies, deals and owners and to write tasks. Email addresses of users reach Slack and HubSpot.

**Limits.** The query returns the 100 domains with most active users, and says when it hits that. The weights are a starting point, not a validated model. Compare them with won and lost deals. Subsidiaries on other domains are separate accounts. Deals beyond the first 100 linked ones are not read.

## Measure it

- Share of alerts followed up within 3 days
- Meetings per alert
- Win rate of flagged against unflagged accounts
- Alerts marked not useful

## Sources

- [PostHog query API](https://posthog.com/docs/api/queries). HogQL over HTTP, row and rate limits.
- [HubSpot CRM search](https://developers.hubspot.com/docs/api-reference/search/guide). Company search by domain.
- [HubSpot associations](https://developers.hubspot.com/docs/api-reference/crm-associations-v4/guide). Batch read, and the task to company type.
- [HubSpot tasks](https://developers.hubspot.com/docs/api-reference/crm-tasks-v3/guide). Task properties.
- [RudderStack: building PQLs that convert](https://www.rudderstack.com/blog/build-pqls-that-convert/). How teams do it today: explicit rules, cooldowns and deduplication to stop alert noise.
