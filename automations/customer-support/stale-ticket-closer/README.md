# Stale ticket closer

Works through Freshdesk tickets that wait for the customer, reminds with the exact thing you asked for, reopens the ones where you owe the answer, and resolves the rest after two unanswered reminders.

![Flow of Stale ticket closer: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** freshdesk, ticket-hygiene, reminders, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/stale-ticket-closer/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin stale-ticket-closer` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Tickets that wait for the customer pile up. Helpdesk timers close them after a number of hours, whatever the ticket says. So customers get "we have not heard from you" when an agent promised to come back, or when they already answered in a new e-mail. The reminders say nothing about what is missing, weekends and holidays count as silence, and nobody checks how many closed tickets come back.

**Who it helps:** Support leads, Small support teams on Freshdesk, Customer service operations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Agents scroll through waiting tickets and write the same reminder | Each reminder names what you asked for, taken from the agent's own message |
| Tickets in the wrong status are closed on the customer | A ticket where you owe the answer goes back to open with a note for its owner |
| A customer who wrote from another thread is told they were silent | Newer tickets from the same customer stop the closing |
| Nobody sees whether closing is too strict | When 1 in 5 closed tickets comes back, closing needs approval |

## How it works

**Trigger.** Every weekday at 09:00. Days in the Holidays tab are skipped.

1. **Every weekday** (trigger). Stops on public holidays.
2. **Read waiting tickets** (fetch). Gets up to 90 tickets that wait for the customer and did not change for 3 days, with their messages.
3. **See whose turn it is** (logic). Looks at the last public message. Private notes do not count.
4. **Look for newer tickets** (fetch). Finds customers who answered in a new ticket.
5. **Read our last message** (ai). Claude says who has to act, what we asked for, and quotes the words that show it.
6. **Decide per ticket** (decision). Remind, reopen, resolve, wait, or give to a person.
7. **Remind and correct** (action). Sends the reminders, and sets tickets back to open with a note.
8. **Ask before unusual closings** (human). A lead approves when more than 10 tickets would close or too many came back. No answer in 8 hours leaves them open.
9. **Resolve** (action). Sets the status to Resolved and tells the customer how to open it again.
10. **Report and log** (store). Posts one digest and writes one row for each decision.

### Decision rules

- The customer wrote last, or our last message promises something: the ticket goes back to open.
- Less than 3 working days since our last message or reminder: nothing happens. Weekends and listed holidays do not count.
- Two reminders, 3 working days apart, then resolve 3 working days later. When we asked for nothing, one reminder is enough.
- A new message from an agent or the customer starts the count again.
- Claude's reading needs a quote from our last message, and a request of at most 200 characters without a link. Otherwise a person checks the ticket.
- Urgent tickets and tickets tagged vip, legal, bug-linked or no-auto-close get reminders but are closed by a person.
- A customer with a newer ticket is never reminded or closed. The owner gets both numbers.
- One message per customer and day, for the oldest ticket first.
- More than 10 closings in a run, or 20% of at least 10 closed tickets reopened in 30 days: a lead approves first.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `today` | date | Clock | yes | UTC |
| `holidays` | list of dates | Holidays tab | yes | Days that do not count as working days |
| `tickets` | list of {id, subject, priority, tags, requesterId, long, messages, newer, reading} | Freshdesk and Claude | yes | Public messages only. reading says who has to act, with a quote |
| `stats` | {closed, reopened} | Freshdesk | yes | Tickets resolved by this flow in the last 30 days and how many are open again |
| `settings` | object | Settings | yes | Days between steps (3), protected tags, daily limit (10) and reopened limit (20%) |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `reminders` | list of {ticketId, body} | Customer through Freshdesk |  |
| `reopen` | list of {ticketId, note} | Freshdesk | Tickets where we owe the answer |
| `closures` | list of {ticketId, tags, body} | Freshdesk | Status Resolved, so a reply opens the ticket again |
| `needsApproval` | true or false | Routing |  |
| `question` | text | Support lead in Slack |  |
| `reopenedPct` | number | Approval rule |  |
| `rows` | list of {ticketId, action, reason} | Log tab |  |
| `digest` | text | Slack |  |

### Example

Eight waiting tickets with six different answers.

<details><summary>Input</summary>

```json
{
  "now": "2026-05-13T06:00:00.000Z",
  "today": "2026-05-13",
  "holidays": [
    "2026-05-01"
  ],
  "tickets": [
    {
      "id": 301,
      "subject": "Box arrived damaged",
      "priority": 1,
      "tags": [
        "email"
      ],
      "requesterId": 7001,
      "long": false,
      "messages": [
        {
          "from": "agent",
          "at": "2026-05-08T08:00:00Z",
          "text": "Thank you for writing. Please send us a photo of the label on the box."
        }
      ],
      "newer": [],
      "reading": {
        "waitingFor": "customer",
        "ask": "A photo of the label on the box",
        "quote": "send us a photo of the label"
      }
    },
    {
      "id": 302,
      "subject": "Wrong size <M>",
      "priority": 2,
      "tags": [],
      "requesterId": 7002,
      "long": false,
      "messages": [
        {
          "from": "customer",
          "at": "2026-04-28T08:00:00Z",
          "text": "It is the wrong size."
        },
        {
          "from": "agent",
          "at": "2026-04-29T08:00:00Z",
          "text": "Thank you for writing. Please send us a photo of the label on the box."
        },
        {
          "from": "agent",
          "at": "2026-05-05T08:00:00Z",
          "text": "Hello, We are still waiting. Reminder 1 of 2 for ticket 302"
        }
      ],
      "newer": [],
      "reading": {
        "waitingFor": "customer",
        "ask": "A photo of the label on the box",
        "quote": "send us a photo of the label"
      }
    },
    {
      "id": 303,
      "subject": "Cannot log in",
      "priority": 1,
      "tags": [
        "email"
      ],
      "requesterId": 7003,
      "long": false,
... 165 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "reminders": [
    {
      "ticketId": 301,
      "body": "Hello,<br><br>We are still waiting for this from you:<br><br><b>A photo of the label on the box</b><br><br>Please reply to this message.<br><br>Reminder 1 of 2 for ticket 301"
    },
    {
      "ticketId": 302,
      "body": "Hello,<br><br>We are still waiting for this from you:<br><br><b>A photo of the label on the box</b><br><br>Please reply to this message.<br><br>If we do not hear from you, we will mark the ticket as resolved in about 3 working days. A reply opens it again at any time.<br><br>Reminder 2 of 2 for ticket 302"
    }
  ],
  "reopen": [
    {
      "ticketId": 304,
      "note": "This ticket was set to waiting on the customer, but the customer wrote last. It is open again."
    },
    {
      "ticketId": 305,
      "note": "This ticket was set to waiting on the customer, but we promised something: \"come back to you tomorrow\". It is open again."
    }
  ],
  "closures": [
    {
      "ticketId": 303,
      "tags": [
        "email",
        "auto-resolved"
      ],
      "body": "Hello,<br><br>We did not hear from you, so we marked ticket 303 as resolved. Nothing is deleted. Reply to this message and it opens again."
    },
    {
      "ticketId": 307,
      "tags": [
        "auto-resolved"
      ],
      "body": "Hello,<br><br>We did not hear from you, so we marked ticket 307 as resolved. Nothing is deleted. Reply to this message and it opens again."
    }
  ],
  "needsApproval": false,
  "question": "",
  "reopenedPct": 8,
  "rows": [
    {
      "ticketId": 301,
      "action": "remind",
      "reason": "reminder 1 of 2"
    },
    {
      "ticketId": 302,
      "action": "remind",
... 35 more lines in cases.json
```

</details>

## The AI step

For each ticket where the team wrote last, Claude says whether the team waits for the customer, promised something, or gave a full answer. It names what was asked for.

**Guardrail:** The quote must be in our last message. Dates, counting, limits and closing are plain code. Anything unclear goes to a person.

## Set it up

1. Create a Google Sheet with two tabs. Holidays: date (as text, 2026-12-25), name. Log: loggedAt, ticketId, action, reason.
2. In Freshdesk, look up the number of the status your team uses for waiting on the customer and put it in Settings. It is 6 for Waiting on Customer and 3 for Pending.
3. Turn off the Freshdesk automations that remind or close these tickets, so that customers do not hear from both.
4. Set the protected tags, the limits and the Slack channel in Settings. Connect Freshdesk, Google Sheets, Slack and Anthropic.
5. For Python and Rust, set FRESHDESK_PASSWORD to any text such as X. Freshdesk ignores it when an API key is used.
6. Start with maxAutoClose set to 0, so that every closing asks for approval, and raise it when the lists look right.
7. Keep pages at 10 or less, the most that Freshdesk search allows. With fewer than 30 waiting tickets, check that the run accepts the empty later pages, because Freshdesk does not document that answer.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Read holidays | googleSheets | yes |
| Plan the day | code | no |
| Day off? | if | no |
| Log day off | googleSheets | yes |
| One item per page | splitOut | no |
| Search waiting tickets | httpRequest | yes |
| List tickets | code | no |
| Any waiting? | if | no |
| Log quiet day | googleSheets | yes |
| One item per ticket | splitOut | no |
| Fetch conversations | httpRequest | yes |
| See who wrote last | code | no |
| Any we answered? | if | no |
| One item per answered ticket | splitOut | no |
| Find newer tickets | httpRequest | yes |
| Read our last message request | httpRequest | yes |
| Read our last message | code | no |
| Wait for both | merge | no |
| Plan the reopen check | code | no |
| Count resolved by us | httpRequest | yes |
| Count reopened | httpRequest | yes |
| Build input | code | no |
| Decide next step | code (logic.js) | no |
| One item per reminder | splitOut | no |
| Send reminder | httpRequest | yes |
| One item per wrong status | splitOut | no |
| Set back to open | httpRequest | yes |
| Explain to the owner | httpRequest | yes |
| Needs approval? | if | no |
| Ask support lead | slack | yes |
| Approved? | if | no |
| Take the closures | code | no |
| Mark resolved | httpRequest | yes |
| Tell the customer | httpRequest | yes |
| Post digest | slack | yes |
| One row per ticket | code | no |
| Log decisions | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `FRESHDESK_API_KEY`, `FRESHDESK_PASSWORD`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `FRESHDESK_URL`, `MAX_AUTO_CLOSE`, `MAX_REOPENED_PCT`, `MIN_CLOSED_FOR_RATE`, `PAGES`, `PROTECTED_TAGS`, `SHEET_ID`, `SLACK_CHANNEL`, `STEP_DAYS`, `WAITING_STATUS`.

```bash
python3 automations/customer-support/stale-ticket-closer/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin stale-ticket-closer -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/stale-ticket-closer` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every weekday | Scheduler | Schedule by Zapier |
| Read waiting tickets | Freshdesk | Freshdesk |
| See whose turn it is | HTTP to serve.py | Webhooks to serve.py |
| Look for newer tickets | Freshdesk | Freshdesk |
| Read our last message | Anthropic Claude | Anthropic (Claude) |
| Decide per ticket | HTTP to serve.py | Webhooks to serve.py |
| Remind and correct | Freshdesk | Freshdesk |
| Ask before unusual closings | Slack | Slack |
| Resolve | Freshdesk | Freshdesk |
| Report and log | Slack, Google Sheets | Slack, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses or is down | The ticket is listed under Please check and nothing is sent |
| The conversation has 30 entries or more, so the last page is missing | A person checks the ticket |
| Freshdesk refuses to resolve a ticket because a field is required for closing | The run stops before the customer is told. Fill the field, or make it optional |
| The run fails halfway | The next run reads the reminders from the conversations, so a customer does not get the same one again |
| More than 90 tickets are waiting | The rest follows on later days. Raise pages for a large backlog |

**Running it twice.** The reminders in the conversation are the memory. Each carries its number, and the next one needs 3 more working days, so a second run on the same day sends nothing twice. Freshdesk takes a few minutes to index changes, but the conversation is read directly.

**Security and privacy.** Up to two of the team's own messages per ticket go to Claude, and no customer messages. Text from Claude is escaped before it enters an e-mail, and requests with links are not sent. The Slack digest holds subjects and ticket numbers, so use a private channel.

**Limits.** Reminder texts are in English around a request in the ticket's language. Dates are in UTC. A ticket that was reopened and then solved again does not count as reopened, so the rate is a lower bound. Tickets that hold several questions are judged by the last message only.

## Measure it

- Waiting tickets older than 10 working days
- Share of tickets answered after a reminder
- Share of resolved tickets that come back
- Tickets found in the wrong status

## Sources

- [Zendesk: How to solve a ticket automatically after a certain amount of time](https://support.zendesk.com/hc/en-us/articles/4408831235738). The usual timer recipe: 48 hours pending, a tag, an e-mail and Solved. It also shows that any update resets the clock.
- [Freshdesk API](https://developers.freshdesk.com/api/). Search syntax with 30 results a page, conversations, reply, notes and status numbers.
