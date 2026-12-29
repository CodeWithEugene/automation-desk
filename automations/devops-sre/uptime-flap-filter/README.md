# Uptime flap filter for Uptime Kuma

Takes every up and down message from Uptime Kuma, waits, checks from outside, and alerts people only for outages that last, flapping services and repeated short failures.

![Flow of Uptime flap filter for Uptime Kuma: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** uptime, monitoring, flapping, alert-fatigue

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/uptime-flap-filter/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin uptime-flap-filter` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

An uptime monitor sends a message each time a service changes state. A service that restarts every few minutes sends dozens, and the team mutes the channel before the real outage comes. Raising the retry count only delays everything. It also does not help when the monitoring host itself loses its network and reports that everything is down, or when one broken database takes ten services with it. Simple debouncing has its own trap. If every event waits to see whether a newer one arrives, a service that flaps fast enough never triggers any alert at all.

**Who it helps:** Small operations teams, Self-hosters with paying users, Agencies that monitor client sites.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every restart sends two messages, day and night | A failure that is over within 90 seconds is recorded and not announced. The fourth one in 24 hours is mentioned once |
| A flapping service fills the channel | Six changes in an hour give one message and one ticket. The next message comes when the service is stable or stays down |
| A network fault at the monitoring host looks like a total outage | Probes on three continents are asked first. If they reach the service, nobody is paged |
| Small services are either paged at night or forgotten | The team gets 30 minutes to react, and only then is the person on call paged |

## How it works

**Trigger.** Uptime Kuma webhook notification with the default JSON body. Uptime Kuma sends one for each change and, if you set it, repeats it while a monitor is down.

1. **Record the change** (trigger). Drops test, pending and maintenance messages, and stores each change once.
2. **Wait and see** (logic). Waits 90 seconds after down and 5 minutes after up. For a flapping service it waits 10 and 20 minutes.
3. **Look again** (fetch). Reads the history and all open problems after the wait. What was true when the message came may be over.
4. **Check from outside** (fetch). Asks Globalping to request the service from Europe, North America and Asia. Only for services that are public and still down.
5. **Judge the change** (decision). Separates real outages, flapping, faults of the monitoring host, dependent failures, recoveries and blips.
6. **Tell the right people once** (action). Opens or closes the page, then saves the new state. Only the run that changed the state posts to Slack.
7. **Create a ticket for flapping** (action). Lists the changes with their times and the usual causes.
8. **Page later if needed** (decision). For services below tier 1, checks after 30 minutes whether the same outage is still open, and pages only then.

### Decision rules

- Flapping starts at 6 changes in 60 minutes, which is three failures and three recoveries. This is checked before anything else, so fast flapping cannot hide.
- Flapping ends when the service stays up for 20 minutes. If it stays down for 10 minutes it becomes an outage.
- An event that was overtaken by a newer change is only recorded.
- A service is down if it is still down after 90 seconds and at least half of the usable outside probes fail too. Answers of 400 and above count as failures. 401, 403 and 429 are ignored, because they mean that the probe was blocked.
- If most probes reach the service, the fault is at the monitoring host. That goes to its own channel, once for all affected monitors.
- If the monitor it depends on is already down, the team is told and nobody is paged.
- Tier 1 is paged at once. Other tiers are paged if the same outage is still open after 30 minutes.
- The fourth outage in 24 hours that was too short for an alert is mentioned once.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `event` | {id, status, at, detail} | Uptime Kuma webhook | yes | The change that started this run |
| `monitor` | {id, name, tier, channel, dependsOn} | Postgres monitor_cards | yes | A monitor without a card is tier 3 and uses the default channel |
| `state` | {status, paged, since} | Postgres monitor_state | yes | ok, down, flapping, local or dependent, read after the wait |
| `history` | array of {id, status, at} | Postgres uptime_events | yes | The last 24 hours, read after the wait |
| `neighbours` | array | Postgres monitor_state | yes | Other monitors that are not fine |
| `outside` | {ok, failed} or null | Globalping | no | Null if fewer than two probes gave a usable answer |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `route` | act, notice or quiet | Routing |  |
| `reason` | text | Postgres uptime_events | Stored for every event |
| `next` | {status, since, paged} or null | Postgres monitor_state |  |
| `channel and text` | text | Slack |  |
| `page` | object or null | PagerDuty | Opens or closes an incident |
| `ticket` | object or null | Jira | Only when flapping starts |
| `checkBack` | true or false | Second wait | Whether to page later if it is still down |

### Example

confirmed outage of a tier 2 service: tell the team, page later.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-14T09:02:20.000Z",
  "event": {
    "id": 901,
    "status": "down",
    "at": "2026-04-14T09:00:30Z",
    "detail": "timeout of 48000ms exceeded"
  },
  "monitor": {
    "id": 12,
    "name": "Checkout",
    "tier": 2,
    "channel": "#shop",
    "dependsOn": 7
  },
  "state": {
    "status": "ok",
    "paged": false,
    "since": null
  },
  "history": [
    {
      "id": 880,
      "status": "down",
      "at": "2026-04-14T02:10:00Z"
    },
    {
      "id": 881,
      "status": "up",
      "at": "2026-04-14T02:11:00Z"
    },
    {
      "id": 901,
      "status": "down",
      "at": "2026-04-14T09:00:30Z"
    }
  ],
  "neighbours": [
    {
      "monitorId": 31,
      "name": "Office VPN",
      "status": "flapping"
    }
  ],
  "outside": {
    "ok": 1,
    "failed": 2
  },
  "settings": {
    "windowMinutes": 60,
    "flapStart": 6,
    "flapDownMinutes": 10,
    "flapUpMinutes": 20,
    "blipNotice": 4,
    "monitorChannel": "#monitoring-host"
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "route": "act",
  "reason": "2 of 3 probes in other places fail too",
  "channel": "#shop",
  "text": ":red_circle: *Checkout* has been down for 1 min (2 of 3 probes in other places fail too). timeout of 48000ms exceeded",
  "next": {
    "status": "down",
    "since": "2026-04-14T09:00:30Z",
    "paged": false
  },
  "page": null,
  "ticket": null,
  "checkBack": true
}
```

</details>

## Set it up

1. Create the tables. uptime_events (id bigserial primary key, monitor_id int, status text, at timestamptz, detail text, action text, reason text, unique (monitor_id, at, status)). monitor_cards (monitor_id int primary key, tier int, team_channel text, depends_on int, probe_host text, probe_path text). monitor_state (monitor_id int primary key, name text, status text, paged boolean, since timestamptz).
2. Fill monitor_cards. Set probe_host and probe_path only for public HTTPS services.
3. In Uptime Kuma add a webhook notification with the JSON body, the address of this workflow and an additional header with your secret. Remove the old direct notifications.
4. In each monitor set the option to resend a notification while it is down, for example every 10 checks.
5. Set the channels, limits and Jira project in Settings, and connect Postgres, Slack, Jira and a PagerDuty Events API v2 key.
6. Stop a test service for one minute, then for five, and compare the rows in uptime_events.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Uptime Kuma webhook | webhook | yes |
| Settings | set | no |
| Read event | code | no |
| Up or down? | if | no |
| Save event | postgres | yes |
| First delivery? | if | no |
| Read monitor card | postgres | yes |
| Choose hold time | code | no |
| Hold | wait | no |
| Read last 24 hours | postgres | yes |
| Read open states | postgres | yes |
| Wait for both | merge | no |
| Check newest state | code | no |
| Ask outside probes? | if | no |
| Start outside check | httpRequest | yes |
| Check started? | if | no |
| Give probes time | wait | no |
| Read outside result | httpRequest | yes |
| Build input | code | no |
| Judge change | code (logic.js) | no |
| Log decision | postgres | yes |
| Route | switch | no |
| Mention repeated blips | slack | yes |
| Pager involved? | if | no |
| Open or close page | httpRequest | yes |
| Save new state | postgres | yes |
| Something to say? | if | no |
| Post to team | slack | yes |
| Flapping ticket? | if | no |
| Open flapping ticket | jira | yes |
| Check back later? | if | no |
| Give the team time | wait | no |
| Claim late page | postgres | yes |
| Same outage still open? | if | no |
| Page after all | httpRequest | yes |
| Say that it was paged | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BLIP_NOTICE`, `DEFAULT_CHANNEL`, `DOWN_SECONDS`, `FLAP_DOWN_MINUTES`, `FLAP_START`, `FLAP_UP_MINUTES`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MONITOR_CHANNEL`, `PAGE_AFTER_MINUTES`, `UP_SECONDS`, `WINDOW_MINUTES`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/uptime-flap-filter/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin uptime-flap-filter -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/uptime-flap-filter` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Record the change | Webhooks and PostgreSQL | Webhooks by Zapier and PostgreSQL |
| Wait and see | Sleep (up to 5 minutes) or a scheduled second scenario | Delay by Zapier |
| Look again | PostgreSQL | PostgreSQL |
| Check from outside | HTTP | Webhooks by Zapier |
| Judge the change | HTTP to serve.py and Router | Webhooks to serve.py and Paths |
| Tell the right people once | HTTP, PostgreSQL and Slack | Webhooks, PostgreSQL and Slack |
| Create a ticket for flapping | Jira | Jira |
| Page later if needed | PostgreSQL and HTTP | Delay, PostgreSQL and Webhooks |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Uptime Kuma sends the same message twice | Monitor, time and status together are unique, so the second one stops |
| Globalping is down or over its limit | The outage is alerted anyway, with the words not confirmed from outside |
| Two runs judge the same outage | Only the run that changes the stored state posts. PagerDuty joins events with the same key |
| A dependent service stays down after its parent recovers | Uptime Kuma does not send a new change for it. Turn on repeated notifications in Uptime Kuma, then the next repeat is judged again and alerted |
| n8n restarts during a wait | Waits longer than 65 seconds are stored by n8n and continue. The Python and Rust versions lose a run that is stopped while it waits |
| The monitoring host is completely offline | Nothing arrives and nothing is sent. Watch the host itself with a heartbeat service elsewhere |

**Running it twice.** Each change is stored once. The state row changes only if the new state differs, and only the run that changed it speaks. The late page is claimed in the same way.

**Security and privacy.** The webhook needs a secret header, which Uptime Kuma can send as an additional header. Globalping measurements are public: anybody with the id can see host, path and answer. That is why the outside check is off until you enter probe_host, and why you should never put a token in probe_path.

**Limits.** Paging for a tier 1 service comes about 2 minutes later than without the filter. A parent and its dependent service that fail in the same second are judged at the same moment, so the dependent one can still be alerted. The outside check supports public HTTPS addresses and does not look at page content.

## Measure it

- Messages from Uptime Kuma for each message to people
- Pages that were closed without action
- Minutes from failure to page for tier 1
- Outages found by users first

## Sources

- [Uptime Kuma source: webhook notification](https://github.com/louislam/uptime-kuma/blob/master/server/notification-providers/webhook.js). The body has heartbeat, monitor and msg.
- [Uptime Kuma source: heartbeat](https://github.com/louislam/uptime-kuma/blob/master/server/model/heartbeat.js). Status 0 is down, 1 up, 2 pending and 3 maintenance.
- [Nagios Core: detection and handling of state flapping](https://assets.nagios.com/downloads/nagioscore/docs/nagioscore/4/en/flapping.html). The established idea of one start and one stop message with different limits. The limits here are simpler and counted in changes for each hour.
- [Globalping API specification](https://api.globalping.io/v1/spec.yaml). Request, answer and failureSource. Checked with live requests. 250 free tests an hour without a key when it was read.
- [n8n template 2327: Host your own Uptime Monitoring](https://n8n.io/workflows/2327). A popular simple version. Its description mentions no retries and no handling of flapping.
