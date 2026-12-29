# Cluster new tickets into known issues

Every 15 minutes, matches fresh tickets to open problem tickets, spots new groups of the same complaint, and links them after a lead approves.

![Flow of Cluster new tickets into known issues: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** incidents, zendesk, clustering, problem-tickets

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/known-issue-clustering/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin known-issue-clustering` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

When something breaks, the same report arrives many times in different words. Agents answer each one on its own, nobody sees the pattern until the queue is deep, and linking incidents to a problem ticket is done by hand, if at all.

**Who it helps:** Support team leads, On-call engineers who hear about outages from support.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Agents notice a pattern only after many replies | Four customers with the same words are put to a lead within 15 minutes |
| Incidents are linked by hand one at a time | Matching tickets are linked in one approved step |
| A surge on an old problem goes unseen | Five matching tickets in an hour page the on-call channel |
| The same suggestion is made again and again | Every question is logged and not repeated for a day |

## How it works

**Trigger.** Every 15 minutes.

1. **Schedule** (trigger). Runs every quarter hour.
2. **Read tickets and problems** (fetch). Open problem tickets, tickets from the last 6 hours and earlier questions.
3. **Match and group** (logic). Word overlap against known problems and between the rest.
4. **Ask the lead** (human). Approves linking and new problem tickets.
5. **Link and create** (action). Bulk update to incident with the problem ID.
6. **Page on surges** (action). Warns on-call for a surge or a major new group.
7. **Remember** (store). Logs each question so it is not repeated.

### Decision rules

- Only tickets from the last 6 hours that are not problems, incidents or linked are looked at.
- Similarity is the shared words as a share of the shorter text, and at least 3 words must be shared.
- 0.5 or more against an open problem is a match to link. 0.3 to 0.5 is only suggested.
- Other tickets join a group when they reach 0.4 against its first ticket.
- A new group needs 4 different customers. Ten or more is treated as a possible outage.
- Five matches to one problem within an hour page on-call, once per 4 hours.
- A ticket already asked about is left for 24 hours.
- A group already put to a lead returns within 24 hours only when it is half as big again.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `tickets` | array of {id, subject, description, requesterId, createdAt, type, problemId} | Zendesk search | yes |  |
| `problems` | array of {id, subject, description} | Zendesk search | yes |  |
| `memory` | array of {kind, ids, size, at} | Clusters tab | no |  |
| `settings` | object | Settings | yes |  |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `link` | {problemId, subject, ids} or null | Approval, then Zendesk |  |
| `surges` | array | Slack |  |
| `suggestions` | {ids, text} or null | Slack |  |
| `cluster` | {ids, size, people, major, subject, body} or null | Approval, then Zendesk |  |
| `counts` | object | Review |  |

### Example

recorded run.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T12:00:00.000Z",
  "tickets": [
    {
      "id": 1,
      "subject": "Invoice PDF download",
      "description": "broken on laptop",
      "requesterId": 1001,
      "createdAt": "2026-12-29T11:39:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 2,
      "subject": "Invoice PDF download",
      "description": "broken on laptop",
      "requesterId": 1002,
      "createdAt": "2026-12-29T11:38:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 3,
      "subject": "Invoice PDF download",
      "description": "broken on laptop",
      "requesterId": 1003,
      "createdAt": "2026-12-29T11:37:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 4,
      "subject": "Invoice PDF download",
      "description": "broken on laptop",
      "requesterId": 1004,
      "createdAt": "2026-12-29T11:36:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 5,
      "subject": "Invoice PDF download",
      "description": "broken on laptop",
      "requesterId": 1005,
      "createdAt": "2026-12-29T11:35:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 6,
      "subject": "Shipping label printer",
      "description": "kilo lima mike november oscar papa quebec",
      "requesterId": 1006,
      "createdAt": "2026-12-29T11:30:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 14,
      "subject": "Login page shows blank screen",
      "description": "browser spinner",
      "requesterId": 1014,
      "createdAt": "2026-12-29T08:54:00Z",
      "type": null,
      "problemId": null
    },
    {
      "id": 13,
      "subject": "Login page shows blank screen",
      "description": "browser spinner",
... 49 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "link": {
    "problemId": 50,
    "subject": "Invoice PDF download fails",
    "ids": [
      5,
      4,
      3,
      2,
      1
    ]
  },
  "surges": [
    {
      "problemId": 50,
      "ids": [
        5,
        4,
        3,
        2,
        1
      ],
      "text": "5 new tickets in the last hour match known problem 50 \"Invoice PDF download fails\"."
    }
  ],
  "suggestions": {
    "ids": [
      6
    ],
    "text": "Possible matches, check by hand:\n- ticket 6 \"Shipping label printer\" may belong to problem 52"
  },
  "cluster": {
    "ids": [
      11,
      12,
      13,
      14
    ],
    "size": 4,
    "people": 4,
    "major": false,
    "subject": "4 reports: Login page shows blank screen",
    "body": "4 customers reported this since 2026-12-29T08:51:00Z. Common words: blank, browser, login, page, screen.\n- 11: Login page shows blank screen\n- 12: Login page shows blank screen\n- 13: Login page shows blank screen\n- 14: Login page shows blank screen"
  },
  "counts": {
    "looked": 10,
    "strong": 5,
    "weak": 1,
    "unknown": 4
  }
... 1 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet tab named Clusters (kind, ids, size, at).
2. Connect Zendesk and Slack and set the three channels.
3. Watch the doubtful matches for a week and adjust strongMatch and weakMatch.

### n8n

The workflow has 30 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 15 minutes | scheduleTrigger | no |
| Settings | set | no |
| Read open problems | httpRequest | yes |
| Read recent tickets | httpRequest | yes |
| Read earlier questions | googleSheets | yes |
| Build input | code | no |
| Match and group | code (logic.js) | no |
| Matches a known problem? | if | no |
| Remember link question | googleSheets | yes |
| Ask to link them | slack | yes |
| Link approved? | if | no |
| Link to the problem | httpRequest | yes |
| Confirm the link job | httpRequest | yes |
| Report the link | slack | yes |
| One per surge | splitOut | no |
| Page the on-call channel | slack | yes |
| Remember surge | googleSheets | yes |
| Doubtful matches? | if | no |
| List doubtful matches | slack | yes |
| Remember suggestions | googleSheets | yes |
| New cluster? | if | no |
| Remember cluster question | googleSheets | yes |
| Major outage? | if | no |
| Warn on-call now | slack | yes |
| Ask to open a problem | slack | yes |
| Problem approved? | if | no |
| Create problem ticket | httpRequest | yes |
| Link the cluster | httpRequest | yes |
| Tell the support team | slack | yes |
| Note the refusal | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_USER` in the environment.
Optional settings: `ASK_AGAIN_HOURS`, `LEAD_CHANNEL`, `MAJOR_REQUESTERS`, `MIN_REQUESTERS`, `ONCALL_CHANNEL`, `SAME_ISSUE`, `SHEET_ID`, `STRONG_MATCH`, `SUPPORT_CHANNEL`, `SURGE_PER_HOUR`, `SURGE_QUIET_HOURS`, `WEAK_MATCH`, `WINDOW_HOURS`, `ZENDESK_URL`.

```bash
python3 automations/customer-support/known-issue-clustering/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin known-issue-clustering -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/known-issue-clustering` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Schedule | Scheduler | Schedule by Zapier |
| Read tickets and problems | Zendesk, Google Sheets | Zendesk, Google Sheets |
| Match and group | HTTP to serve.py | Webhooks to serve.py |
| Ask the lead | Slack | Slack |
| Link and create | Zendesk | Zendesk |
| Page on surges | Slack | Slack |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Customers write in different languages or with different words | Word overlap misses them. Translate first or add a text embedding step |
| A wrong ticket is linked | A lead sees the list first. Unlink it before the problem is solved, because solving it solves the incidents |
| Nobody answers | The execution waits and nothing is linked or opened. The same tickets are not asked about again for a day. Set a time limit on the Slack nodes to close it. A second question in the same run waits behind the first |
| More than 100 tickets match the search | Only the first page is read. Shorten the window or page through the results |
| The Python or Rust version waits for an answer | It stops and is rerun with --approve or --reject. Use n8n for unattended runs |

**Running it twice.** Linked tickets drop out of the next run. Questions are logged before the n8n flow asks, so a later run does not ask again.

**Security and privacy.** Only subjects and first messages are read and nothing is sent to customers. Cluster messages in Slack quote ticket subjects, so keep the channel internal.

**Limits.** English word overlap with no stemming, so "fails" and "failed" differ. The bulk link is a background job; the flow reports its status once and does not wait for it to finish.

## Measure it

- Minutes from first report to problem ticket
- Share of proposals approved
- Incidents linked without manual work

## Sources

- [Working with problem and incident tickets](https://support.zendesk.com/hc/en-us/articles/4408835103898). How linking works, and that solving a problem solves its incidents.
- [Zendesk Tickets API](https://developer.zendesk.com/api-reference/ticketing/tickets/tickets/). Bulk update, problem_id and additional_tags.
- [Zendesk Search API](https://developer.zendesk.com/api-reference/ticketing/ticket-management/search/). Search and result limits.
- [Clustering of similar incident tickets using NLP (MIT)](https://dspace.mit.edu/entities/publication/9ff91a2f-6210-4462-a74a-0a45894a2cde). Research on grouping tickets by text.
