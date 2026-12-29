# Pre-meeting brief with every suggestion traced to a source

Before each external meeting it gathers the CRM record, open deals and tickets, notes and recent email, flags risks, and sends the organiser a brief in which every suggestion cites the fact behind it.

![Flow of Pre-meeting brief with every suggestion traced to a source: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** sales, meetings, hubspot, google-calendar, gmail, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/meeting-prep-brief/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin meeting-prep-brief` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Before a call a representative opens the calendar, the CRM, the inbox and the support queue, and often skips it when the day is full. The risk is in what gets missed: an open high-priority ticket, an unanswered email, a deal whose close date has passed. AI summaries help only if the reader can trust them, and a model can state figures that no record contains.

**Who it helps:** Account executives, Customer success managers, Sales managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The representative searches four systems minutes before a call | One Slack message arrives up to 24 hours ahead |
| An open ticket surfaces when the customer raises it | High priority tickets and overdue deals mark the meeting at risk, alert the sales channel and open a task |
| A generated summary mixes facts and guesses | A suggestion without a real source, or with a figure its sources do not contain, is removed |
| A moved meeting or a new guest leaves the old brief stale | The change in time or guests produces an updated brief |

## How it works

**Trigger.** Every 15 minutes. Each run briefs the soonest external meeting in the next 24 hours that has not been briefed in its current form.

1. **Pick the meeting** (decision). Takes the soonest timed event with a guest outside your domains; skips cancelled, declined and already briefed ones. The account is the guests' most common work domain.
2. **Find the account** (fetch). Looks up guests as contacts and the main guest domain as a company.
3. **Collect the history** (fetch). Open deals, open tickets, the last three notes and the last five emails.
4. **Draft suggestions** (ai). Claude proposes talking points and questions and cites fact ids.
5. **Check the brief** (logic). Computes risk flags and removes unsupported suggestions.
6. **Deliver** (action). Sends a direct message, alerts the sales channel for at-risk meetings and creates tasks.
7. **Record** (store). Saves the brief on the company and logs the meeting.

### Decision rules

- At risk means an open HIGH or URGENT ticket, or an open deal whose close date has passed.
- Also flagged, without changing the grade: a deal of 50,000 or more, no email for over 30 days, their latest email unanswered, guests who are not contacts.
- A suggestion must cite existing facts, and every figure in it must appear in them. At most 3 per section.
- If no suggestion passes, the representative gets the facts alone.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `meeting` | {id, title, start, externals, domain, owner, updated} | Google Calendar | yes |  |
| `company` | {id, name} or null | HubSpot company search by domain | no |  |
| `deals, tickets, facts, emails` | arrays | HubSpot search and Gmail | yes | Each fact has an id |
| `ai` | {points} or {error} | Claude | yes | Checked before use |
| `unknownAttendees` | array | Comparison of guests with contacts | yes |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `outcome` | ready, atrisk, plain or unknown | Routing |  |
| `flags` | array | Brief, manager alert and task | Computed by rules, not by the model |
| `points` | array | Brief | Only suggestions that passed the source check |
| `message` | text | Slack and a HubSpot note |  |

### Example

Recorded run: open high ticket makes the meeting at risk and an invented figure is removed.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T06:00:00.000Z",
  "meeting": {
    "id": "ev-umoja",
    "title": "Umoja renewal call",
    "start": "2026-03-10T14:00:00+03:00",
    "externals": [
      "grace@umoja.example",
      "otieno@umoja.example"
    ],
    "domain": "umoja.example",
    "fingerprint": "2026-03-10T14:00:00+03:00|grace@umoja.example,otieno@umoja.example",
    "owner": "amina@ourcompany.example",
    "updated": false
  },
  "company": {
    "id": "8801",
    "name": "Umoja & Sons"
  },
  "facts": [
    {
      "id": "P1",
      "text": "Grace Achieng, Operations Director (grace@umoja.example) is invited"
    },
    {
      "id": "D1",
      "text": "Open deal \"Umoja renewal 2026\": amount 64000, stage contractsent, close date 2026-03-31"
    },
    {
      "id": "T1",
      "text": "Open ticket \"Till sync fails at Kisumu branch\", priority HIGH, opened 2026-03-02"
    },
    {
      "id": "N1",
      "text": "Note of 2026-02-12: Grace wants a rollout to 12 shops before July."
    },
    {
      "id": "E1",
      "text": "Email of 2026-03-08 from Grace Achieng <grace@umoja.example>: Go-live date. Can we move the go-live to April? The sync problem worries our branch managers."
    },
    {
      "id": "E2",
      "text": "Email of 2026-03-05 from Amina <amina@ourcompany.example>: Revised quote. Here is the revised quote for 12 shops."
    }
  ],
  "deals": [
    {
      "name": "Umoja renewal 2026",
      "amount": 64000,
      "stage": "contractsent",
      "closeDate": "2026-03-31"
    }
  ],
  "tickets": [
    {
      "subject": "Till sync fails at Kisumu branch",
      "priority": "HIGH",
      "opened": "2026-03-02"
    }
  ],
  "emails": [
    {
      "at": "2026-03-08T06:00:00.000Z",
      "subject": "Go-live date",
      "inbound": true
    },
    {
      "at": "2026-03-05T06:00:00.000Z",
      "subject": "Revised quote",
      "inbound": false
... 51 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "outcome": "atrisk",
  "route": 1,
  "flags": [
    "Open high priority ticket: Till sync fails at Kisumu branch",
    "Large deal: \"Umoja renewal 2026\" (64000)",
    "Their last email is unanswered: Go-live date",
    "Not in the CRM: otieno@umoja.example"
  ],
  "points": [
    {
      "section": "talk",
      "text": "Agree whether go-live moves to April.",
      "factIds": [
        "E1"
      ]
    },
    {
      "section": "talk",
      "text": "Confirm the rollout to 12 shops before July.",
      "factIds": [
        "N1"
      ]
    },
    {
      "section": "question",
      "text": "Which branches does the sync fault block today?",
      "factIds": [
        "T1",
        "E1"
      ]
    },
    {
      "section": "watch",
      "text": "The renewal is worth 64,000 and the contract is not signed.",
      "factIds": [
        "D1"
      ]
    }
  ],
  "dropped": 1,
  "message": "*Brief: Umoja renewal call* (2026-03-10T14:00:00+03:00)\nAccount: Umoja & Sons\n\nCheck first:\n• Open high priority ticket: Till sync fails at Kisumu branch\n• Large deal: \"Umoja renewal 2026\" (64000)\n• Their last email is unanswered: Go-live date\n• Not in the CRM: otieno@umoja.example\n\nTalk about:\n• Agree whether go-live moves to April. [E1]\n• Confirm the rollout to 12 shops before July. [N1]\n\nAsk:\n• Which branches does the sync fault block today? [T1, E1]\n\nWatch out for:\n• The renewal is worth 64,000 and the contract is not signed. [D1]\n\nSources:\nP1: Grace Achieng, Operations Director (grace@umoja.example) is invited\nD1: Open deal \"Umoja renewal 2026\": amount 64000, stage contractsent, close date 2026-03-31\nT1: Open ticket \"Till sync fails at Kisumu branch\", priority HIGH, opened 2026-03-02\nN1: Note of 2026-02-12: Grace wants a rollout to 12 shops before July.\nE1: Email of 2026-03-08 from Grace Achieng <grace@umoja.example>: Go-live date. Can we move the go-live to April? The sync problem worries our branch managers.\nE2: Email of 2026-03-05 from Amina <amina@ourcompany.example>: Revised quote. Here is the revised quote for 12 shops.\n\n1 suggestion(s) removed because the sources did not back them."
}
```

</details>

## The AI step

Proposes talking points, questions and risks from numbered facts

**Guardrail:** It sees only the facts, emails are labelled as data, each point must cite facts that exist, figures are checked, and risk grading never uses the model

## Set it up

1. Create a Google Sheet tab Briefs with the columns eventId, fingerprint, outcome, owner, loggedAt.
2. Connect Google Calendar, Gmail, HubSpot and Slack. The Slack app needs chat:write and users:read.email.
3. Set your own email domains, the sales channel and the deal size in Settings.
4. Run with test events for a week and compare briefs with what representatives would have wanted.

### n8n

The workflow has 34 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 15 minutes | scheduleTrigger | no |
| Settings | set | no |
| Set window | code | no |
| Read calendar | httpRequest | yes |
| Read brief log | googleSheets | yes |
| Pick meeting | code | no |
| Meeting to brief? | if | no |
| Find contacts | httpRequest | yes |
| Find company | httpRequest | yes |
| Resolve account | code | no |
| Open deals | httpRequest | yes |
| Open tickets | httpRequest | yes |
| Recent notes | httpRequest | yes |
| List emails | httpRequest | yes |
| Email ids | code | no |
| Any emails? | if | no |
| One item per email | splitOut | no |
| Read email | httpRequest | yes |
| Assemble facts | code | no |
| Draft brief request | httpRequest | yes |
| Draft brief | code | no |
| Build input | code | no |
| Check brief | code (logic.js) | no |
| Find rep in Slack | httpRequest | yes |
| Route by outcome | switch | no |
| Send brief | slack | yes |
| Send at-risk brief | slack | yes |
| Alert sales manager | slack | yes |
| Create follow-up task | httpRequest | yes |
| Send raw record | slack | yes |
| Send new-account brief | slack | yes |
| Ask to add the account | httpRequest | yes |
| Save brief on account | httpRequest | yes |
| Log brief | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BIG_DEAL_AMOUNT`, `EMAIL_DAYS`, `FREE_DOMAINS`, `LEAD_HOURS`, `OWN_DOMAINS`, `QUIET_DAYS`, `SALES_CHANNEL`, `SHEET_ID`.

```bash
python3 automations/sales-crm/meeting-prep-brief/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin meeting-prep-brief -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/meeting-prep-brief` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Pick the meeting | Google Calendar, Google Sheets and Filter | Google Calendar and Filter |
| Find the account | HubSpot | HubSpot |
| Collect the history | HTTP and Gmail | Webhooks and Gmail |
| Draft suggestions | HTTP to Claude | AI by Zapier |
| Check the brief | HTTP to serve.py | Webhooks to serve.py |
| Deliver | Slack, HubSpot | Slack, HubSpot |
| Record | HubSpot, Google Sheets | HubSpot, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses or fails | The raw record is sent and says why |
| The company is not in the CRM | The brief uses calendar and email, and a task asks someone to add the company |
| The representative has no Slack account under that email | The brief goes to the sales channel |
| A HubSpot, Gmail or Calendar read fails | The run stops before logging, so the next run tries again |
| Many meetings start at once | One is briefed per run, soonest first. Shorten the interval if your team has more than four an hour |

**Running it twice.** The log stores the event id with its start time and guest list. The same meeting is briefed again only when one of those changes. It is written last, so a failed send is repeated.

**Security and privacy.** Email previews and CRM text go to Claude and to Slack. Read one mailbox and calendar per workflow, give the HubSpot token read access plus notes and tasks, and keep the sales channel private.

**Limits.** Reads one person's calendar and mailbox. Sees email subjects and previews, not full bodies or attachments. A citation shows where a suggestion came from, not that it is a good one. Company matching by domain misses subsidiaries.

## Measure it

- Share of external meetings briefed before they start
- At-risk meetings per week
- Suggestions removed by the source check
- Representatives' rating of briefs

## Sources

- [HubSpot CRM search API](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm). Search by association, the IN operator and rate limits.
- [HubSpot associations guide](https://developers.hubspot.com/docs/guides/api/crm/associations/associations-v4). Association type ids for notes and tasks.
- [Google Calendar events.list](https://developers.google.com/workspace/calendar/api/v3/reference/events/list). Time window and single events.
- [Google Calendar event resource](https://developers.google.com/workspace/calendar/api/v3/reference/events). Guest and status fields.
- [Gmail users.messages.get](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/get). Metadata format.
- [n8n template: auto-generate meeting attendee research](https://n8n.io/workflows/3796). A common approach: research the attendee and email it, without CRM risk checks.
