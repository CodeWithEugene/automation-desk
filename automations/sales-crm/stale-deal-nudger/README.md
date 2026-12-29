# Stale deal reminders

Finds open Pipedrive deals without real customer contact, reminds the rep, then the manager, and closes a deal as lost only when the manager agrees.

![Flow of Stale deal reminders: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** pipedrive, pipeline, follow-up, slack

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/stale-deal-nudger/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin stale-deal-nudger` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Deals go quiet and stay in the pipeline, so the forecast is too high and customers wait for an answer. Pipedrive can colour a deal red after a number of days, but any edit of the deal resets that count, and it ignores what is planned. A rep who changes the amount looks active. A deal with a meeting next week looks dead. After a while nobody looks at the colour.

**Who it helps:** Sales managers, Account executives, Sales operations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The manager reads the whole pipeline before each weekly meeting | Only deals over the limit of their stage appear |
| Any edit makes a deal look active | Only calls, meetings, emails, stage moves and new deals count |
| Every rep gets a long list and ignores it | At most five deals a day, the most valuable and longest quiet first |
| Dead deals stay open for months | After three reminders the manager answers one question: close or keep |

## How it works

**Trigger.** Weekdays at 07:00. Each run reads the reminders that were already sent, so nobody gets the same step twice.

1. **Read deals and history** (trigger). Loads open deals, stage limits, won deals, and three small tabs with reps, reminders and snoozes.
2. **Shortlist** (decision). Keeps deals that are near their limit or past their close date, so few extra requests are needed.
3. **Find the last contact** (fetch). Reads finished activities of each shortlisted deal. Tasks and field edits do not count.
4. **Choose the step** (logic). First reminder, second reminder, manager, or the question to close. Contact starts it again.
5. **Remind** (action). Sends one Slack message per person and creates a task in Pipedrive.
6. **Log** (store). Writes every reminder to the Reminders tab.
7. **Close or keep** (human). The manager answers in Slack. No answer within 5 days counts as keep.
8. **Mark as lost** (action). Reads the deal again and closes it only if it is still open and in the same stage.

### Decision rules

- Last contact is the latest of: deal created, stage changed, email in or out, or a finished call, meeting, email or lunch.
- A deal is quiet when there was no contact for more days than its stage allows. The limit is Pipedrive's own rotting limit, or 14 days when a stage has none.
- A deal with an activity planned in the next 30 days is not quiet. An overdue activity, or one further away, does not protect it.
- A passed close date is reported at most once every 7 days. It never leads to the question to close.
- The second reminder follows after 3 days, the manager after 4 more, and the question to close after 7 more. That gives a rep two weeks.
- A rep gets up to 5 deals a day, ordered by value in one currency times how far the deal is over its limit, counted up to 3 times.
- A rep who is away gets no message. The manager is asked to find cover.
- A snooze lasts at most 30 days. A longer one is ignored and reported, because it would hide a dead deal.
- With at least 10 won deals, a deal that is open more than twice as long as the middle won deal gets a remark.
- The manager gets one question a day, for the deal that has been quiet longest.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `deals` | array of {id, title, value, currency, ownerId, stageId, addedAt, stageChangedAt, lastMailAt, lastContactAt, closeDate, nextActivityDate} | Pipedrive | yes | Only deals that look quiet or late |
| `stages` | array of {id, name, limitDays} | Pipedrive | yes | limitDays is the rotting limit or null |
| `reps` | array of {ownerId, name, slackId, managerSlackId, awayUntil} | Reps tab | yes | Who to remind |
| `nudges` | array of {loggedAt, dealId, kind, step, outcome} | Reminders tab | yes | Earlier reminders |
| `snoozes` | array of {dealId, until} | Snooze tab | yes | Deals that a rep paused, with a date |
| `wonDays` | array of numbers | Pipedrive | yes | Days from creation to won for up to 200 won deals |
| `settings` | object | Settings | yes | Limits, gaps between reminders and exchange rates |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `messages` | array of {slackId, text} | Slack | One message per person |
| `tasks` | array | Pipedrive activities | One task with the first reminder of a quiet deal |
| `log` | array | Reminders tab | What was sent |
| `close` | object or null | Manager in Slack | The one deal to close or keep |
| `opsMessage` | text or null | Slack | Missing reps, missing rates and snoozes that are too long |

### Example

Two reminders for one rep, and the manager is asked about a third deal.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-14T05:00:00.000Z",
  "stages": [
    {
      "id": 1,
      "name": "Qualified",
      "limitDays": 10
    },
    {
      "id": 2,
      "name": "Proposal",
      "limitDays": null
    }
  ],
  "deals": [
    {
      "id": 501,
      "title": "Umoja <pilot>",
      "value": 12000,
      "currency": "USD",
      "ownerId": 7,
      "stageId": 1,
      "addedAt": "2026-11-01T08:00:00Z",
      "stageChangedAt": "2026-11-20T08:00:00Z",
      "lastMailAt": "2026-11-24T09:00:00Z",
      "closeDate": null,
      "nextActivityDate": null,
      "lastContactAt": "2026-11-30T09:00:00Z"
    },
    {
      "id": 502,
      "title": "Jenga renewal",
      "value": 900000,
      "currency": "KES",
      "ownerId": 7,
      "stageId": 2,
      "addedAt": "2026-10-01T08:00:00Z",
      "stageChangedAt": "2026-11-10T08:00:00Z",
      "lastMailAt": null,
      "closeDate": null,
      "nextActivityDate": null,
      "lastContactAt": null
    },
    {
      "id": 504,
      "title": "Baraka rollout",
      "value": 8000,
      "currency": "USD",
      "ownerId": 8,
      "stageId": 2,
      "addedAt": "2026-08-01T08:00:00Z",
      "stageChangedAt": "2026-10-01T08:00:00Z",
      "lastMailAt": null,
      "closeDate": null,
      "nextActivityDate": null,
      "lastContactAt": null
    }
  ],
  "listCut": false,
  "settings": {
    "webUrl": "https://example.pipedrive.com",
    "pageSize": 500,
    "utcOffsetMinutes": 180,
    "defaultLimitDays": 14,
    "parkDays": 30,
    "gapDays": [
      3,
      4,
      7,
      7
... 69 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "messages": [
    {
      "slackId": "U0AMINA",
      "text": "Hello Amina, 2 deals need a next step.\n*First reminder*\n- <https://example.pipedrive.com/deal/501|Umoja &lt;pilot&gt;> (USD 12,000): no customer contact for 14 days (limit 10 in Qualified); nothing is planned\n*Second reminder, your manager sees these next*\n- <https://example.pipedrive.com/deal/502|Jenga renewal> (KES 900,000): no customer contact for 34 days (limit 14 in Proposal); nothing is planned\nContact the customer, plan an activity, or add the deal to the Snooze tab with a reason."
    }
  ],
  "tasks": [
    {
      "dealId": 501,
      "ownerId": 7,
      "subject": "Plan the next step for Umoja <pilot>",
      "note": "no customer contact for 14 days (limit 10 in Qualified); nothing is planned",
      "dueDate": "2026-12-14"
    }
  ],
  "log": [
    {
      "loggedAt": "2026-12-14T05:00:00.000Z",
      "dealId": 502,
      "kind": "quiet",
      "step": 2,
      "ownerId": 7,
      "outcome": "sent"
    },
    {
      "loggedAt": "2026-12-14T05:00:00.000Z",
      "dealId": 501,
      "kind": "quiet",
      "step": 1,
      "ownerId": 7,
      "outcome": "sent"
    }
  ],
  "close": {
    "dealId": 504,
    "ownerId": 8,
    "title": "Baraka rollout",
    "stageChangedAt": "2026-10-01T08:00:00Z",
    "managerSlackId": "U0BOSS",
    "repSlackId": "U0BRIAN",
    "question": "Close this deal as lost? Brian and you were reminded, and nothing happened.\n- <https://example.pipedrive.com/deal/504|Baraka rollout> (USD 8,000): no customer contact for 74 days (limit 14 in Proposal); nothing is planned"
  },
  "opsMessage": null
}
```

</details>

## Set it up

1. Create a Google Sheet with the tabs Reps (ownerId, name, slackId, managerSlackId, awayUntil), Reminders (loggedAt, dealId, kind, step, ownerId, outcome) and Snooze (dealId, until, reason). Format dates as plain text, for example 2027-01-15.
2. In Pipedrive switch on rotting for each stage and set the days. Start from how long won deals stay there.
3. Create a header credential with the name x-api-token and your Pipedrive API token as the value.
4. Connect Slack. The app needs permission to write to people directly.
5. Fill in the sheet ID, your Pipedrive address, the time difference to UTC in minutes and the exchange rates.
6. For the first week put your own Slack ID in every row of Reps, and read what would have been sent.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Read reps | googleSheets | yes |
| Read reminders | googleSheets | yes |
| Read snoozes | googleSheets | yes |
| Get open deals | httpRequest | yes |
| Get stages | httpRequest | yes |
| Get won deals | httpRequest | yes |
| Wait for all reads | merge | no |
| Shortlist | code | no |
| Any quiet or late deals? | if | no |
| One item per deal | splitOut | no |
| Get finished activities | httpRequest | yes |
| Build input | code | no |
| Decide reminders | code (logic.js) | no |
| Messages | code | no |
| Send reminder | slack | yes |
| Tasks | code | no |
| Create task | httpRequest | yes |
| Reminder rows | code | no |
| Log reminders | googleSheets | yes |
| Anything for operations? | if | no |
| Tell operations | slack | yes |
| A deal to close? | if | no |
| Log question | googleSheets | yes |
| Ask manager | slack | yes |
| Close it? | if | no |
| Log kept | googleSheets | yes |
| Tell the rep it stays | slack | yes |
| Read deal again | httpRequest | yes |
| Still open and unmoved? | if | no |
| Mark as lost | httpRequest | yes |
| Log closed | googleSheets | yes |
| Tell the rep | slack | yes |
| Say it moved | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `PIPEDRIVE_API_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CONTACT_TYPES`, `MAX_CHECKS`, `OPS_CHANNEL`, `RULES`, `SHEET_ID`.

```bash
python3 automations/sales-crm/stale-deal-nudger/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin stale-deal-nudger -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/stale-deal-nudger` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read deals and history | Scheduler and Pipedrive CRM | Schedule by Zapier and Pipedrive |
| Shortlist | Filter | Filter by Zapier |
| Find the last contact | Pipedrive CRM | Webhooks by Zapier |
| Choose the step | HTTP to serve.py | Webhooks to serve.py |
| Remind | Slack and Pipedrive CRM | Slack and Pipedrive |
| Log | Google Sheets | Google Sheets |
| Close or keep | Slack and Webhooks | Human in the Loop |
| Mark as lost | Pipedrive CRM | Pipedrive |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Pipedrive or Google does not answer | The run stops before any message is sent, and the next run starts again |
| The run stops between a message and the log | The same reminder may be sent twice. It is never skipped |
| A deal changes while the manager decides | It is read again first. If it moved, it stays open and the manager is told |
| A deal owner is not on the Reps tab | The deal numbers go to the operations channel |
| A currency has no rate | The deal is ranked last and the missing rate is reported |

**Running it twice.** The Reminders tab holds the step of every deal. A second run on the same day finds the entry and waits for the next gap. The question is logged before it is asked.

**Security and privacy.** The API token can see all deals, so use a separate Pipedrive user for it. Messages carry deal names and amounts and go only to the owner and the manager. Limit who can edit the Reps tab, because it decides who receives them.

**Limits.** Checks up to 500 open deals, the ones updated longest ago first, and up to 100 of them in detail. Emails count only if they are synced to Pipedrive. Calls outside Pipedrive are invisible until somebody logs them. Exchange rates are typed in and only affect the order.

## Measure it

- Open deals over their limit
- Days from first reminder to contact
- Deals closed after the question
- Reminders per rep per day

## Sources

- [Pipedrive: the rotting feature](https://support.pipedrive.com/en/article/the-rotting-feature.md). How teams do it today. The count restarts with any update of the deal and ignores the next activity date.
- [Pipedrive API v2](https://developers.pipedrive.com/docs/api/v1/openapi-v2.yaml). Deals, stages and activities: fields, filters, sorting and page size.
