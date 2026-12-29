# Support ticket triage with checked evidence

Reads each new Zendesk ticket, picks the team and priority, proves every reason with a quote from the ticket, and asks a person whenever the proof is missing.

![Flow of Support ticket triage with checked evidence: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** zendesk, triage, routing, claude, on-call

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/ticket-triage/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin ticket-triage` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

New tickets land in one queue and somebody has to read each one to decide who gets it and how fast. Customers write URGENT on password questions and mention lost data in the fourth paragraph. Keyword rules miss both. A language model reads better, but it can be sure and wrong, it can be talked round by text in the ticket, and a wrong label hides a serious ticket in a slow queue. Meanwhile an agent may already have picked the ticket up.

**Who it helps:** Support leads, On-call engineers, Support operations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A person opens every ticket to choose a team | Clear tickets are routed at once and only doubtful ones reach the triage lead |
| Priority follows whoever shouts loudest | High and urgent need a verified quote such as lost data. Tone alone changes nothing |
| One outage produces fifty separate pages | Outage reports that match an open incident are tagged with it and do not page again |
| An urgent ticket sits because everyone assumes someone else has it | The owner is checked after 15 minutes and managers are told if there is none |

## How it works

**Trigger.** A Zendesk trigger posts ticket_id when a ticket is created, or when the customer replies and the tag triaged is still missing. Finished, owned and machine-written tickets are logged as skipped.

1. **Ticket event** (trigger). A Zendesk webhook sends the ticket number.
2. **Screen** (decision). Skips tickets that are tagged triaged, owned, solved, or automatic replies.
3. **Gather context** (fetch). Reads the comments, the customer's support tier, their recent tickets and the open incidents on the status page.
4. **Classify** (ai). Claude names a category and lists facts such as data loss, each with the exact words that show it.
5. **Check and decide** (logic). Looks up every quote in the ticket, checks team and incident, then sets priority by fixed rules.
6. **Alert on-call** (action). Urgent tickets reach on-call in Slack before anything else happens.
7. **Ask the triage lead** (human). Doubtful tickets show the suggestion with the reasons for doubt. No, or silence for 2 hours, sends the ticket to the manual queue.
8. **Update the ticket** (action). Sets team, priority and tags and adds a private note, unless somebody changed the ticket in the meantime.
9. **Log** (store). Records outcome and confidence for later comparison with where the ticket ended up.
10. **Check the owner** (decision). Looks at urgent tickets again after 15 minutes and tells managers if nobody has taken them.

### Decision rules

- A signal counts only if its quote of 8 or more characters is found in the ticket. Case, spacing and curly quotes are ignored.
- Urgent: a verified report of data loss, a security breach, or an outage that is not on the status page yet. It pages even when other checks fail, because a false page costs less than a missed one.
- High: many users blocked, a payment problem, or an outage that matches an open incident. Otherwise normal, and low for how-to questions and feature requests.
- An enterprise customer moves up one step from low or normal, so the tier alone never makes a ticket urgent.
- A person decides when Claude gave no answer, confidence is below 0.8, a quote cannot be found, the category has no team, two teams are needed, the ticket is marked urgent without evidence, or it has no text.
- A verified security report goes to the security team whatever category was suggested.
- The same subject from the same person in the last 7 days, still open, is marked as a possible duplicate. Tickets are never merged automatically.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `ticket` | {id, subject, text, priority, groupId, tags, updatedAt} | Zendesk | yes | text holds only the customer's own public comments, cut at 8,000 characters |
| `customer` | {name, tier} | Zendesk organisation | yes | tier comes from the organisation field support_tier and is standard when empty |
| `recentTickets` | array of {id, subject, status, createdAt} | Zendesk | yes | Same requester. Used to spot duplicates |
| `incidents` | array of {id, name, url} | Statuspage | yes | Open incidents only |
| `answer` | {category, secondCategory, confidence, signals, incidentId, summary} | Claude | yes | Each signal has a kind and a quote |
| `settings` | object | Settings | yes | Team for each category, minConfidence (0.8), duplicateDays (7), priorityTiers |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `route` | auto, review or urgent | Routing |  |
| `category and groupId` | text and number | Zendesk | The triage group when no team matches |
| `priority` | low, normal, high or urgent | Zendesk | Never lower than the ticket already has |
| `addTags` | array | Zendesk | triaged, the category, a matching incident, possible-duplicate |
| `note` | text | Private comment | Summary, quotes and open doubts |
| `message` | text | Slack | Customer text is escaped |
| `issues` | array | Slack and Google Sheet | Why a person should look |

### Example

Data loss during a known outage pages on-call, and the outage itself does not.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-03T09:12:00.000Z",
  "ticket": {
    "id": 4821,
    "subject": "Fwd: Orders missing since this morning",
    "text": "Hi,\n\nSince 8am none of our branches can open the orders page, it just shows error 502.\nWorse, the orders we entered yesterday afternoon are gone from the export.\n\nPlease call me, this is urgent.",
    "priority": null,
    "groupId": null,
    "tags": [
      "email"
    ],
    "updatedAt": "2026-03-03T09:11:42Z"
  },
  "customer": {
    "name": "Brightwell Foods",
    "tier": "enterprise"
  },
  "recentTickets": [
    {
      "id": 4821,
      "subject": "Fwd: Orders missing since this morning",
      "status": "new",
      "createdAt": "2026-03-03T09:11:20Z"
    },
    {
      "id": 4790,
      "subject": "Orders missing since this morning",
      "status": "open",
      "createdAt": "2026-03-03T08:05:00Z"
    },
    {
      "id": 4102,
      "subject": "Orders missing since this morning",
      "status": "solved",
      "createdAt": "2026-03-01T10:00:00Z"
    }
  ],
  "incidents": [
    {
      "id": "7k2m",
      "name": "Orders page returns errors",
      "url": "https://stspg.example.com/7k2m"
    }
  ],
  "answer": {
    "category": "technical",
    "secondCategory": null,
    "confidence": 0.94,
    "signals": [
      {
        "kind": "service_down",
        "quote": "none of our branches can open the orders page"
      },
      {
        "kind": "data_loss",
        "quote": "the orders we entered yesterday afternoon are gone"
      }
    ],
    "incidentId": "7k2m",
    "summary": "The orders page fails with error 502 in every branch and yesterday's orders are missing from the export."
  },
  "settings": {
    "zendeskUrl": "https://example.zendesk.com",
    "triageGroupId": 9000,
    "categories": [
      {
        "name": "billing",
        "groupId": 9001
      },
      {
... 27 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "ticketId": 4821,
  "route": "urgent",
  "category": "technical",
  "groupId": 9002,
  "priority": "urgent",
  "summary": "The orders page fails with error 502 in every branch and yesterday's orders are missing from the export.",
  "issues": [],
  "duplicateIds": [
    4790
  ],
  "incidentId": "7k2m",
  "signals": [
    "service_down",
    "data_loss"
  ],
  "addTags": [
    "triaged",
    "cat-technical",
    "incident-7k2m",
    "possible-duplicate"
  ],
  "note": "Automatic triage: technical, urgent priority.\nSummary: The orders page fails with error 502 in every branch and yesterday's orders are missing from the export.\nCustomer: Brightwell Foods (enterprise)\nservice_down: \"none of our branches can open the orders page\"\ndata_loss: \"the orders we entered yesterday afternoon are gone\"\nKnown incident: Orders page returns errors https://stspg.example.com/7k2m\nPossible duplicate of #4790",
  "message": "Ticket 4821 from Brightwell Foods (enterprise): technical, urgent priority\nThe orders page fails with error 502 in every branch and yesterday's orders are missing from the export.\n> service_down: \"none of our branches can open the orders page\"\n> data_loss: \"the orders we entered yesterday afternoon are gone\"\nKnown incident: Orders page returns errors https://stspg.example.com/7k2m\nPossible duplicate of #4790\nhttps://example.zendesk.com/agent/tickets/4821"
}
```

</details>

## The AI step

Claude picks a category, copies out the sentences that show business impact, matches the ticket to an open incident and writes a one-line summary.

**Guardrail:** The model never sets priority, sends a reply or closes anything. Its quotes, category and incident number are checked by code, and an answer that fails a check goes to a person. The ticket is passed as data with an instruction to ignore commands in it.

## Set it up

1. In Zendesk create a webhook to the n8n URL with a header secret, and a trigger for new tickets and customer replies where the tags do not contain triaged. Send {"ticket_id": "{{ticket.id}}"}.
2. Add a text field with the key support_tier to organisations, and put your group numbers in Settings.
3. Point statusUrl at your Statuspage. With another provider, replace that request.
4. Create a Google Sheet with a tab Triage: loggedAt, ticketId, outcome, category, priority, confidence, reasons.
5. Connect Zendesk, Anthropic, Slack and Google Sheets. For Python and Rust, ZENDESK_EMAIL_TOKEN is the agent address followed by /token.
6. Start with minConfidence at 1.1 so that every ticket goes to the triage lead except proven emergencies. Lower it once the suggestions hold up.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Ticket event | webhook | yes |
| Settings | set | no |
| Fetch ticket | httpRequest | yes |
| Screen ticket | code | no |
| Needs triage? | if | no |
| Log skipped | googleSheets | yes |
| Fetch comments | httpRequest | yes |
| Fetch organisations | httpRequest | yes |
| Fetch recent tickets | httpRequest | yes |
| Fetch open incidents | httpRequest | yes |
| Wait for context | merge | no |
| Prepare ticket text | code | no |
| Classify ticket request | httpRequest | yes |
| Classify ticket | code | no |
| Build input | code | no |
| Triage rules | code (logic.js) | no |
| Route | switch | no |
| Alert on-call | slack | yes |
| Ask triage lead | slack | yes |
| Recheck ticket | httpRequest | yes |
| Settle review | code | no |
| Still ours? | if | no |
| Log overtaken | googleSheets | yes |
| Write update | code | no |
| Apply triage | httpRequest | yes |
| Log triage | googleSheets | yes |
| Was it urgent? | if | no |
| Give on-call 15 minutes | wait | no |
| Recheck owner | httpRequest | yes |
| Nobody took it? | if | no |
| Escalate to managers | slack | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `CATEGORIES`, `DUPLICATE_DAYS`, `MANAGER_CHANNEL`, `MIN_CONFIDENCE`, `ONCALL_CHANNEL`, `PRIORITY_TIERS`, `SHEET_ID`, `STATUS_URL`, `TRIAGE_CHANNEL`, `TRIAGE_GROUP_ID`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/ticket-triage/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin ticket-triage -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/ticket-triage` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Ticket event | Webhooks | Webhooks by Zapier |
| Screen | Zendesk and Filter | Zendesk and Filter |
| Gather context | Zendesk and HTTP | Zendesk and Webhooks |
| Classify | Anthropic Claude | Anthropic (Claude) |
| Check and decide | HTTP to serve.py | Webhooks to serve.py |
| Alert on-call | Slack | Slack |
| Ask the triage lead | Slack | Slack |
| Update the ticket | Zendesk | Zendesk |
| Log | Google Sheets | Google Sheets |
| Check the owner | Sleep and Zendesk | Delay and Zendesk |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude is down or declines the ticket | The triage lead is asked in Slack and sees the reason. Whatever they answer, the ticket goes to the triage group. Nothing is paged, because no emergency could be read |
| An agent or customer changes the ticket during the run | Zendesk answers 409 to the safe update and nothing is overwritten. A customer reply fires the trigger again |
| A real emergency is described without a clear sentence | No signal is verified, so it is not paged. Low confidence usually sends it to the triage lead. Review missed cases each month |
| The status page is down | The request is tried three times in n8n, then the run fails and the ticket stays untagged in the default queue. Set an n8n error workflow, and keep a Zendesk view of untagged tickets |
| A ticket contains only a screenshot | There is no text to check, so a person is asked |

**Running it twice.** The tag triaged is written in the same update as the team and priority, so a second event is skipped. If the update fails, a repeated run can alert on-call a second time.

**Security and privacy.** Ticket text goes to the Claude API, so check your data agreement first and turn on Zendesk's card number redaction. Internal notes are never sent. The webhook needs a header secret. Use a Zendesk agent account that cannot delete tickets.

**Limits.** The confidence figure is the model's own estimate and is not calibrated. 0.8 is a starting point to adjust from your log. Attachments and images are not read. A quote proves that the customer wrote the words, not that they are true. The category list is written in the schema and in Settings, so change both.

## Measure it

- Share of tickets moved to another group after triage
- Share sent to the triage lead
- Minutes from arrival to first owner, by priority
- Urgent tickets that were found late

## Sources

- [Claude docs: ticket routing guide](https://platform.claude.com/docs/en/about-claude/use-case-guides/ticket-routing). Covers emotion overriding intent and several issues in one ticket, and suggests measuring the rerouting rate.
- [Zendesk: intelligent triage use cases and workflows](https://support.zendesk.com/hc/en-us/articles/5222280338202-Intelligent-triage-use-cases-and-workflows). The built-in paid alternative, which routes by topic, sentiment and language, and leaves the confidence limit to you.
- [Zendesk: creating and updating tickets](https://developer.zendesk.com/documentation/ticketing/managing-tickets/creating-and-updating-tickets/). How safe_update and updated_stamp prevent overwriting another change.
- [Zendesk API: ticket comments](https://developer.zendesk.com/api-reference/ticketing/tickets/ticket_comments/). Fields that separate public replies from internal notes.
- [Claude docs: structured output schema rules](https://platform.claude.com/docs/en/build-with-claude/structured-outputs/schema-rules). Number ranges are not supported in the schema, so the confidence range is checked in code.
- [n8n template 3868: ticket triage with Jira and AI](https://n8n.io/workflows/3868). A popular simpler version.
