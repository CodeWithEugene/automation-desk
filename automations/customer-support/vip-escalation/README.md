# VIP ticket escalation with reply deadlines

Grades tickets from key accounts, pages when it must, and keeps checking for a real reply, going to the lead and then the director.

![Flow of VIP ticket escalation with reply deadlines: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** vip, escalation, zendesk, pagerduty, sla

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/vip-escalation/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin vip-escalation` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A key account reports an outage in the same queue as everybody else. A trigger raises the priority and posts an alert, and after that nothing checks whether anyone answered. Night and weekend tickets are the ones that slip.

**Who it helps:** Support leads, Account managers of enterprise customers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Agents spot the big customer by memory | The account sheet sets the tier and the reply target |
| An alert is posted and forgotten | The ticket is read again at the deadline |
| Every VIP ticket pages somebody | Only outages and out-of-hours platinum problems page |
| Zendesk updates fire the same alert again | A ticket is escalated again only if it got worse |

## How it works

**Trigger.** A Zendesk trigger on new and updated tickets.

1. **Ticket changes** (trigger). Receives the ticket ID.
2. **Collect the facts** (fetch). Ticket, replies, other open tickets, account tier and earlier escalations.
3. **Grade the ticket** (logic). Severity and reply deadlines in working or calendar time.
4. **Escalate** (action). Raises priority, pages, posts and emails the account manager.
5. **Check at the deadline** (decision). Looks for a public reply from staff.
6. **Lead, then director** (human). Goes up a level each time a deadline passes.
7. **Record** (store). Logs skipped, escalated, answered and missed.

### Decision rules

- Only platinum and gold accounts. A vip tag counts as gold when the account row is missing.
- Solved tickets and tickets with a public reply from staff are skipped.
- Urgent priority or words such as outage or down are severity 1. High priority or words such as error or broken are severity 2. The rest is severity 3.
- Three or more open tickets from the organisation raise the severity by one.
- A ticket is escalated again only at a worse severity.
- Reply targets in minutes: platinum 15, 60, 240; gold 30, 120, 480.
- Severity 3 counts only working time, Monday to Friday 09:00 to 17:00 UTC.
- Severity 1 pages. Severity 2 pages only for platinum outside working time.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `ticket` | {id, subject, description, priority, status, tags} | Zendesk | yes |  |
| `account` | {name, tier, manager} or null | Accounts tab | no |  |
| `comments` | array of {public, fromAgent} | Zendesk | yes |  |
| `openCount` | number | Zendesk organisation tickets | no |  |
| `log` | array of {severity} | Escalations tab | no |  |
| `settings` | object | Settings | yes |  |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action` | escalate or skip | Routing |  |
| `severity` | 1, 2 or 3 | Zendesk and log |  |
| `ackBy and finalBy` | ISO time | Wait steps |  |
| `page` | boolean | PagerDuty |  |
| `summary` | text | Slack and Gmail |  |

### Example

recorded ticket.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T10:00:00.000Z",
  "ticket": {
    "id": 901,
    "subject": "Production is down",
    "description": "Nobody can work",
    "priority": "normal",
    "status": "open",
    "tags": []
  },
  "account": {
    "name": "Northwind Example",
    "tier": "platinum",
    "manager": "alex@example.com"
  },
  "comments": [
    {
      "public": true,
      "fromAgent": false
    }
  ],
  "openCount": 1,
  "log": [],
  "settings": {
    "pileUp": 3,
    "ackMinutes": {
      "platinum": [
        15,
        60,
        240
      ],
      "gold": [
        30,
        120,
        480
      ]
    },
    "fallbackManager": "cs-team@example.com"
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "action": "escalate",
  "reason": "says \"down\"",
  "tier": "platinum",
  "severity": 1,
  "ackBy": "2026-12-29T10:15:00.000Z",
  "finalBy": "2026-12-29T10:30:00.000Z",
  "page": true,
  "priority": "urgent",
  "summary": "Severity 1 platinum ticket 901 from Northwind Example: Production is down (says \"down\"). Reply due 2026-12-29T10:15Z.",
  "accountManager": "alex@example.com"
}
```

</details>

## Set it up

1. Create a Google Sheet with tabs Accounts (orgId, name, tier, manager) and Escalations (ticketId, severity, outcome, detail, at).
2. Add a Zendesk trigger that posts ticket_id for new and updated tickets, with a header secret.
3. Connect PagerDuty, Slack and Gmail and set the service ID and channels.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Ticket changed | webhook | yes |
| Settings | set | no |
| Fetch ticket | httpRequest | yes |
| Fetch replies | httpRequest | yes |
| Fetch organisation tickets | httpRequest | yes |
| Read accounts | googleSheets | yes |
| Read escalation log | googleSheets | yes |
| Build input | code | no |
| Grade the ticket | code (logic.js) | no |
| Escalate? | if | no |
| Record why not | googleSheets | yes |
| Raise priority | httpRequest | yes |
| Page now? | if | no |
| Page on-call | pagerDuty | yes |
| Tell the VIP channel | slack | yes |
| Email account manager | gmail | yes |
| Log escalation | googleSheets | yes |
| Wait for first deadline | wait | no |
| Read replies again | httpRequest | yes |
| Answered in time? | if | no |
| Log answered in time | googleSheets | yes |
| Escalate to the lead | slack | yes |
| Wait for second deadline | wait | no |
| Read replies once more | httpRequest | yes |
| Answered after the lead? | if | no |
| Log late answer | googleSheets | yes |
| Email the director | gmail | yes |
| Log missed target | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `PAGERDUTY_AUTHORIZATION`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_USER` in the environment.
Optional settings: `ACK_MINUTES`, `DIRECTOR_EMAIL`, `FALLBACK_MANAGER`, `LEAD_CHANNEL`, `PAGERDUTY_FROM`, `PAGERDUTY_SERVICE`, `PILE_UP`, `SHEET_ID`, `VIP_CHANNEL`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/vip-escalation/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin vip-escalation -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/vip-escalation` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Ticket changes | Zendesk webhook | Zendesk |
| Collect the facts | Zendesk, Google Sheets | Zendesk, Google Sheets |
| Grade the ticket | HTTP to serve.py | Webhooks to serve.py |
| Escalate | Zendesk, PagerDuty, Slack, Gmail | Zendesk, PagerDuty, Slack, Gmail |
| Check at the deadline | Sleep and Zendesk | Delay and Zendesk |
| Lead, then director | Slack, Gmail | Slack, Gmail |
| Record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The organisation ticket list fails | The count is zero and the run continues |
| Zendesk or Gmail fails | The execution fails. Set an n8n error workflow so someone is told |
| Two updates arrive at once | Both can escalate before either is logged. PagerDuty refuses a second incident with the same key while one is open. The run goes on and the Slack message says so |
| The workflow is restarted during a wait | n8n keeps waiting executions. The Python and Rust versions lose the wait |

**Running it twice.** The log is read before escalating. The PagerDuty incident key is the ticket ID. Updating the priority can fire the Zendesk trigger again, which the log or the key absorbs.

**Security and privacy.** Protect the webhook with a header secret. Account tiers and summaries stay in Zendesk, Slack and email.

**Limits.** One working-hours calendar in UTC with no holidays. Severity comes from English words. The reply targets are examples; use the ones in your contracts. Zendesk's docs do not say that include=users on ticket comments returns the authors with their roles; check one ticket, or agent replies are not recognised.

## Measure it

- Share of VIP tickets answered before the first deadline
- Pages per week
- Director emails per month

## Sources

- [Zendesk Tickets API](https://developer.zendesk.com/api-reference/ticketing/tickets/tickets/). Organisation tickets, priority update.
- [Zendesk Ticket Comments API](https://developer.zendesk.com/api-reference/ticketing/tickets/ticket_comments/). Public flag and the users side-load.
- [PagerDuty create incident](https://docs.pagerduty.com/developer/api/reference/rest/incidents/create-incident). Request body and From header.
- [n8n template: escalate VIP Zendesk tickets](https://n8n.io/workflows/14530). An alert-and-summary approach without a follow-up check.
