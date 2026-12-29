# Churn risk from support tickets

Scores every account weekly from its ticket history, quotes the words that show intent to leave, alerts the owner and tells the lead when nobody acts.

![Flow of Churn risk from support tickets: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** churn, customer-success, zendesk, account-health

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/churn-risk-from-support/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin churn-risk-from-support` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

The warning signs before a lost renewal are often in the support queue: a jump in tickets, reopened problems, bad ratings, or a sentence about leaving inside a billing question. The account owner rarely reads the queue, and a score that fires every week for the same account soon gets ignored.

**Who it helps:** Customer success managers, Support leads at B2B software companies.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody has to read every account's tickets | A weekly run compares each account with its own earlier period |
| A threat to cancel is buried in a ticket | It is quoted to the account owner word for word |
| The same account is flagged every week | A repeat alert needs a clearly worse score or three weeks of quiet |
| Flags are ignored without anyone noticing | An unacknowledged flag goes to the team lead once |

## How it works

**Trigger.** Mondays at 07:00.

1. **Weekly schedule** (trigger). Reads the account list and earlier flags.
2. **Export tickets** (fetch). Eight weeks of tickets for known organisations.
3. **Count reopens** (fetch). Ticket metrics for up to five recent tickets per account.
4. **Read for intent to leave** (ai). Claude reports cancellation or competitor talk with an exact quote.
5. **Score accounts** (logic). Adds points, weighs renewal, checks quotes and past flags.
6. **Alert the owner** (action). Email, follow-up ticket and channel message.
7. **Escalate ignored flags** (human). Tells the lead when nobody acknowledged.
8. **Remember** (store). Appends flags and a run summary.

### Decision rules

- Volume: at least 3 tickets in 28 days and at least twice the 28 days before, 25 points.
- Silence: no tickets after 5 or more in the period before, 20 points, only when the export was complete.
- Two or more reopened tickets, 20 points. Each bad rating 15 points, at most 30.
- A high or urgent ticket still open after more than 7 days, 15 points.
- A quoted threat to leave, 35 points. A quoted mention of another supplier, 20 points.
- Renewal within 90 days multiplies the total by 1.5, capped at 100.
- 50 or more is high, 25 or more is watch.
- An account flagged in the last 21 days is alerted again only if the score rose by 15.
- A high flag not acknowledged after 7 days is escalated once while the account is not healthy.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `accounts` | array of {orgId, name, arr, renewalDate, owner} | Accounts tab | yes |  |
| `tickets` | array of {id, orgId, createdAt, priority, status, csat, reopens, text} | Zendesk export and ticket metrics | yes |  |
| `readings` | array of {orgId, signals or error} | Claude | yes |  |
| `flags` | array of {orgId, flaggedAt, score, tier, acknowledgedAt} | Flags tab | no |  |
| `truncated` | boolean | Zendesk export | yes |  |
| `settings` | object | Settings | yes |  |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `alerts` | array | Gmail, Zendesk and Slack |  |
| `escalations` | array | Slack |  |
| `digest` | text | Slack |  |
| `record` | array | Flags tab |  |
| `scores` | array | Review |  |
| `summary` | object | Runs tab |  |

### Example

recorded week.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T07:00:00.000Z",
  "truncated": false,
  "accounts": [
    {
      "orgId": 1,
      "name": "Acme Example",
      "arr": 24000,
      "renewalDate": "2027-02-01",
      "owner": "kim@example.com"
    },
    {
      "orgId": 2,
      "name": "Borealis Example",
      "arr": 9000,
      "renewalDate": null,
      "owner": "kim@example.com"
    }
  ],
  "tickets": [
    {
      "id": 1,
      "orgId": 1,
      "createdAt": "2026-12-27T07:00:00Z",
      "priority": "normal",
      "status": "solved",
      "csat": "bad",
      "text": "Export is slow\nPlease help.",
      "reopens": 1
    },
    {
      "id": 2,
      "orgId": 1,
      "createdAt": "2026-12-24T07:00:00Z",
      "priority": "normal",
      "status": "solved",
      "csat": "offered",
      "text": "Export is slow\nPlease help.",
      "reopens": 2
    },
    {
      "id": 3,
      "orgId": 1,
      "createdAt": "2026-12-20T07:00:00Z",
      "priority": "normal",
      "status": "solved",
      "csat": "offered",
      "text": "Export is slow\nIf this continues we may not renew next year.",
      "reopens": 0
    },
    {
      "id": 4,
      "orgId": 1,
      "createdAt": "2026-11-19T07:00:00Z",
      "priority": "normal",
      "status": "solved",
      "csat": "offered",
      "text": "Export is slow\nPlease help.",
      "reopens": null
    }
  ],
  "readings": [
    {
      "orgId": 1,
      "signals": [
        {
          "kind": "cancel",
          "ticketId": 3,
          "quote": "we may not renew next year"
        }
... 23 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "alerts": [
    {
      "orgId": 1,
      "name": "Acme Example",
      "owner": "kim@example.com",
      "score": 100,
      "subject": "Churn risk: Acme Example (100)",
      "body": "Acme Example (score 100, ARR 24000): 3 tickets in 28 days, 1 in the period before; 2 tickets were reopened; 1 bad satisfaction rating(s); talks about leaving in ticket 3: \"we may not renew next year\"; renews in 34 days\n\nPlease talk to them this week, then put a date in acknowledgedAt on the Flags tab."
    }
  ],
  "escalations": [],
  "record": [
    {
      "orgId": 1,
      "flaggedAt": "2026-12-29T07:00:00.000Z",
      "score": 100,
      "tier": "high"
    }
  ],
  "digest": "",
  "scores": [
    {
      "orgId": 1,
      "score": 100,
      "tier": "high"
    },
    {
      "orgId": 2,
      "score": 0,
      "tier": "healthy"
    }
  ],
  "summary": {
    "loggedAt": "2026-12-29T07:00:00.000Z",
    "accounts": 2,
    "high": 1,
    "watch": 0,
    "alerted": 1,
    "incomplete": "no"
  }
}
```

</details>

## The AI step

Finds statements about leaving or about another supplier in a customer's own words.

**Guardrail:** A signal counts only if its quote of 15 characters or more is found in that ticket. It cannot lower a score, and a failed reading puts the account on the watch list.

## Set it up

1. Create a Google Sheet with tabs Accounts (orgId, name, arr, renewalDate, owner), Flags (orgId, flaggedAt, score, tier, acknowledgedAt) and Runs (loggedAt, accounts, high, watch, alerted, incomplete).
2. Connect Zendesk, Gmail, Slack and Anthropic and set the channels.
3. Run it for a month and compare the list with what your account owners would have said.

### n8n

The workflow has 26 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Read accounts | googleSheets | yes |
| Read flag history | googleSheets | yes |
| Choose window | code | no |
| Search tickets | httpRequest | yes |
| Shortlist accounts | code | no |
| Anything new to read? | if | no |
| List tickets to check | code | no |
| Fetch ticket metrics | httpRequest | yes |
| Gather text by account | code | no |
| Read for warning signs request | httpRequest | yes |
| Read for warning signs | code | no |
| Build input | code | no |
| Score accounts | code (logic.js) | no |
| One per high risk account | splitOut | no |
| Email account owner | gmail | yes |
| Open follow-up ticket | httpRequest | yes |
| Alert customer success | slack | yes |
| Anything to watch? | if | no |
| Post watch list | slack | yes |
| One per ignored flag | splitOut | no |
| Tell the team lead | slack | yes |
| One row per flag | splitOut | no |
| Record flags | googleSheets | yes |
| Log the run | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_USER` in the environment.
Optional settings: `ACK_DAYS`, `CS_CHANNEL`, `HIGH_SCORE`, `LEAD_CHANNEL`, `MAX_TICKETS_PER_ACCOUNT`, `QUIET_DAYS`, `RENEWAL_DAYS`, `SHEET_ID`, `STUCK_DAYS`, `WATCH_SCORE`, `WINDOW_DAYS`, `WORSE_BY`, `ZENDESK_URL`.

```bash
python3 automations/customer-support/churn-risk-from-support/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin churn-risk-from-support -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/churn-risk-from-support` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekly schedule | Scheduler | Schedule by Zapier |
| Export tickets | Zendesk | Zendesk |
| Count reopens | Zendesk | Zendesk |
| Read for intent to leave | Anthropic Claude | Anthropic |
| Score accounts | HTTP to serve.py | Webhooks to serve.py |
| Alert the owner | Gmail, Zendesk, Slack | Gmail, Zendesk, Slack |
| Escalate ignored flags | Slack | Slack |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude fails or refuses for an account | The account goes on the watch list with a note to read it by hand |
| More than 1000 tickets in eight weeks | The run log says incomplete and silence is not scored. Page through the export for large queues |
| A Zendesk call fails | The run stops and nothing is recorded. Run it again |
| An account has no organisation in Zendesk | Its tickets are not counted. Keep orgId filled in |

**Running it twice.** Flags are read first. Running twice in a week does not repeat alerts for the same score, but the watch list is posted again.

**Security and privacy.** Ticket subjects and first messages go to Claude. Check that your customer contracts allow it. Scores are about accounts, not people, and no customer is contacted.

**Limits.** The points are a starting rule, not a trained model. Compare them with the accounts you actually lost and change them. Only the first message of a ticket is read.

## Measure it

- Share of lost accounts that were flagged 60 days earlier
- Flags acknowledged within 7 days
- False alarms per month

## Sources

- [Support signals that predict churn](https://resources.rework.com/libraries/ai-for-customer-service/support-signals-that-predict-churn). Signal families and the advice to compare a model with a simple rule. It gives no universal thresholds; the numbers here are ours.
- [Zendesk Search API](https://developer.zendesk.com/api-reference/ticketing/ticket-management/search/). Export endpoint and result limits.
- [Zendesk search reference](https://support.zendesk.com/hc/en-us/articles/4408886879258). Date query syntax.
- [Zendesk ticket metrics](https://developer.zendesk.com/api-reference/ticketing/tickets/ticket_metrics/). Reopen counts.
- [n8n template: predict churn with HubSpot and Google Sheets](https://n8n.io/workflows/10199). A scoring-only approach to the same question.
