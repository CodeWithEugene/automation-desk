# Alert deduplication and routing

Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres.

![Flow of Alert deduplication and routing: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** alerting, alertmanager, pagerduty, on-call, postgres

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/alert-dedup-routing/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin alert-dedup-routing` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

One fault can fire the same alert for every pod, again on each repeat, and again when the alert flips between firing and resolved. Alertmanager groups what it sees, but it does not know who owns a service, what people were already told, or that a page closed and reopened six times this hour. On-call engineers then learn to ignore pages. Simple webhook-to-Slack flows make it worse, because they forward every delivery and forget it.

**Who it helps:** Site reliability engineers, Platform teams that run Prometheus, Small teams with a shared on-call rota.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every pod, retry and repeat sends its own message | Alerts collapse to a stable key, and a message goes out only when something changed |
| A flapping check pages all night | Six changes in an hour send one notice. Then it stays quiet until it settles |
| A cluster outage opens dozens of incidents | Four or more new pages in one delivery share one incident, which closes when the last alert recovers |
| Nobody can say why an alert was not sent | Every decision is stored with its reason, including the ones that sent nothing |

## How it works

**Trigger.** Alertmanager posts to the webhook each time a group changes or repeats. The answer is sent after the work is done, so a failed run is retried by Alertmanager.

1. **Receive the delivery** (trigger). Checks the payload. An unreadable one is saved, reported to the platform channel and answered with 400.
2. **Claim it once** (decision). A copy from a retry or a second Alertmanager is answered without acting. If the first run crashed, a retry takes over after 2 minutes.
3. **Load what is known** (fetch). Reads the state of these alerts and of any that share a page, the service owners and the open maintenance windows.
4. **Judge each alert key** (logic). Compares open instances with what people were told, then picks page, notify, unstable, resolve, hold or ignore.
5. **Group a storm** (decision). Four or more new pages become one incident. Later alerts of the same group join it while it is open.
6. **Tell people** (action). Opens or closes PagerDuty incidents and posts one Slack message per team.
7. **Remember and answer** (store). Saves state and every decision, marks the delivery finished and answers 200.

### Decision rules

- The key joins the labels alertname, cluster, namespace, service and environment. Pod and instance are left out on purpose and are counted as open instances instead.
- An alert closes only when its last open instance recovers.
- Only critical alerts in production on a tier 1 or 2 service page someone. A service without an owner counts as tier 1, so it is not lost.
- Other warnings and errors go to the team channel. Info is recorded only. An unknown severity counts as error.
- While an alert stays open, people hear again if it rises in severity, if its open instances double, or after 60 minutes (critical), 4 hours (error) or 24 hours (warning). 4 hours is Alertmanager's own default repeat.
- Six open or close changes within 60 minutes mark an alert unstable. It counts as settled below three. Two limits stop it from switching back and forth, as in Shinken.
- An unstable critical alert still pages once if nobody was paged. Its incident stays open until a person closes it.
- Maintenance holds new messages. An alert that is still firing at the next delivery after the window is then sent.
- State that was not updated for 24 hours is treated as a new incident.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `alerts` | array of {key, fingerprint, status, name, service, environment, severity, summary, runbookUrl, sourceUrl, startsAt} | Alertmanager webhook | yes | The key is built from stable labels, so pods of one service share it |
| `states` | array | Postgres alert_state | yes | Open instances, who was told what and when, and recent changes |
| `services` | array of {service, team, channel, tier} | Postgres service_routes | yes | Tier 1 is the most important |
| `windows` | array | Postgres maintenance_windows | yes | An empty service, environment or alert name matches all |
| `delivery` | {text, stormKey, truncated} | Alertmanager webhook | yes | Identifies the delivery and its alert group |
| `settings` | object | Settings | yes | Limits for paging, reminders, flapping and storms |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `decisions` | array of {alertKey, action, reason, service, team} | Postgres alert_decisions | page, notify, unstable, resolve, hold or ignore |
| `pages` | array | PagerDuty |  |
| `resolves` | array of {dedupKey} | PagerDuty |  |
| `posts` | array of {channel, text} | Slack | One message per team |
| `states` | array | Postgres alert_state |  |
| `counts` | object | Webhook answer |  |

### Example

Five alerts: one page, one repeat, one recovery, one without an owner.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T14:20:00.000Z",
  "delivery": {
    "text": "automation-desk\n{}:{cluster=\"eu-1\"}\na1f0c2d4e6b80911 firing 2026-03-10T14:17:30.120Z\nb2e1d3c5f7a90822 firing 2026-03-10T14:18:00.5Z\nc3a2b4d6e8f01733 firing 2026-03-10T12:00:00Z\nd4b3c5e7f9a12644 resolved 2026-03-10T13:35:00Z\ne5c4d6f8a0b23555 firing 2026-03-10T14:16:00Z",
    "stormKey": "storm|60a0695a",
    "truncated": 0
  },
  "alerts": [
    {
      "key": "alertname=CheckoutErrorRate|cluster=eu-1|namespace=shop|service=checkout|environment=prod",
      "fingerprint": "b2e1d3c5f7a90822",
      "status": "firing",
      "name": "CheckoutErrorRate",
      "service": "checkout",
      "environment": "production",
      "severity": "critical",
      "summary": "More than 5% of checkouts fail",
      "runbookUrl": "https://runbooks.example.com/checkout-errors",
      "sourceUrl": "https://prometheus.example.com/graph?g0.expr=up",
      "startsAt": "2026-03-10T14:18:00Z"
    },
    {
      "key": "alertname=CheckoutErrorRate|cluster=eu-1|namespace=shop|service=checkout|environment=prod",
      "fingerprint": "a1f0c2d4e6b80911",
      "status": "firing",
      "name": "CheckoutErrorRate",
      "service": "checkout",
      "environment": "production",
      "severity": "critical",
      "summary": "More than 5% of checkouts fail",
      "runbookUrl": "https://runbooks.example.com/checkout-errors",
      "sourceUrl": "https://prometheus.example.com/graph?g0.expr=up",
      "startsAt": "2026-03-10T14:17:30Z"
    },
    {
      "key": "alertname=PaymentsLatencyHigh|cluster=eu-1|namespace=shop|service=payments|environment=prod",
      "fingerprint": "c3a2b4d6e8f01733",
      "status": "firing",
      "name": "PaymentsLatencyHigh",
      "service": "payments",
      "environment": "production",
      "severity": "warning",
      "summary": "p95 latency above 800 ms",
      "runbookUrl": "",
      "sourceUrl": "https://prometheus.example.com/graph?g0.expr=up",
      "startsAt": "2026-03-10T12:00:00Z"
    },
    {
      "key": "alertname=SearchQueueBacklog|cluster=eu-1|namespace=shop|service=search|environment=prod",
      "fingerprint": "d4b3c5e7f9a12644",
      "status": "resolved",
      "name": "SearchQueueBacklog",
      "service": "search",
      "environment": "production",
      "severity": "critical",
      "summary": "Index queue above 10,000 messages",
      "runbookUrl": "",
      "sourceUrl": "https://prometheus.example.com/graph?g0.expr=up",
      "startsAt": "2026-03-10T13:35:00Z"
    },
    {
      "key": "alertname=DiskAlmostFull|cluster=eu-1|namespace=back-office|service=legacy-reports|environment=prod",
      "fingerprint": "e5c4d6f8a0b23555",
      "status": "firing",
      "name": "DiskAlmostFull",
      "service": "legacy-reports",
      "environment": "production",
      "severity": "warning",
      "summary": "Less than 10% free on /data & falling",
      "runbookUrl": "",
... 85 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "send",
  "counts": {
    "alerts": 5,
    "keys": 4,
    "told": 3,
    "held": 1
  },
  "decisions": [
    {
      "alertKey": "alertname=CheckoutErrorRate|cluster=eu-1|namespace=shop|service=checkout|environment=prod",
      "action": "page",
      "reason": "New",
      "service": "checkout",
      "team": "checkout"
    },
    {
      "alertKey": "alertname=DiskAlmostFull|cluster=eu-1|namespace=back-office|service=legacy-reports|environment=prod",
      "action": "notify",
      "reason": "New",
      "service": "legacy-reports",
      "team": "unowned"
    },
    {
      "alertKey": "alertname=PaymentsLatencyHigh|cluster=eu-1|namespace=shop|service=payments|environment=prod",
      "action": "hold",
      "reason": "Repeat for PaymentsLatencyHigh",
      "service": "payments",
      "team": "payments"
    },
    {
      "alertKey": "alertname=SearchQueueBacklog|cluster=eu-1|namespace=shop|service=search|environment=prod",
      "action": "resolve",
      "reason": "Resolved after 45 min",
      "service": "search",
      "team": "discovery"
    }
  ],
  "pages": [
    {
      "dedupKey": "alertname=CheckoutErrorRate|cluster=eu-1|namespace=shop|service=checkout|environment=prod",
      "summary": "CheckoutErrorRate on checkout: More than 5% of checkouts fail",
      "source": "checkout",
      "component": "checkout",
      "group": "production",
      "class": "CheckoutErrorRate",
      "timestamp": "2026-03-10T14:17:30Z",
      "links": [
        {
          "href": "https://runbooks.example.com/checkout-errors",
... 108 more lines in cases.json
```

</details>

## Set it up

1. Run [schema.sql](schema.sql) in PostgreSQL 14 or later. Then fill service_routes with service, team, Slack channel and tier.
2. In Alertmanager add a webhook receiver with the workflow's production URL, send_resolved: true and http_config.authorization with your token. Set repeat_interval to 1h, because this flow now decides who hears a repeat.
3. Connect the webhook's Header Auth credential: name Authorization, value Bearer and your token.
4. In PagerDuty create an Events API v2 integration. Store its key in a Custom Auth credential as {"body": {"routing_key": "..."}} and use it on both PagerDuty nodes. The Python and Rust versions read PAGERDUTY_ROUTING_KEY and DATABASE_URL.
5. Set the triage and platform channels in Settings and connect Slack and Postgres.
6. Run it for a week next to your current route. Read alert_decisions, adjust the limits, then switch over.
7. Delete alert_deliveries rows older than a week with a nightly job.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Alertmanager webhook | webhook | yes |
| Settings | set | no |
| Normalise alerts | code | no |
| Readable payload? | if | no |
| Keep rejected payload | postgres | yes |
| Warn platform team | slack | yes |
| Answer rejected | respondToWebhook | no |
| Claim delivery | postgres | yes |
| Ours to handle? | if | no |
| Look up other copy | postgres | yes |
| Copy finished? | if | no |
| Answer duplicate | respondToWebhook | no |
| Ask for a retry | respondToWebhook | no |
| Read alert state | postgres | yes |
| Read service routes | postgres | yes |
| Read maintenance windows | postgres | yes |
| Wait for context | merge | no |
| Build input | code | no |
| Decide per alert | code (logic.js) | no |
| One item per page | splitOut | no |
| Page on-call | httpRequest | yes |
| One item per closed incident | splitOut | no |
| Close incident | httpRequest | yes |
| One item per channel | splitOut | no |
| Post to team | slack | yes |
| Wait for messages | merge | no |
| Rows to save | code | no |
| Save alert state | postgres | yes |
| Log every decision | postgres | yes |
| Finish delivery | postgres | yes |
| Answer accepted | respondToWebhook | no |

</details>

### Python and Rust

Set `DATABASE_URL`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DEFAULT_CHANNEL`, `FLAP_START`, `FLAP_STOP`, `FLAP_WINDOW_MINUTES`, `KEY_LABELS`, `PAGE_MAX_TIER`, `PLATFORM_CHANNEL`, `REMINDER_MINUTES`, `STALE_HOURS`, `STORM_SIZE`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/alert-dedup-routing/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin alert-dedup-routing -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/alert-dedup-routing` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the delivery | Custom webhook | Webhooks by Zapier |
| Claim it once | PostgreSQL and Router | PostgreSQL and Filter |
| Load what is known | PostgreSQL | PostgreSQL |
| Judge each alert key | HTTP to serve.py | Webhooks to serve.py |
| Group a storm | HTTP to serve.py | Webhooks to serve.py |
| Tell people | PagerDuty, Slack | PagerDuty, Slack |
| Remember and answer | PostgreSQL, Webhook response | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| PagerDuty or Slack is down | The run fails and answers 500 before state is saved. Alertmanager retries, and after 2 minutes a retry repeats the work. PagerDuty merges repeats by dedup key. A Slack message may appear twice |
| Postgres is down | Nothing can be decided, so the run fails and Alertmanager retries. Keep one direct Alertmanager route to PagerDuty for a dead-man's-switch alert |
| Alertmanager sends no recovery | The alert stays open here until 24 hours pass without news. Set send_resolved to true |
| Two groups carry the same alert key at the same moment | The later save wins, so one instance may be missed until the next delivery. Group by the same labels as the key |
| A shared key hides a second fault | The doubling rule reports it. Add instance to keyLabels if each machine needs its own alert |
| Alertmanager cuts a long list | The triage channel is told how many alerts are missing |

**Running it twice.** The delivery is claimed in Postgres by a hash of its receiver, group and alerts. A finished copy is ignored for 4 minutes, which is shorter than Alertmanager's default 5 minute group interval, so real repeats still count. State is written after messages, so a crash repeats a message rather than losing it.

**Security and privacy.** The webhook needs a token, because anyone who can post to it can page people. The PagerDuty routing key lives in a credential, not in the workflow. Alert text is escaped before it reaches Slack. All queries use parameters.

**Limits.** It decides who hears about an alert, not whether the alert is right. It acts only when Alertmanager sends something, so a reminder or the end of a maintenance window waits for the next repeat. It does not link different alerts that share a cause, except when they arrive together in one group.

## Measure it

- Pages per on-call shift
- Share of deliveries that sent nothing
- Alerts marked unstable each week
- Alerts without an owner
- Minutes from first firing to page

## Sources

- [Prometheus: Alertmanager configuration](https://prometheus.io/docs/alerting/latest/configuration/). Webhook payload, send_resolved, max_alerts, and the 5 minute group and 4 hour repeat defaults.
- [Alertmanager source: notify/util.go](https://raw.githubusercontent.com/prometheus/alertmanager/main/notify/util.go). Retries 5xx answers and not 4xx ones, which decides how this flow answers.
- [PagerDuty: send an alert event](https://docs.pagerduty.com/developer/send-alert-event). Endpoint, event fields and the 255 character limit on dedup_key.
- [Google SRE workbook: Being on-call](https://sre.google/workbook/on-call/). Counts one incident per problem, however many alerts fired, and targets at most two per shift.
- [Shinken: detection and handling of state flapping](https://shinken.readthedocs.io/en/latest/07_advanced/flapping.html). Separate start and stop thresholds, with notifications held in between.
- [Rootly: alert deduplication](https://docs.rootly.com/alerts/alert-deduplication). How a commercial tool does it today, and why keys must avoid text and timestamps.
