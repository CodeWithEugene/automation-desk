# Support ticket to engineering bug

Turns a flagged Zendesk ticket into one well-described Jira bug, or links it to the bug that already exists, and sends it back to the agent when the facts are missing or the fix has shipped.

![Flow of Support ticket to engineering bug: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** zendesk, jira, bug-reports, escalation, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/support-to-engineering-bug/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin support-to-engineering-bug` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Agents file bugs by hand. The same fault gets five issues, each with one customer, so nobody sees how many people it hurts. Half the issues lack a version or steps, and engineering has to ask for what the ticket already says or never asked. Some faults were fixed last week, and some came back after a fix. The copied text also carries phone numbers and e-mail addresses into a tool where they do not belong.

**Who it helps:** Support teams that escalate to engineering, Support engineers, Product engineering leads.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every agent opens a new issue for the same fault | Jira is searched first, and a match with the same error text gets a link and a comment |
| Engineers return issues that lack steps or a version | A ticket without proof of steps, symptom and environment goes back with a ready question for the customer |
| Nobody counts how many customers a bug affects | Customers are counted per issue, and the fifth one raises the priority |
| A fault that was fixed is reported as new | Release dates decide between asking for an update and filing a regression |

## How it works

**Trigger.** A Zendesk trigger calls the webhook with the ticket ID when an agent adds the tag escalate-bug.

1. **Agent flags a bug** (trigger). The tag escalate-bug starts the run.
2. **Check the ticket** (decision). Stops when the ticket is already linked to an issue, is solved, or lost its tag. The reason is logged.
3. **Extract a bug report** (ai). Claude lists steps, symptom, expected result, environment, workaround and error text, with a quote for each.
4. **Search Jira** (fetch). Looks for bugs that mention the error text or the search terms.
5. **Compare with known bugs** (ai). Claude answers yes, no or unsure for each candidate.
6. **Decide** (decision). Checks every quote, compares error texts, reads release dates and counts customers.
7. **Ask when it may be the same bug** (human). A support lead says yes to link or no to file a new issue.
8. **File or link** (action). Creates the bug or comments on the known one, adds a link back to the ticket and puts the ticket on hold.
9. **Tell engineering** (action). Posts only regressions, blocked customers, closed issues that are reported again, and issues that reach the customer limit.
10. **Return to the agent** (action). Adds a private note with the missing facts and a draft question, or with the fix.
11. **Log** (store). Records each decision and each link between a ticket and an issue.

### Decision rules

- A fact counts only when its quote of at least 5 characters is in the conversation.
- The ticket is linked without asking when Claude says yes and the issue contains the same error text of at least 8 characters.
- Without the same error text, a yes or unsure goes to a support lead.
- Steps, symptom and environment are required for a new issue. A ticket that clearly matches a known bug is linked even when they are missing.
- A matching issue that is fixed: the customer last wrote on or before the release day, so ask them to update. They wrote later, so file a regression linked to the old issue.
- Fixed but not in a released version still counts as open.
- Closed with another resolution, such as Won't Do: the agent is told and nothing is filed.
- Priority is high when the customer cannot work and no workaround is known.
- An issue is raised to high once, when the number of customers goes from below 5 to 5. Two tickets from one organisation count once.
- If Claude or the Jira search fails, nothing is filed. A person takes over.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `ticket` | {id, subject, tags, updatedAt, url, customerKey, tier, lastReportAt} | Zendesk | yes | customerKey is the organisation, or the requester when there is none |
| `conversation` | text | Zendesk | yes | Public replies and private notes, up to 12,000 characters |
| `report` | object or null | Claude | no | Steps, symptom, expected result, environment and workaround, each with a quote |
| `candidates` | list of {key, summary, description, done, resolution, resolvedAt, fixVersions} | Jira | yes | Up to 6 similar bugs, last updated first |
| `verdicts` | list of {key, same, reason} | Claude | yes | yes, no or unsure for each candidate |
| `links` | list of {ticketId, issueKey, customerKey} | Bug links tab | yes | Every ticket linked so far |
| `error` | text or null | Claude and Jira | no | Set when a step failed |
| `settings` | object | Settings | yes | Resolutions that mean fixed, and the customer count that raises priority (5) |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `outcome` | create, link, confirm, ask, fixed, closed or manual | Routing |  |
| `reason` | text | Escalation log | Why this outcome |
| `match` | {key, done, customers, raise} or null | Jira and Slack | The existing issue and how many customers it affects |
| `regressionOf` | issue key or null | Jira | The fixed issue that came back |
| `missing` | list | Agent | Facts the ticket does not contain |
| `priority` | high or medium | Jira | High when the customer cannot work and has no workaround |
| `issue` | {summary, description} | Jira | E-mail addresses and long numbers removed |
| `comment` | text | Known Jira issue |  |
| `question` | text | Support lead in Slack |  |
| `note` | text | Private note in Zendesk |  |

### Example

The fifth customer reports a known bug, so its priority goes up.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-14T10:00:00.000Z",
  "ticket": {
    "id": 5230,
    "subject": "Export fails",
    "tags": [
      "email",
      "escalate-bug"
    ],
    "updatedAt": "2026-04-14T09:55:00Z",
    "url": "https://example.zendesk.com/agent/tickets/5230",
    "customerKey": "org-910",
    "tier": "enterprise",
    "lastReportAt": "2026-04-14T09:30:00Z"
  },
  "conversation": "Customer: Hi, exporting the March timesheet fails. I open Reports, pick March and press Export to CSV. Then I only see EXPORT_TIMEOUT_504. We cannot run payroll without this file.\n\nAgent: Sorry about that. Which version are you on, and which browser?\n\nCustomer: Version 8.4.1 in Chrome 144 on Windows 11. You can call me on +254700000123 or write to amina@example.com.\n\nAgent: Reproduced with their account. It should download a CSV file. Smaller months work.",
  "error": null,
  "report": {
    "summary": "CSV export of a monthly timesheet times out",
    "steps": [
      {
        "text": "Open Reports and pick March",
        "quote": "I open Reports, pick March"
      },
      {
        "text": "Press Export to CSV",
        "quote": "press Export to CSV"
      }
    ],
    "actual": {
      "text": "Only the error EXPORT_TIMEOUT_504 appears",
      "quote": "I only see EXPORT_TIMEOUT_504"
    },
    "expected": {
      "text": "A CSV file downloads",
      "quote": "It should download a CSV file"
    },
    "environment": {
      "text": "Version 8.4.1, Chrome 144, Windows 11",
      "quote": "Version 8.4.1 in Chrome 144 on Windows 11"
    },
    "workaround": {
      "text": "",
      "quote": ""
    },
    "errorText": "EXPORT_TIMEOUT_504",
    "blocking": true
  },
  "candidates": [
    {
      "key": "APP-812",
      "summary": "Timesheet export fails for large months",
      "description": "Export to CSV ends with EXPORT_TIMEOUT_504 when a month has more than 5,000 rows.",
      "done": false,
      "resolution": "",
      "resolvedAt": "",
      "fixVersions": []
    },
    {
      "key": "APP-640",
      "summary": "CSV export has wrong column order",
      "description": "Columns are swapped in the CSV export.",
      "done": true,
      "resolution": "Done",
      "resolvedAt": "2026-01-20T10:00:00.000+0000",
      "fixVersions": [
        {
          "released": true,
          "releaseDate": "2026-02-02"
        }
... 55 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "ticketId": 5230,
  "outcome": "link",
  "reason": "same error text as APP-812",
  "match": {
    "key": "APP-812",
    "done": false,
    "customers": 5,
    "raise": true
  },
  "regressionOf": null,
  "missing": [],
  "priority": "high",
  "issue": {
    "summary": "CSV export of a monthly timesheet times out",
    "description": "*What happens*\nOnly the error EXPORT_TIMEOUT_504 appears\n\n*What should happen*\nA CSV file downloads\n\n*Steps to reproduce*\n1. Open Reports and pick March\n2. Press Export to CSV\n\n*Environment*\nVersion 8.4.1, Chrome 144, Windows 11\n\n*Error text*\nEXPORT_TIMEOUT_504\n\n*Workaround*\nNone known\n\n*Impact*\nThe customer cannot work. Plan: enterprise.\n\n*Source*\nhttps://example.zendesk.com/agent/tickets/5230"
  },
  "comment": "Another customer reports this. Plan: enterprise. They cannot work. Environment: Version 8.4.1, Chrome 144, Windows 11. https://example.zendesk.com/agent/tickets/5230",
  "question": "Ticket 5230 may be the same bug as APP-812.\n\nTicket: CSV export of a monthly timesheet times out\nAPP-812: Timesheet export fails for large months\nWhy: Same export fails with the same timeout code.\n\nIs it the same bug? Yes links the ticket. No files a new issue.",
  "note": ""
}
```

</details>

## The AI step

Claude reads the conversation and fills in a bug report with quotes. In a second call it compares the report with up to 6 existing bugs.

**Guardrail:** Code checks every quote against the conversation. Linking without a person also needs the same error text in both. A refusal or a failed call sends the ticket back to a person.

## Set it up

1. Create a Google Sheet with two tabs. Bug links: loggedAt, ticketId, issueKey, customerKey. Escalation log: loggedAt, ticketId, outcome, reason.
2. In Zendesk, turn on the On-hold status. Add a trigger that calls the webhook with {"ticket_id": "{{ticket.id}}"} when the tag escalate-bug is added.
3. Put your Zendesk and Jira addresses, project, issue type and priority IDs in Settings. The issue type must be called Bug or you must change the search.
4. If your organisations have a plan field with a key other than plan, change it in Read the ticket.
5. Connect Zendesk, Jira, Google Sheets, Slack and Anthropic, then flag a few old tickets whose issue you know.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Agent flags a bug | webhook | yes |
| Settings | set | no |
| Read bug links | googleSheets | yes |
| Known links | code | no |
| Fetch ticket | httpRequest | yes |
| Fetch conversation | httpRequest | yes |
| Read the ticket | code | no |
| Escalate now? | if | no |
| Log skipped | googleSheets | yes |
| Extract bug report request | httpRequest | yes |
| Extract bug report | code | no |
| Clean search terms | code | no |
| Report extracted? | if | no |
| Search Jira | httpRequest | yes |
| List candidates | code | no |
| Similar issues? | if | no |
| Compare issues request | httpRequest | yes |
| Compare issues | code | no |
| Build input | code | no |
| Decide escalation | code (logic.js) | no |
| Route | switch | no |
| Ask support lead | slack | yes |
| Same bug? | if | no |
| Create issue | jira | yes |
| Comment on known issue | jira | yes |
| Settle issue key | code | no |
| Record the link | googleSheets | yes |
| Link ticket in Jira | httpRequest | yes |
| Put ticket on hold | httpRequest | yes |
| Regression? | if | no |
| Relate to old issue | httpRequest | yes |
| Many customers now? | if | no |
| Raise priority | jira | yes |
| Tell engineering? | if | no |
| Post to engineering | slack | yes |
| Return to agent | httpRequest | yes |
| Automation stuck? | if | no |
| Warn support leads | slack | yes |
| Log decision | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `ENGINEERING_CHANNEL`, `FIXED_RESOLUTIONS`, `FLAG_TAG`, `HIGH_PRIORITY_ID`, `JIRA_BUG_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_PROJECT_KEY`, `JIRA_URL`, `MEDIUM_PRIORITY_ID`, `RAISE_AT_CUSTOMERS`, `SHEET_ID`, `SUPPORT_CHANNEL`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/support-to-engineering-bug/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin support-to-engineering-bug -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/support-to-engineering-bug` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Agent flags a bug | Zendesk | Zendesk |
| Check the ticket | Google Sheets and Filter | Google Sheets and Filter |
| Extract a bug report | Anthropic Claude | Anthropic (Claude) |
| Search Jira | Jira | Jira Software Cloud |
| Compare with known bugs | Anthropic Claude | Anthropic (Claude) |
| Decide | HTTP to serve.py | Webhooks to serve.py |
| Ask when it may be the same bug | Slack | Slack |
| File or link | Jira, Zendesk | Jira Software Cloud, Zendesk |
| Tell engineering | Slack | Slack |
| Return to the agent | Zendesk | Zendesk |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The Jira search is down | The run does not file a possible duplicate. The agent gets a note and support leads a message |
| Claude invents a step or a version | Its quote is not in the conversation, so the fact counts as missing |
| The agent edits the ticket during the run | Zendesk refuses the update because of the update stamp and the run fails visibly. The issue is already recorded, so a repeat is skipped and the agent sets the hold status by hand |
| Nobody answers the question in Slack | The run waits. Set a time limit on the node. No answer then counts as a new bug |
| The error text is generic | Texts such as Internal error can match the wrong bug. Claude must also say yes, and the Jira comment names the ticket so that engineers can unlink it |

**Running it twice.** The link between ticket and issue is recorded right after the Jira write, and a linked ticket is skipped. The link in Jira has a fixed global ID, so repeating it updates it. A crash between creating the issue and recording it can leave one unlinked issue, which the next run finds by its error text.

**Security and privacy.** The conversation goes to Claude and to nobody else. Words that contain an e-mail address or at least 9 digits are removed before anything goes to Jira. Phone numbers written with spaces, and names, can remain. Text from the ticket is cut to letters and digits before it enters the Jira query. Notes in Zendesk are private and no customer gets a message without an agent.

**Limits.** It does not tell customers when the fix ships and does not copy attachments. Jira search covers one project and the 6 bugs updated last among the matches. The customer count includes only tickets that went through this flow.

## Measure it

- Issues returned for missing facts
- Share of tickets linked instead of filed
- Customers per open bug
- Time from flag to issue

## Sources

- [Tray.ai: Escalation to engineering](https://tray.ai/automate/escalation-to-engineering/). How teams describe the problem: duplicate issues, retyped evidence and customers who hear last.
- [n8n template 1833: Sync Zendesk tickets with subsequent comments to Jira issues](https://n8n.io/workflows/1833). The common approach. It opens one issue for every ticket, with no search for duplicates.
- [Jira Cloud REST API: issue search and remote issue links](https://developer.atlassian.com/cloud/jira/platform/swagger.v3.json). Fields of search/jql, remotelink with globalId, issueLink and versions.
- [Zendesk Tickets API](https://developer.zendesk.com/api-reference/ticketing/tickets/tickets/). Status values, tags, safe_update and updated_stamp.
