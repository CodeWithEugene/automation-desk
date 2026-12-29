# Low CSAT recovery with a proven cause, an owner and a deadline

Turns a bad survey rating into a personal follow-up with the reason in the customer's own words, then checks that somebody really made contact.

![Flow of Low CSAT recovery with a proven cause, an owner and a deadline: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** csat, zendesk, claude, retention, escalation

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/low-csat-recovery/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin low-csat-recovery` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Bad ratings are often read once a week in a report. By then the customer has moved on. When somebody does follow up, they may not know what went wrong, the criticised agent may be asked to handle it, and nobody checks that the contact took place.

**Who it helps:** Support managers, Customer success teams, Companies that send Zendesk surveys.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Bad ratings wait for the weekly report | An owner and a deadline in working hours are set as soon as the rating arrives |
| Somebody rereads the whole ticket to guess the reason | The note names one cause and quotes the customer, or says that the cause is a guess |
| Follow-ups are promised and forgotten | The flow reads the ticket at the deadline and tells a manager if nobody made contact |
| The same complaint returns every month | Every fifth rating with the same cause asks for one fix and an owner |

## How it works

**Trigger.** Zendesk posts ticket_id when a customer answers the satisfaction survey.

1. **Read the rating** (trigger). Fetches the survey answers. Good, old and repeated ratings are logged and the flow ends.
2. **Collect the story** (fetch). Reads the ticket, its public messages, the customer's other tickets and the list of team leads.
3. **Find the cause** (ai). Claude picks one cause and copies the words that support it.
4. **Choose the response** (logic). Checks the quotes, then sets level, owner and deadline.
5. **Assign the ticket** (action). Reopens the ticket, or creates a follow-up when it is closed, with a private note.
6. **Personal contact** (human). The owner fixes the problem and writes or calls. The flow never writes to the customer.
7. **Check at the deadline** (decision). Looks for a public reply, or a private note with #contacted.
8. **Escalate** (action). Tells a manager, sets the ticket to urgent and looks again a day later.
9. **Keep the record** (store). Logs cause, deadline and result, which also shows repeated causes.

### Decision rules

- A cause or threat counts only if the quote has at least 8 characters and appears in the customer's own text.
- A proven threat to leave, complain in public or take legal action needs a call within 2 working hours.
- A problem that is still open also needs a call if the customer has a priority tier or 3 or more tickets in 30 days.
- All other recoveries need a personal reply within 9 working hours, which is one working day.
- A low score with positive words, or with no words and no proven cause, gets only a private note.
- The team lead takes calls, careless replies, tickets without an owner, and cases where Claude failed. Otherwise the ticket owner follows up.
- Every fifth rating in 30 days with the same proven cause asks for one fix.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `rating` | {responseId, score, comment, ratedAt} | Zendesk survey responses | yes | The latest rating of the ticket. Only the category bad starts a recovery |
| `ticket` | {id, subject, status, priority, groupId, assigneeId, requesterId} | Zendesk | yes |  |
| `customer` | {name, tier} | Zendesk user and organization | yes | tier comes from the organization field support_tier, or standard |
| `customerText` | text | Zendesk comments | yes | Used to check the quotes from Claude |
| `recentTickets` | number | Zendesk | yes | Tickets by this customer in the last 30 days |
| `lead` | {id, name, slackId} | Google Sheet | yes |  |
| `answer` | {cause, causeQuote, threat, threatQuote, stillOpen, need, praise} or {error} | Claude | yes |  |
| `log` | array of {cause, loggedAt} | Google Sheet | yes |  |
| `settings` | object | Settings | yes | Tiers, minutes, working hours and pattern size |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `level` | call, reply or check | Zendesk and Slack |  |
| `action` | reopen, followup, note or log | Switch node |  |
| `owner and priority` | {id, name, slackId} and text or null | Zendesk and Slack | The priority is only raised and never lowered |
| `dueAt and waitMinutes` | date and number | Wait node and log |  |
| `cause and threat` | text and text or null | Log |  |
| `note and slackText` | text | Private note and Slack |  |
| `pattern` | text or null | Improvement channel |  |

### Example

Friday afternoon, customer leaving, fifth case this month.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-13T15:30:00.000Z",
  "rating": {
    "responseId": "01JR0000000000000000000002",
    "score": 1,
    "comment": "Nobody read my message. We will switch to another tool.",
    "ratedAt": "2026-03-13T15:20:00.000Z"
  },
  "log": [
    {
      "cause": "not_solved",
      "loggedAt": "2026-03-01T09:00:00.000Z"
    },
    {
      "cause": "not_solved",
      "loggedAt": "2026-03-02T09:00:00.000Z"
    },
    {
      "cause": "not_solved",
      "loggedAt": "2026-03-03T09:00:00.000Z"
    },
    {
      "cause": "not_solved",
      "loggedAt": "2026-03-04T09:00:00.000Z"
    },
    {
      "cause": "not_solved",
      "loggedAt": "2026-01-05T09:00:00.000Z"
    }
  ],
  "ticket": {
    "id": 5301,
    "subject": "Export is <empty>",
    "status": "solved",
    "priority": "normal",
    "groupId": 71,
    "assigneeId": 501,
    "requesterId": 700202
  },
  "customer": {
    "name": "Ada & Co",
    "tier": "enterprise"
  },
  "customerText": "The export file is empty since Monday.\n\nIt is still empty after your last answer.",
  "recentTickets": 1,
  "lead": {
    "id": 901,
    "name": "Gil",
    "slackId": "U0GIL"
  },
  "answer": {
    "cause": "not_solved",
    "causeQuote": "still empty after your last answer",
    "threat": "leaving",
    "threatQuote": "we will switch to another tool",
    "stillOpen": true,
    "need": "A working export file.",
    "praise": false
  },
  "settings": {
    "priorityTiers": [
      "enterprise",
      "premium"
    ],
    "repeatTickets": 3,
    "callMinutes": 120,
    "replyMinutes": 540,
    "workStartHour": 8,
    "workEndHour": 17,
    "patternSize": 5
... 2 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "level": "call",
  "action": "reopen",
  "priority": "high",
  "cause": "not_solved",
  "threat": "leaving",
  "owner": {
    "id": 901,
    "name": "Gil",
    "slackId": "U0GIL"
  },
  "dueAt": "2026-03-16T08:30:00.000Z",
  "waitMinutes": 3900,
  "pattern": "5 low ratings in 30 days have the same cause: problem not solved. Latest: ticket 5301. Please choose one fix and an owner.",
  "note": "Recovery call needed by 2026-03-16 08:30 UTC. [survey 01JR0000000000000000000002]\n- Score 1: \"Nobody read my message. We will switch to another tool.\"\n- Cause: problem not solved (\"still empty after your last answer\")\n- Risk: the customer says they are leaving (\"we will switch to another tool\")\n- Still needed: A working export file.\n- Customer tier: enterprise\n\nPhone the customer, or write personally if there is no number. Bring a fix, not only an apology.\nWrite #contacted in a private note after a call. A public reply counts by itself.\nDo not ask the customer to change the score.",
  "slackText": ":telephone_receiver: Recovery call needed by 2026-03-16 08:30 UTC. Ada &amp; Co, \"Export is &lt;empty&gt;\".\n- Score 1: \"Nobody read my message. We will switch to another tool.\"\n- Cause: problem not solved (\"still empty after your last answer\")\n- Risk: the customer says they are leaving (\"we will switch to another tool\")\n- Still needed: A working export file.\n- Customer tier: enterprise"
}
```

</details>

## The AI step

Chooses one cause from a fixed list, copies the supporting words, and says whether the problem is still open.

**Guardrail:** Quotes are compared with the customer's text, and unproven causes and threats are dropped. Claude does not set the owner or the deadline and does not write to the customer. stillOpen and praise are not proven by a quote, so a person should read the ticket.

## Set it up

1. Create a Google Sheet with two tabs. Leads: groupId, agentId, name, slackId, with a row for groupId 0. Recoveries: loggedAt, ticketId, responseId, status, cause, level, dueAt, detail.
2. In Zendesk add the organization field support_tier, or change the field name in the Build input node.
3. Create a Zendesk webhook and send {"ticket_id": "{{ticket.id}}"} when a survey is answered. Check in your account which trigger condition or event is offered for the newer survey.
4. Connect Zendesk, Google Sheets, Slack and Anthropic. For Python and Rust, ZENDESK_EMAIL_TOKEN is the admin address followed by /token.
5. Set tiers, working hours in UTC and channels in Settings. Test with a ticket of your own.

### n8n

The workflow has 38 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Survey answered | webhook | yes |
| Settings | set | no |
| Fetch survey answers | httpRequest | yes |
| Read recovery log | googleSheets | yes |
| Read rating | code | no |
| Start a recovery? | if | no |
| Log skipped | googleSheets | yes |
| Fetch ticket | httpRequest | yes |
| Fetch conversation | httpRequest | yes |
| Fetch other tickets | httpRequest | yes |
| Read team leads | googleSheets | yes |
| Wait for all | merge | no |
| Prepare conversation | code | no |
| Find the cause request | httpRequest | yes |
| Find the cause | code | no |
| Build input | code | no |
| Recovery plan | code (logic.js) | no |
| Same cause again? | if | no |
| Ask for one fix | slack | yes |
| Route by action | switch | no |
| Reopen ticket | httpRequest | yes |
| Create follow-up ticket | httpRequest | yes |
| Add quiet note | httpRequest | yes |
| Log quiet rating | googleSheets | yes |
| Log start | googleSheets | yes |
| Remember ticket | code | no |
| Tell owner | slack | yes |
| Wait until due | wait | no |
| Look for contact | httpRequest | yes |
| Judge contact | code | no |
| Customer contacted? | if | no |
| Log in time | googleSheets | yes |
| Tell manager | slack | yes |
| Raise priority | httpRequest | yes |
| Wait one more day | wait | no |
| Look again | httpRequest | yes |
| Judge late contact | code | no |
| Log final result | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `CALL_MINUTES`, `IMPROVE_CHANNEL`, `MANAGER_CHANNEL`, `MAX_AGE_DAYS`, `PATTERN_SIZE`, `PRIORITY_TIERS`, `RECOVERY_CHANNEL`, `REPEAT_TICKETS`, `REPLY_MINUTES`, `SHEET_ID`, `WORK_END_HOUR`, `WORK_START_HOUR`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/low-csat-recovery/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin low-csat-recovery -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/low-csat-recovery` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read the rating | Webhooks and Zendesk | Webhooks by Zapier |
| Collect the story | Zendesk and Google Sheets | Zendesk and Google Sheets |
| Find the cause | Anthropic Claude | Anthropic (Claude) |
| Choose the response | HTTP to serve.py | Webhooks to serve.py |
| Assign the ticket | Zendesk | Zendesk |
| Personal contact | Outside the flow | Outside the flow |
| Check at the deadline | Sleep and Zendesk | Delay and Zendesk |
| Escalate | Slack and Zendesk | Slack and Zendesk |
| Keep the record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude fails or refuses | The team lead gets the ticket with the error and a normal deadline |
| A mail scanner clicks the survey link | A bare score without a proven cause gets a private note, and the customer is not contacted |
| The owner calls but writes no note | The manager is told although contact was made. Ask the team to write #contacted |
| The owner sends a public reply that does not help | It counts as contact. Managers should read a sample of recoveries |
| The Python or Rust process stops while it waits | The deadline check is lost. The log still shows the status started without a result |

**Running it twice.** The survey response ID is logged with the status started or quiet, and a repeated webhook then stops. Two webhooks in the same few seconds can still both run. If the log write fails after the ticket was reopened, a repeat adds a second note.

**Security and privacy.** Public messages and the survey comment are sent to Claude, so check your data agreement. Private notes are not sent. Slack receives the customer's name, the subject and short quotes. The Zendesk user must be an admin to read survey responses. Use a header secret on the webhook.

**Limits.** Works with the newer Zendesk survey, not the older good or bad rating. Working hours are one UTC window from Monday to Friday, without holidays. It reads the first page of comments and tickets, and up to 20 public messages. Quotes work in any language, but the notes are in English. It does not offer refunds or credits, and it does not measure whether the customer stayed.

## Measure it

- Share of low ratings with contact before the deadline
- Time from rating to first contact
- Low ratings for each cause and month
- New tickets from recovered customers within 30 days

## Sources

- [Zendesk: CSAT survey responses](https://developer.zendesk.com/api-reference/ticketing/ticket-management/csat_survey_responses/). Answer types, rating categories, filters and the admin requirement.
- [Zendesk: tickets](https://developer.zendesk.com/api-reference/ticketing/tickets/tickets/). Follow-up tickets for closed tickets and the list of requested tickets.
- [NotifyMe: how to follow up on a bad CSAT](https://notifymeintercom.netlify.app/how-to-follow-up-bad-csat). Vendor advice to respond the same day, find the cause first and log it. Its retention figures are not used here.
- [eesel: win back customers after a bad experience](https://www.eesel.ai/blog/how-to-win-back-customers-after-a-bad-experience). One owner, a fix before the apology, and link scanners that create false bad ratings.
- [Qualtrics: principles of customer recovery](https://www.qualtrics.com/articles/customer-experience/five-principles-customer-recovery/). Consistent follow-up within case types.
