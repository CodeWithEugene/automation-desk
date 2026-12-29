# Incident channel bootstrap for PagerDuty and Slack

Opens one Slack channel for each serious PagerDuty incident, invites the people who are on call, posts the facts they need, and sends related incidents to the channel that is already open.

![Flow of Incident channel bootstrap for PagerDuty and Slack: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** incident-response, pagerduty, slack, on-call

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/incident-channel-bootstrap/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin incident-channel-bootstrap` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

The first minutes of an incident go into admin: creating a channel, finding out who is on call, inviting them and pasting links. Simple automations open a channel for every incident, so one broken database produces nine channels and nobody knows which one counts. They also break in ordinary ways. Two events for one incident arrive together and both create a channel, or one person without a Slack account makes the whole invitation fail.

**Who it helps:** On-call engineers, Incident managers, Platform and SRE teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone creates a channel by hand and searches for the on-call engineer | The channel opens with on-call people invited, and with alerts, runbook, dashboard and call link pinned |
| Several incidents with one cause are discussed in several channels | A new incident on the same service within 60 minutes is posted in the open channel, unless it is more serious |
| A colleague without a Slack account is silently left out | The brief names everybody who could not be reached so that someone phones them |
| The review after an incident is forgotten | Every P1 and every incident of an hour or more creates a review task when it is resolved |

## How it works

**Trigger.** PagerDuty V3 webhook for incidents that are triggered, acknowledged, escalated, reprioritised, reopened or resolved. The webhook is answered at once because PagerDuty waits only 5 seconds.

1. **Receive the event** (trigger). Answers PagerDuty immediately and drops event types that do not matter.
2. **Handle each event once** (store). Stores the event id. A second delivery of the same event ends here.
3. **Load context** (fetch). Reads open channels, the service card, the people on call and the alerts behind the incident.
4. **Choose what to do** (decision). Weighs priority, urgency, service tier and channels that are already open, and picks one of six actions.
5. **Ask when it is unclear** (human). A P3 or an unranked incident on a tier 1 service is put to the triage channel with the full brief. No answer in 30 minutes means no.
6. **Open the channel once** (action). Claims the incident in the database first, so two events that arrive together cannot open two channels.
7. **Bring people in** (action). Finds each person by email, invites those who exist and names the others in the brief.
8. **Make it easy to find** (action). Sets the topic, pins the brief, writes one line in the shared feed and adds the channel name to the PagerDuty incident.
9. **Follow the incident** (action). Posts related incidents, priority changes and the resolution in the right channel.
10. **Plan the review** (action). Creates a Jira task for a resolved P1 or an incident that lasted an hour or more.

### Decision rules

- P1 and P2 open a channel at once. These are settings.
- P3 on a tier 1 service, or no priority with high urgency on a tier 1 service, asks the triage channel. Everything else is only recorded.
- If a channel for the same service was opened in the last 60 minutes, the new incident is posted there. A new incident with a higher priority gets its own channel.
- A linked incident that later rises above the incident it was linked to also gets its own channel.
- A priority change posts in the open channel and repeats the invitation. The top priority invites levels 1 and 2 of the escalation policy, others level 1 only.
- The duty manager is always invited.
- A review is due if the channel was opened as the top priority or if it was open for 60 minutes or more.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `incident` | object | PagerDuty webhook | yes | Number, title, status, urgency, priority, link and call link. Priority may be empty |
| `event` | {id, type} | PagerDuty webhook | yes | The event id makes repeated deliveries harmless |
| `service` | {id, name, tier, runbookUrl, dashboardUrl} | Postgres service_cards | yes | A service without a card counts as tier 3 |
| `channels` | array | Postgres incident_channels | yes | The channel of this incident, and open channels for the same service |
| `oncalls` | array of {userId, name, email, level} | PagerDuty on-calls | yes | Everybody on the escalation policy at this moment |
| `alerts` | array of text | PagerDuty alerts | no | The channel opens without them if the request fails |
| `settings` | object | Settings | yes | Priority order, limits for opening and asking, and the join and review times |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action` | open, ask, join, update, close or ignore | Routing |  |
| `reason` | text | Postgres incident_events | Why this action was chosen |
| `channelName` | text | Slack | For example inc-4821-checkout-api |
| `people` | array | Slack invitation | Level 1, and also level 2 for the top priority |
| `text and topic` | text | Slack |  |
| `review` | true or false | Jira | Whether a review task is due |

### Example

new P1 opens a channel and brings in two levels.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-14T09:04:05.000Z",
  "event": {
    "id": "01EVT0001",
    "type": "incident.triggered"
  },
  "incident": {
    "id": "Q1CHK",
    "number": 4821,
    "title": "Checkout API: 5xx > 10% (eu-1)",
    "status": "triggered",
    "urgency": "high",
    "priority": "P1",
    "createdAt": "2026-04-14T09:02:11.000Z",
    "url": "https://example.pagerduty.com/incidents/Q1CHK",
    "bridgeUrl": "https://meet.example.com/major"
  },
  "service": {
    "id": "PCHECK",
    "name": "Checkout API",
    "tier": 1,
    "runbookUrl": "https://runbooks.example.com/checkout",
    "dashboardUrl": "https://grafana.example.com/d/checkout"
  },
  "channels": [],
  "oncalls": [
    {
      "userId": "PBO",
      "name": "Bo Lind",
      "email": "bo@example.com",
      "level": 2
    },
    {
      "userId": "PAMINA",
      "name": "Amina Yusuf",
      "email": "amina@example.com",
      "level": 1
    },
    {
      "userId": "PAMINA",
      "name": "Amina Yusuf",
      "email": "amina@example.com",
      "level": 2
    },
    {
      "userId": "PCY",
      "name": "Cy Marsh",
      "email": "cy@example.com",
      "level": 3
    }
  ],
  "alerts": [
    "5xx ratio 14% on checkout-api",
    "p99 latency 8.2 s"
  ],
  "settings": {
    "priorityOrder": [
      "P1",
      "P2",
      "P3",
      "P4",
      "P5"
    ],
    "openAt": "P2",
    "askAt": "P3",
    "joinMinutes": 60,
    "reviewMinutes": 60
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "action": "open",
  "reason": "P1 is at or above P2",
  "channelName": "inc-4821-checkout-api-5xx-10-eu-1",
  "channelId": null,
  "people": [
    {
      "name": "Amina Yusuf",
      "email": "amina@example.com",
      "level": 1
    },
    {
      "name": "Bo Lind",
      "email": "bo@example.com",
      "level": 2
    }
  ],
  "text": "*P1: Checkout API: 5xx &gt; 10% (eu-1)*\nCheckout API (tier 1), triggered since 09:02 UTC. <https://example.pagerduty.com/incidents/Q1CHK|PagerDuty #4821>\nOn call: Amina Yusuf (level 1), Bo Lind (level 2)\nAlerts:\n- 5xx ratio 14% on checkout-api\n- p99 latency 8.2 s\nRunbook: https://runbooks.example.com/checkout\nDashboard: https://grafana.example.com/d/checkout\nCall: https://meet.example.com/major",
  "topic": "P1 | Checkout API | https://example.pagerduty.com/incidents/Q1CHK",
  "review": false,
  "minutes": 1
}
```

</details>

## Set it up

1. Create the tables. incident_events (event_id text primary key, incident_id text, event_type text, action text, reason text, received_at timestamptz default now()). incident_channels (incident_id text primary key, parent_id text, service_id text, channel_id text, channel_name text, priority text, claimed_at timestamptz, opened_at timestamptz, closed_at timestamptz). service_cards (service_id text primary key, tier int, runbook_url text, dashboard_url text).
2. Fill service_cards. Tier 1 means that customers notice an outage at once.
3. Create a Slack app with the scopes listed under security and add it to the feed and triage channels.
4. Create one header credential for PagerDuty (Authorization: Token token=...) and one for Slack (Authorization: Bearer ...), and connect Slack, Postgres and Jira.
5. Add a V3 webhook subscription in PagerDuty for the six event types, with a custom header that matches the webhook credential.
6. Trigger a test incident with a low priority first and check the row in incident_events.

### n8n

The workflow has 46 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| PagerDuty webhook | webhook | yes |
| Settings | set | no |
| Read event | code | no |
| Event to handle? | if | no |
| Record event | postgres | yes |
| First delivery? | if | no |
| Read incident channels | postgres | yes |
| Read service card | postgres | yes |
| Fetch on-call people | httpRequest | yes |
| Fetch alerts | httpRequest | yes |
| Wait for context | merge | no |
| Build input | code | no |
| Choose action | code (logic.js) | no |
| Log decision | postgres | yes |
| Route by action | switch | no |
| Ask triage | slack | yes |
| Open it? | if | no |
| Log declined | postgres | yes |
| Claim incident | postgres | yes |
| Ours to open? | if | no |
| Create channel | httpRequest | yes |
| Created? | if | no |
| Create under second name | httpRequest | yes |
| Created now? | if | no |
| Report failure | slack | yes |
| Save channel | postgres | yes |
| Save new priority | postgres | yes |
| People to invite | code | no |
| One item per person | splitOut | no |
| Find in Slack | httpRequest | yes |
| Match people | code | no |
| Anyone found? | if | no |
| Invite people | httpRequest | yes |
| Post brief | slack | yes |
| Set topic | slack | yes |
| New channel? | if | no |
| Pin brief | httpRequest | yes |
| Announce in feed | slack | yes |
| Note in PagerDuty | httpRequest | yes |
| Post in open channel | slack | yes |
| Link to that channel | postgres | yes |
| Post resolution | slack | yes |
| Mark topic resolved | slack | yes |
| Close record | postgres | yes |
| Review due? | if | no |
| Open review task | jira | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `PAGERDUTY_AUTH`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ASK_AT`, `DUTY_MANAGER_EMAIL`, `FEED_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `JOIN_MINUTES`, `OPEN_AT`, `PAGERDUTY_FROM`, `PRIORITY_ORDER`, `REVIEW_MINUTES`, `TRIAGE_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/incident-channel-bootstrap/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin incident-channel-bootstrap -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/incident-channel-bootstrap` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the event | Webhooks | Webhooks by Zapier |
| Handle each event once | PostgreSQL | PostgreSQL |
| Load context | PostgreSQL, PagerDuty and HTTP | PostgreSQL, Webhooks by Zapier |
| Choose what to do | HTTP to serve.py and Router | Webhooks to serve.py and Paths |
| Ask when it is unclear | Slack | Slack |
| Open the channel once | PostgreSQL and Slack | PostgreSQL and Slack |
| Bring people in | Slack | Slack |
| Make it easy to find | Slack and PagerDuty | Slack and PagerDuty |
| Follow the incident | Slack | Slack |
| Plan the review | Jira | Jira |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| PagerDuty delivers an event twice | The event id is stored first. The second delivery stops |
| Two events for one new incident arrive in the same second | Both try to claim the incident and only one gets it. The other stops. A priority that changed in between is picked up at the next event |
| A run crashes before the channel is saved | The claim expires after 2 minutes. The next event for the incident, such as an acknowledgement, opens the channel. If the name is taken it uses the name with -b |
| Slack refuses to create a channel | The full brief goes to the shared incident feed with the reason |
| Someone on call has no Slack account | The brief names the person and asks for a phone call |
| PagerDuty does not return the on-call list | The request is retried three times and then the run fails. Set an error workflow that posts to the incident feed |

**Running it twice.** Events are keyed by the PagerDuty event id and channels by the incident id. A run that fails after the event was stored is not repeated by PagerDuty, because it was already answered. The next event for the same incident repairs it.

**Security and privacy.** The webhook needs a secret header, set as a custom header on the PagerDuty subscription. The Slack bot needs channels:manage, chat:write, chat:write.public, pins:write, users:read and users:read.email. Channels are public by default, so do not use this for security incidents without changing is_private.

**Limits.** It does not page anybody. PagerDuty stays responsible for that. Grouping looks only at the service, so two unrelated faults on one service within an hour share a channel until someone raises the priority. It does not archive old channels.

## Measure it

- Minutes from trigger to first message by a responder
- Channels opened for each real incident
- Share of triage questions answered yes
- Reviews created and finished

## Sources

- [PagerDuty Engineering: Channels are free, why we gave every incident its own](https://www.pagerduty.com/eng/channels-are-free-why-we-gave-every-incident-its-own/). How one team moved from a shared room to one channel for each incident, with one shared feed and one identifier used everywhere.
- [PagerDuty webhook behaviour](https://docs.pagerduty.com/developer/webhook-behavior). The 5-second limit, retries for up to 48 hours, and why a 4xx answer loses the event.
- [PagerDuty webhooks overview](https://docs.pagerduty.com/developer/webhooks-overview). Event types and payload.
- [PagerDuty REST API schema](https://github.com/PagerDuty/api-schema/blob/main/reference/REST/openapiv3.json). On-calls, incident alerts and incident notes.
- [Slack conversations.create](https://docs.slack.dev/reference/methods/conversations.create). Naming rules and the name_taken answer.
- [Slack conversations.invite](https://docs.slack.dev/reference/methods/conversations.invite). Without force, one bad account blocks the whole invitation.
