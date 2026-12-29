# Early warning for support deadlines that will be missed

Forecasts every agent's queue each 10 minutes, warns the right person about tickets that will miss their Zendesk SLA, and offers the lead a move to somebody with room.

![Flow of Early warning for support deadlines that will be missed: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** zendesk, sla, workload, escalation, postgres

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/sla-breach-early-warning/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin sla-breach-early-warning` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Zendesk can warn when a ticket has fewer than two hours left. That rule looks at one ticket at a time and runs once an hour. It cannot see that an agent has five tickets due in the same hour, or that the owner went home. So warnings arrive for tickets that are fine, stay silent on the ones that are not, and repeat until people stop reading them.

**Who it helps:** Support team leads, Support operations, Managed service desks.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every ticket under a fixed number of hours raises the same alert | Each queue is worked through in order of deadline and only tickets that will miss are raised |
| A warning goes to an owner who is off shift | The shift roster decides whether the owner or the lead hears it |
| The lead searches for somebody who can take a ticket | The message names a colleague in the same group who can finish it without missing anything of their own |
| Nobody knows whether warnings help | Every warning ends as met, missed or unclear, and misses go on a review list |

## How it works

**Trigger.** Every 10 minutes, day and night. Zendesk already applies business hours when it sets the breach time.

1. **Find running clocks** (fetch). Counts unsolved tickets, then reads each page of 100 with SLA data. Loads the roster and the warnings already given.
2. **Look again** (fetch). Reads each close ticket directly, because Zendesk search can lag by a few minutes and an answered ticket must not raise an alarm.
3. **Forecast queues** (logic). Works through each agent's tickets by earliest deadline, using a handling time for each kind of clock and the end of the shift.
4. **Compare with earlier warnings** (decision). Stays quiet unless a ticket is new or its level went up.
5. **Warn** (action). Agents on shift get one ordered list. Breaches, escalations and tickets nobody can take go to the leads.
6. **Ask before moving** (human). The lead approves all suggested moves at once. After a no, or 10 silent minutes, the team channel is asked for volunteers.
7. **Move the ticket** (action). Checks owner and status again, reassigns with a private note and tells the new owner.
8. **Record the outcome** (store). Closes warnings whose clock stopped, and lists misses for the weekly review.

### Decision rules

- Only active clocks count. A paused clock, such as one on a pending ticket, is ignored.
- An agent's tickets are worked in order of deadline from now, or from the start of the next shift. A ticket is late if it would be done after its deadline or after the shift.
- Less than 15 minutes to spare is tight. Only the agent hears about it.
- A ticket with no owner on the roster is late when fewer than 60 minutes remain.
- A late warning that is still true 20 minutes later is escalated to the lead. The same level is never sent twice for the same deadline.
- A move is suggested only to somebody in the same group and on shift, who can finish the ticket in time without adding a late ticket. The shortest queue wins.
- A ticket that could not be read a second time is still reported and marked, but no move is suggested.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `tickets` | array of {id, subject, assigneeId, groupId, clocks, stale} | Zendesk | yes | New and open tickets with an active SLA clock that ends in the next 4 hours or ended in the last 24. stale means the second look failed |
| `roster` | array of {agentId, name, slackId, groupId, startUtc, endUtc} | Google Sheet | yes | Shifts may cross midnight |
| `open` | array of {ticketId, metric, breachAt, level, warnedAt} | PostgreSQL | no | Warnings that have not ended |
| `complete` | true or false | Collect step | yes | False when the page or ticket limit cut the list |
| `settings` | object | Settings | yes | Handling minutes for each clock, tightMinutes (15), unownedMinutes (60), escalateMinutes (20), maxMoves (5) |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `warnings` | array of {ticketId, metric, breachAt, level, owner} | PostgreSQL | New or raised warnings only. Levels are tight, late, escalated and breached |
| `nudges` | array of {slackId, text} | Slack direct message | One list for each agent on shift |
| `leadMessage` | text or null | Slack |  |
| `moves and moveMessage` | array and text | Slack approval | Ticket and the colleague with room |
| `ended` | array of {ticketId, metric, breachAt, outcome} | PostgreSQL and Google Sheet |  |

### Example

recorded morning: two moves, two nudges, one breach.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T10:00:00.000Z",
  "complete": true,
  "tickets": [
    {
      "id": 108,
      "subject": "Data missing after import",
      "assigneeId": 503,
      "groupId": 71,
      "clocks": [
        {
          "metric": "next_reply_time",
          "breachAt": "2026-03-10T09:50:00.000Z"
        }
      ],
      "stale": false
    },
    {
      "id": 106,
      "subject": "Refund status",
      "assigneeId": 502,
      "groupId": 71,
      "clocks": [
        {
          "metric": "next_reply_time",
          "breachAt": "2026-03-10T10:20:00.000Z"
        }
      ],
      "stale": false
    },
    {
      "id": 102,
      "subject": "Export stops at 1,000 rows",
      "assigneeId": 501,
      "groupId": 71,
      "clocks": [
        {
          "metric": "next_reply_time",
          "breachAt": "2026-03-10T10:30:00.000Z"
        }
      ],
      "stale": false
    },
    {
      "id": 101,
      "subject": "Invoice shows the wrong address",
      "assigneeId": 501,
      "groupId": 71,
      "clocks": [
        {
          "metric": "first_reply_time",
          "breachAt": "2026-03-10T10:40:00.000Z"
        }
      ],
      "stale": false
    },
    {
      "id": 105,
      "subject": "Login code never arrives",
      "assigneeId": null,
      "groupId": 71,
      "clocks": [
        {
          "metric": "first_reply_time",
          "breachAt": "2026-03-10T10:45:00.000Z"
        }
      ],
      "stale": false
    },
    {
... 84 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "warnings": [
    {
      "ticketId": 108,
      "metric": "next_reply_time",
      "breachAt": "2026-03-10T09:50:00.000Z",
      "level": "breached",
      "owner": "Chi"
    },
    {
      "ticketId": 106,
      "metric": "next_reply_time",
      "breachAt": "2026-03-10T10:20:00.000Z",
      "level": "tight",
      "owner": "Ben"
    },
    {
      "ticketId": 105,
      "metric": "first_reply_time",
      "breachAt": "2026-03-10T10:45:00.000Z",
      "level": "late",
      "owner": null
    },
    {
      "ticketId": 103,
      "metric": "total_resolution_time",
      "breachAt": "2026-03-10T11:05:00.000Z",
      "level": "late",
      "owner": "Ada"
    },
    {
      "ticketId": 104,
      "metric": "first_reply_time",
      "breachAt": "2026-03-10T12:00:00.000Z",
      "level": "late",
      "owner": "Chi"
    }
  ],
  "nudges": [
    {
      "slackId": "U0ADA",
      "text": "Ada, these deadlines are close. Take them in this order:\n- <https://example.zendesk.com/agent/tickets/103|#103> Cannot add &lt;new&gt; users: resolution due 11:05 UTC (65 min left). Ada's queue reaches it too late, done about 11:10 UTC."
    },
    {
      "slackId": "U0BEN",
      "text": "Ben, these deadlines are close. Take them in this order:\n- <https://example.zendesk.com/agent/tickets/106|#106> Refund status: next reply due 10:20 UTC (20 min left). Ben has 10 min to spare."
    }
  ],
  "leadMessage": ":red_circle: Already breached:\n- <https://example.zendesk.com/agent/tickets/108|#108> Data missing after import: next reply due 09:50 UTC (10 min ago). Chi owns it.\n:warning: Will breach, and nobody in the group has room:\n- <https://example.zendesk.com/agent/tickets/103|#103> Cannot add &lt;new&gt; users: resolution due 11:05 UTC (65 min left). Ada's queue reaches it too late, done about 11:10 UTC.",
  "moves": [
... 27 more lines in cases.json
```

</details>

## Set it up

1. Run [schema.sql](schema.sql) in PostgreSQL.
2. Create a Google Sheet with two tabs. Roster: agentId, name, slackId, groupId, startUtc, endUtc. Missed: loggedAt, ticketId, metric, breachAt, cause. Format the two time columns as plain text, for example 08:00.
3. Connect Zendesk, Google Sheets, Postgres and Slack. For Python and Rust, ZENDESK_EMAIL_TOKEN is the agent address followed by /token.
4. Open one ticket at /api/v2/tickets/ID?include=slas and check that policy_metrics has breach_at and stage. Then replace handleMinutes with your own median minutes.
5. Set the two Slack channels. For the first week send everything to a test channel and compare with the breaches Zendesk reports.
6. Run the search once and check that each ticket has slas.policy_metrics. Zendesk documents the slas sideload for single tickets and shows it in a search example, but not where it sits in the answer. If it is missing, no ticket is ever reported.

### n8n

The workflow has 37 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 10 minutes | scheduleTrigger | no |
| Settings | set | no |
| Read shift roster | googleSheets | yes |
| Read open warnings | postgres | yes |
| Count open tickets | httpRequest | yes |
| List pages | code | no |
| Fetch tickets with clocks | httpRequest | yes |
| Gather | merge | no |
| Pick close deadlines | code | no |
| Any close? | if | no |
| One item per ticket | splitOut | no |
| Read ticket now | httpRequest | yes |
| Build input | code | no |
| Forecast queues | code (logic.js) | no |
| Warnings over? | if | no |
| Something new? | if | no |
| Save warnings | postgres | yes |
| One item per agent | code | no |
| Message agent | slack | yes |
| Lead needed? | if | no |
| Tell leads | slack | yes |
| Moves to suggest? | if | no |
| Ask lead to move | slack | yes |
| Move them? | if | no |
| Ask for volunteers | slack | yes |
| One item per move | code | no |
| Recheck owner | httpRequest | yes |
| Settle moves | code | no |
| Unchanged? | if | no |
| Reassign ticket | httpRequest | yes |
| List done moves | code | no |
| Tell new owner | slack | yes |
| Report skipped move | slack | yes |
| Save outcomes | postgres | yes |
| Any missed? | if | no |
| List misses | code | no |
| Add to review list | googleSheets | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `ESCALATE_MINUTES`, `HANDLE_MINUTES`, `HORIZON_MINUTES`, `LEAD_CHANNEL`, `MAX_MOVES`, `MAX_PAGES`, `MAX_TICKETS`, `OVERDUE_HOURS`, `SHEET_ID`, `TEAM_CHANNEL`, `TIGHT_MINUTES`, `UNOWNED_MINUTES`, `ZENDESK_URL`.

```bash
python3 automations/customer-support/sla-breach-early-warning/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin sla-breach-early-warning -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/sla-breach-early-warning` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Find running clocks | Zendesk and HTTP | Zendesk and Webhooks by Zapier |
| Look again | HTTP | Webhooks by Zapier |
| Forecast queues | HTTP to serve.py | Webhooks to serve.py |
| Compare with earlier warnings | Data store and Router | Tables and Paths |
| Warn | Slack | Slack |
| Ask before moving | Slack | Slack |
| Move the ticket | Zendesk | Zendesk |
| Record the outcome | PostgreSQL and Google Sheets | PostgreSQL and Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Handling times are wrong for your team | The forecast is only as good as handleMinutes. Set them from your own median times and correct them when the review list shows a pattern |
| More open tickets than the page limit | Messages say that the list is partial and no warning is closed. Raise maxPages, up to 10, or split the search by group |
| Zendesk is down | The run fails after three tries. The next one starts 10 minutes later from the same stored warnings |
| Slack fails after the warnings are saved | The agent misses that message. The ticket goes to the lead 20 minutes later if nothing changed |
| The ticket changes while the lead decides | It is not moved and the lead is told. Zendesk also rejects the update if the ticket changed since the last check |
| A person has work outside Zendesk | The roster knows shifts but not meetings or calls. The lead can decline the move |

**Running it twice.** The primary key is ticket, clock and deadline, so a repeated run says nothing new. Warnings are saved before messages go out. Safe update stops a move that is based on old data.

**Security and privacy.** Reads subjects but not messages. Subjects appear in Slack, so use a private channel for leads. The Zendesk account needs to read all tickets and change the assignee. No ticket moves without a person's approval.

**Limits.** Covers ticket SLAs. Group SLAs have separate clocks that this does not read. It needs a Zendesk plan with SLA policies. Search returns at most 1,000 tickets, so very large desks need one copy per group. Each agent has one shift a day.

## Measure it

- Share of warned tickets that met the deadline
- Breaches without an earlier warning
- Warnings per agent and shift
- Share of suggested moves accepted

## Sources

- [Zendesk: alert your team to tickets nearing an SLA breach](https://support.zendesk.com/hc/en-us/articles/4408820131994). How teams do it today: an automation on hours until next breach, with a tag so it fires once.
- [eesel AI: Zendesk's SLA breach hours remaining condition](https://www.eesel.ai/blog/zendesk-sla-breach-hours-remaining-condition). Limits of that approach, such as hourly runs.
- [Zendesk API: SLA policies](https://developer.zendesk.com/api-reference/ticketing/business-rules/sla_policies/). Metric names, and the breach_at, stage and metric fields of a ticket's policy metrics.
- [Zendesk API: sideloading](https://developer.zendesk.com/documentation/api-basics/working-with-data/side_loading/). How to ask for SLA data with a search and with one ticket.
- [Zendesk API: search](https://developer.zendesk.com/api-reference/ticketing/ticket-management/search/). Indexing delay, the 1,000 result limit and the count endpoint.
