# Closed-lost deal reactivation

Finds the lost deals whose reason for the loss no longer holds, and gives the rep an email draft that says what has changed.

![Flow of Closed-lost deal reactivation: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** win-back, pipeline, hubspot, claude, email

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/closed-lost-reactivation/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin closed-lost-reactivation` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Lost deals sit in the CRM, and the usual cure is one mass email to all of them after six months. It ignores why each deal was lost. A buyer who missed a feature should hear from you on the day it ships. A buyer who chose a competitor should hear nothing until their contract is close to renewal. The reason itself is often useless, because the field says Other while the real story is in the notes.

**Who it helps:** Sales teams, Sales managers, Revenue operations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Nobody goes back through old deals | Every Monday the 100 largest lost deals are checked against what has changed since |
| The loss reason says Other, or contradicts the notes | Claude reads the notes and must quote them. A contradiction goes to the owner instead of into an email |
| The same message goes to everyone | Each draft names the change that matters: a release, the budget season, a date the buyer gave, or an event at the company |
| People who opted out or are already in talks get a win-back email | Opt-outs, customers, open deals and recent conversations are left alone |

## How it works

**Trigger.** Every Monday at 05:00.

1. **Find lost deals** (trigger). Reads the largest lost deals with their reason and notes. An empty week is logged.
2. **Look for what has changed** (fetch). Reads releases, buying signals and earlier attempts, then the company and contacts of each deal.
3. **Read the loss notes** (ai). Claude names the reason, quotes the words that prove it, and picks out a date the buyer named.
4. **Choose who to approach** (decision). Checks the quote, applies the rule for that reason and leaves out everybody who should not be contacted.
5. **Ask the sales manager** (human). Shows the week's deals with the evidence. No, or no answer in four days, rests them for 28 days.
6. **Hand over to the reps** (action). Creates an email task with the draft on the deal and tells each rep.
7. **Repair unclear reasons** (action). Asks the owner to correct a missing or contradictory loss reason.
8. **Log everything** (store). Records attempts, refusals and questions, which sets the resting time.

### Decision rules

- Missing feature: ready when a release after the loss has a keyword that appears in the notes.
- Timing: ready 30 days before the date the buyer named, or 180 days after the loss.
- Budget: ready from 90 to 60 days before the budget year starts, at least 90 days after the loss, or on a signal.
- Competitor: ready 245 to 275 days after the loss, which is 90 to 120 days before a one-year contract renews, or on a signal after 180 days.
- Champion left and no decision: ready only on a signal. Bad fit is never contacted.
- A signal counts for 60 days. An attempt rests the company for 90 days, and three attempts are the end.
- Each rep gets at most three a week, the largest first, and each company at most one.
- The reason from the notes counts only if its quote is really in them. If it contradicts the CRM field, the owner is asked.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `deals` | array of {id, name, amount, lostOn, field, notes, ownerId, company, contacts, read} | HubSpot and Claude | yes | The 100 largest deals lost between 30 and 540 days ago |
| `releases` | array of {on, title, url, keywords} | Releases tab | no | Features that are live |
| `signals` | array of {companyId, on, event} | Signals tab | no | Funding, new leadership, mergers. Filled in by hand or by an intent-data tool |
| `history` | array of {dealId, companyId, outcome, on} | Reactivations tab | yes | Earlier attempts and refusals |
| `owners` | array of {id, name} | HubSpot | yes |  |
| `rules` | object | Settings | yes | Reason names, waiting times and limits |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `decisions` | array of {dealId, decision, reason, why, until} | Audit | ready, wait, skip or review for every deal |
| `ready` | array | HubSpot tasks | With the draft and the contact |
| `approval` | text | Sales manager | The week's list with the evidence |
| `repMessages` | array | Slack | One per rep |
| `reviews` | array | Slack | Deals whose reason must be corrected |

### Example

Three deals are ready, one reason is contradictory, one is too early, one is a bad fit.

<details><summary>Input</summary>

```json
{
  "now": "2026-10-05T05:00:00.000Z",
  "deals": [
    {
      "id": "601",
      "name": "Pwani Hotels",
      "amount": 36000,
      "lostOn": "2026-03-10",
      "field": "Missing feature",
      "notes": "Great fit, but they need offline mode for the reef sites.\nAsk again once the app works without signal.",
      "ownerId": "101",
      "company": {
        "id": "701",
        "customer": false,
        "openDeals": 0
      },
      "contacts": [
        {
          "email": "peter@pwani.example.com",
          "firstName": "Peter",
          "optedOut": true,
          "lastContactedOn": "2026-03-09"
        },
        {
          "email": "grace@pwani.example.com",
          "firstName": "Grace",
          "optedOut": false,
          "lastContactedOn": "2026-03-01"
        }
      ],
      "read": {
        "reason": "product_gap",
        "quote": "they need offline mode for the reef sites",
        "revisitOn": "",
        "revisitQuote": "",
        "missingFeature": "offline mode"
      }
    },
    {
      "id": "602",
      "name": "Ziwa Fish",
      "amount": 24000,
      "lostOn": "2026-05-04",
      "field": "Other",
      "notes": "Budget for this year is spent. New money in January.",
      "ownerId": "101",
      "company": {
        "id": "702",
        "customer": false,
        "openDeals": 0
      },
      "contacts": [
        {
          "email": "otieno@ziwa.example.com",
          "firstName": "",
          "optedOut": false,
          "lastContactedOn": null
        }
      ],
      "read": {
        "reason": "budget",
        "quote": "Budget for this year is spent",
        "revisitOn": "2027-01-01",
        "revisitQuote": "New money in January",
        "missingFeature": ""
      }
    },
    {
      "id": "603",
      "name": "Mlima Bank",
... 144 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "decisions": [
    {
      "dealId": "601",
      "decision": "ready",
      "reason": "product_gap",
      "why": "Offline mode for field teams went live on 2026-09-15",
      "until": null
    },
    {
      "dealId": "602",
      "decision": "ready",
      "reason": "budget",
      "why": "the budget year starts on 2027-01-01",
      "until": null
    },
    {
      "dealId": "603",
      "decision": "review",
      "reason": null,
      "why": "the CRM says budget, but the notes say \"Went with a cheaper competitor\"",
      "until": null
    },
    {
      "dealId": "604",
      "decision": "wait",
      "reason": "timing",
      "why": "too early",
      "until": "2027-01-30"
    },
    {
      "dealId": "605",
      "decision": "skip",
      "reason": "bad_fit",
      "why": "bad fit",
      "until": null
    },
    {
      "dealId": "606",
      "decision": "ready",
      "reason": "no_decision",
      "why": "New operations director on 2026-09-20",
      "until": null
    }
  ],
  "ready": [
    {
      "dealId": "601",
      "companyId": "701",
      "name": "Pwani Hotels",
... 58 more lines in cases.json
```

</details>

## The AI step

Claude reads the free-text loss notes and returns one reason from a fixed list, the exact words that prove it, and a date the buyer named. It does not write to customers and does not choose who is contacted.

**Guardrail:** The code checks that each quote is in the notes and that the date is real. An unproven reason is ignored, and a refusal or an error sends the deal to its owner. Drafts are fixed texts that the rep edits.

## Set it up

1. Create a Google Sheet with three tabs. Reactivations: loggedAt, dealId, companyId, deal, outcome, reason. Releases: releasedOn, title, url, keywords. Signals: date, companyId, event, source. Format the date columns as plain text and write dates as YYYY-MM-DD.
2. In HubSpot, add the deal property closed_lost_notes (multi-line text) and require it when a deal is lost. Match reasonMap in Settings to your list of loss reasons.
3. Enter the sheet ID, channels and the sales manager's HubSpot owner ID in Settings.
4. Connect HubSpot, Google Sheets, Slack and Claude.
5. Ask whoever writes release notes to add a row to Releases with the words customers use for that feature.
6. Check the internal names closed_lost_reason (deal), hs_num_open_deals (company) and hs_email_optout (contact) under Settings, Properties. HubSpot's documentation does not spell them out. With a wrong name, an opted-out contact or a company with an open deal is not recognised.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Find lost deals | httpRequest | yes |
| Deal list | code | no |
| Any lost deals? | if | no |
| Log empty week | googleSheets | yes |
| Read earlier attempts | googleSheets | yes |
| Read releases | googleSheets | yes |
| Read buying signals | googleSheets | yes |
| List owners | httpRequest | yes |
| Link companies | httpRequest | yes |
| Link contacts | httpRequest | yes |
| Wait for links | merge | no |
| Records to read | code | no |
| Read companies and contacts | httpRequest | yes |
| Notes to read | code | no |
| Read the loss notes request | httpRequest | yes |
| Read the loss notes | code | no |
| Wait for everything | merge | no |
| Build input | code | no |
| Choose who to approach | code (logic.js) | no |
| Anyone to approach? | if | no |
| Ask the sales manager | slack | yes |
| Go ahead? | if | no |
| One item per deal | code | no |
| Create email task | httpRequest | yes |
| Log attempts | googleSheets | yes |
| One item per rep | code | no |
| Tell the reps | slack | yes |
| One item per refused deal | code | no |
| Log refused deals | googleSheets | yes |
| Reasons to check? | if | no |
| Ask for the real reason | slack | yes |
| One item per unclear deal | code | no |
| Log questions | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CHANNEL`, `MANAGER_CHANNEL`, `MANAGER_OWNER_ID`, `MAX_READS`, `MIN_AMOUNT`, `OLDEST_DAYS`, `RULES`, `SHEET_ID`.

```bash
python3 automations/sales-crm/closed-lost-reactivation/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin closed-lost-reactivation -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/closed-lost-reactivation` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Find lost deals | Scheduler and HubSpot | Schedule and HubSpot |
| Look for what has changed | Google Sheets and HubSpot | Google Sheets and HubSpot |
| Read the loss notes | Anthropic Claude | Anthropic |
| Choose who to approach | HTTP to serve.py | Webhooks to serve.py |
| Ask the sales manager | Slack | Slack |
| Hand over to the reps | HubSpot and Slack | HubSpot and Slack |
| Repair unclear reasons | Slack | Slack |
| Log everything | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses or fails | The deal goes to its owner with the question. No draft is made from unread notes |
| The competitor contract is not for one year | The renewal window is a guess. Put the real date in the notes, or add a signal |
| A keyword matches the wrong feature | The manager sees the release next to the deal and can refuse. Use precise keywords |
| The run stops after some tasks but before the log | Those deals can be proposed again next week. The manager's approval and the open task on the deal show it |
| The owner has left | The task goes to the sales manager's HubSpot user |

**Running it twice.** The Reactivations tab is read first. A deal handed to a rep rests for 90 days, a refused one for 28 days and a question for 28 days. A second run on the same Monday proposes only deals that were not logged.

**Security and privacy.** Loss notes are sent to Claude. They can contain names and opinions about people, so tell your sales team and check your agreement with the provider. Emails go to business contacts only, and contacts who opted out in HubSpot are left out. Check the rules on business email in each country you sell to.

**Limits.** The waiting times are working rules from published playbooks, not measured results. One budget year is assumed for all customers. The flow does not find signals by itself, and it looks at 100 deals a week and reads the notes of 25.

## Measure it

- Share of approved deals that get a reply
- Reopened deals and their value
- Share of lost deals with a usable reason
- Refusals by the manager

## Sources

- [Bitrix24: Reviving Lost Deals, Which Ones Are Worth a Second Attempt](https://www.bitrix24.com/articles/reviving-lost-deals-second-attempt.php). Waiting times and triggers for each loss reason, and who must not be contacted.
- [HubSpot: Search the CRM](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm.md). Filters and page size.
- [HubSpot: Associate records](https://developers.hubspot.com/docs/api-reference/latest/crm/associations/associate-records/guide.md). Batch reading of links between deals, companies and contacts, and type 216 for a task on a deal.
- [HubSpot: Using object APIs](https://developers.hubspot.com/docs/api-reference/latest/crm/using-object-apis.md). Batch read of up to 100 records.
