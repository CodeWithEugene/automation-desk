# Call notes to CRM, applying only what the notes say

When a call ends it writes a note and follow-up task to HubSpot, updates the deal only where a quote from the notes supports the value, and asks the representative before changing money, skipping stages or closing.

![Flow of Call notes to CRM, applying only what the notes say: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** sales, crm, hubspot, calls, claude, webhook

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/call-notes-to-crm/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin call-notes-to-crm` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Representatives write a few lines after a call and the CRM stays stale, or an assistant fills fields from a transcript and nobody can tell which values were heard and which were guessed. A wrong amount or stage goes straight into the forecast.

**Who it helps:** Account executives, Sales operations, Sales managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The note is typed into the CRM later or never | The call tool posts the notes and the record is updated in the same run |
| An extracted value overwrites the deal with no check | Each value needs a quote that is in the notes; an amount also needs the figure in the quote |
| One wrong extraction changes the forecast | Changing an amount, a long date move, skipping a stage or closing needs the representative's yes |
| The agreed next step is forgotten | A dated task is created once, and not again if it is already open |

## How it works

**Trigger.** A dialer or notes tool posts callId, ownerEmail, contactEmail, startedAt, durationSec and notes. Repeated deliveries, calls under 60 seconds and notes under 40 characters are logged as skipped.

1. **Screen the call** (decision). Skips repeated webhooks and calls with nothing in them.
2. **Match the records** (fetch). Finds the contact, open deals, open tasks and pipeline stages. An unknown contact goes back to the representative.
3. **Extract fields** (ai). Claude returns a summary and values, each with a quote.
4. **Check against the notes** (logic). Drops unsupported values and sorts the rest into apply or ask.
5. **Write the record** (action). Adds the note, creates the task and applies safe deal changes.
6. **Confirm the rest** (human). The representative approves or refuses the held changes in Slack.
7. **Log** (store). Records the call id so a repeat delivery does nothing.

### Decision rules

- A value is used only if its quote, at least 10 characters, is in the notes. Case and spacing are ignored.
- An amount must appear in its quote as a figure, such as 64,000 or 64k.
- An empty amount is filled. Changing an existing amount needs approval.
- A close date must be a real date on or after the call. A move of up to 30 days applies, a longer one needs approval.
- One stage forward into an open stage applies. Skips, steps back and closing need approval.
- Without an agreed date a task is due two working days after the call. A task with the same subject that is still open is not repeated.
- With no open deal, or more than one, the note goes on the contact and no deal field changes.
- With no usable summary, a person gets a task holding the original notes.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `call` | {id, contactEmail, owner, startedAt, notes} | Webhook | yes |  |
| `contact` | {id, name} | HubSpot search by email | yes |  |
| `deals, stages, openTasks` | arrays | HubSpot | yes |  |
| `ai` | extracted fields with quotes, or {error} | Claude | yes | Checked before use |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `outcome` | deal, contact or manual | Routing |  |
| `properties` | object | HubSpot deal | Applied without asking |
| `heldProperties` | object | HubSpot deal after approval |  |
| `task` | {subject, due, agreed} or null | HubSpot task |  |
| `note` | text | HubSpot note | Includes the original notes |

### Example

Recorded run: date and one stage forward apply, the new amount waits for the rep.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T09:00:00.000Z",
  "call": {
    "id": "call-881",
    "contactEmail": "grace@umoja.example",
    "owner": "amina@ourcompany.example",
    "startedAt": "2026-03-10T11:00:00+03:00",
    "notes": "Spoke with Grace. They now want 20 shops, not 12, so the total comes to 64,000. She asked us to move signature to 15 April. We agreed I will send the revised quote by Friday 13 March. She is worried the Kisumu till sync still fails. Legal review has started."
  },
  "contact": {
    "id": "501",
    "name": "Grace Achieng"
  },
  "deals": [
    {
      "id": "9001",
      "name": "Umoja renewal 2026",
      "amount": 48000,
      "closeDate": "2026-03-31",
      "stage": "presentationscheduled",
      "pipeline": "default"
    }
  ],
  "stages": [
    {
      "id": "appointmentscheduled",
      "label": "Appointment scheduled",
      "order": 0,
      "closed": false,
      "pipeline": "default"
    },
    {
      "id": "presentationscheduled",
      "label": "Presentation scheduled",
      "order": 1,
      "closed": false,
      "pipeline": "default"
    },
    {
      "id": "contractsent",
      "label": "Contract sent",
      "order": 2,
      "closed": false,
      "pipeline": "default"
    },
    {
      "id": "closedwon",
      "label": "Closed won",
      "order": 3,
      "closed": true,
      "pipeline": "default"
    }
  ],
  "openTasks": [
    "Share security answers"
  ],
  "ai": {
    "summary": "Grace wants to expand to 20 shops and move signature to April. A revised quote is due.",
    "nextStep": "Send the revised quote",
    "nextStepQuote": "I will send the revised quote by Friday 13 March",
    "dueDate": "2026-03-13",
    "amount": 64000,
    "amountQuote": "the total comes to 64,000",
    "closeDate": "2026-04-15",
    "closeDateQuote": "move signature to 15 April",
    "stage": "contractsent",
    "stageQuote": "Legal review has started",
    "objections": [
      {
        "text": "Till sync in Kisumu still fails",
... 12 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "outcome": "deal",
  "route": 0,
  "dealId": "9001",
  "task": {
    "subject": "Send the revised quote",
    "due": "2026-03-13",
    "agreed": true
  },
  "properties": {
    "closedate": "2026-04-15",
    "dealstage": "contractsent"
  },
  "heldProperties": {
    "amount": "64000"
  },
  "changes": [
    "close date 2026-03-31 → 2026-04-15",
    "stage Presentation scheduled → Contract sent"
  ],
  "held": [
    "amount 48000 → 64000"
  ],
  "rejected": [],
  "note": "Call of 2026-03-10 with Grace Achieng (summary written by AI)\nGrace wants to expand to 20 shops and move signature to April. A revised quote is due.\n\nNext step: Send the revised quote (due 2026-03-13)\n\nObjections:\n• Till sync in Kisumu still fails\n\nOriginal notes:\nSpoke with Grace. They now want 20 shops, not 12, so the total comes to 64,000. She asked us to move signature to 15 April. We agreed I will send the revised quote by Friday 13 March. She is worried the Kisumu till sync still fails. Legal review has started."
}
```

</details>

## The AI step

Summarises the notes and extracts next step, amount, close date, stage and objections

**Guardrail:** Notes are labelled as data, every value needs a verbatim quote, stages must be real ids, and money, skips and closing need a person

## Set it up

1. Create a Google Sheet tab Calls with the columns callId, status, detail, loggedAt.
2. Connect HubSpot and Slack and set a header secret on the webhook.
3. Point your dialer or notes form at the webhook with the six fields.
4. Check your pipeline stage order in HubSpot: the one-step rule uses it.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Call finished | webhook | yes |
| Settings | set | no |
| Read call log | googleSheets | yes |
| Screen call | code | no |
| Worth logging? | if | no |
| Log skipped | googleSheets | yes |
| Find rep in Slack | httpRequest | yes |
| Find contact | httpRequest | yes |
| Contact found? | if | no |
| Ask rep to add contact | slack | yes |
| Log unmatched | googleSheets | yes |
| Open deals | httpRequest | yes |
| Open tasks | httpRequest | yes |
| Deal stages | httpRequest | yes |
| Extract from notes request | httpRequest | yes |
| Extract from notes | code | no |
| Build input | code | no |
| Check against notes | code (logic.js) | no |
| Route call | switch | no |
| Note on deal | httpRequest | yes |
| Note on contact | httpRequest | yes |
| Task to log by hand | httpRequest | yes |
| Tell rep to log by hand | slack | yes |
| Next step to create? | if | no |
| Create follow-up task | httpRequest | yes |
| Safe changes? | if | no |
| Update deal | httpRequest | yes |
| Changes to confirm? | if | no |
| Ask rep to confirm | slack | yes |
| Confirmed? | if | no |
| Apply confirmed changes | httpRequest | yes |
| Send recap | slack | yes |
| Log call | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `MAX_CLOSE_DATE_MOVE_DAYS`, `MIN_CHARS`, `MIN_SECONDS`, `SALES_CHANNEL`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/sales-crm/call-notes-to-crm/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin call-notes-to-crm -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/call-notes-to-crm` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Screen the call | Webhook and Filter | Webhooks and Filter |
| Match the records | HubSpot | HubSpot |
| Extract fields | HTTP to Claude | AI by Zapier |
| Check against the notes | HTTP to serve.py | Webhooks to serve.py |
| Write the record | HubSpot | HubSpot |
| Confirm the rest | Slack | Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses or fails | A task with the original notes is created and the representative is told |
| No contact has that email | The representative is asked to add it. The call can be sent again |
| Nobody answers the approval | In n8n the run waits, then treats it as no if you set a limit. Held changes are not applied |
| A HubSpot write fails | The run stops before the log row, so redelivery repeats it. A note may then appear twice |

**Running it twice.** The call id is logged last. A logged or skipped id is ignored; an unmatched one may be retried. Open tasks are compared by subject.

**Security and privacy.** The webhook needs a header secret. Notes go to Claude and HubSpot; tell people if calls are summarised by AI, and do not send notes you may not share.

**Limits.** A quote proves the words were written, not that they are true or were read in the right sense. Works on the notes or transcript you send; it does not transcribe audio. Quotes are matched as written, so a paraphrase is rejected. The Python and Rust versions stop at the approval and repeat earlier writes when rerun with --approve.

## Measure it

- Share of calls logged the same day
- Held changes approved
- Values rejected for lack of support
- Tasks completed by their due date

## Sources

- [HubSpot deals API](https://developers.hubspot.com/docs/api-reference/latest/crm/objects/deals/guide). Updating dealstage, amount and closedate.
- [HubSpot pipelines API (v3)](https://developers.hubspot.com/docs/api-reference/legacy/crm/pipelines/guide). Deal pipelines and stages.
- [HubSpot associations guide](https://developers.hubspot.com/docs/guides/api/crm/associations/associations-v4). Association type ids.
- [HubSpot CRM search API](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm). Search by associated contact.
- [n8n template: AI call summary to HubSpot and follow-up task](https://n8n.io/workflows/8966). A common approach: summarise, create a task and update contact fields.
