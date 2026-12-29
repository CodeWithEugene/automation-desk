# Disk-full forecast with one ticket per volume

Works out every hour how long each volume has before it runs out of space or inodes, pages only for the urgent ones, keeps one Jira ticket per volume and says when monitoring itself is blind.

![Flow of Disk-full forecast with one ticket per volume: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** prometheus, capacity, disk, pagerduty, jira

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/disk-full-forecast/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin disk-full-forecast` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A fixed "disk over 90%" alert is late for a volume that fills in two hours and noisy for one that has sat at 91% for a year. Trend alerts help, but a single window is fooled by a clean-up or a short burst, the same volume alerts again and again, and nobody notices when a host stops reporting at all.

**Who it helps:** On-call engineers, Platform and infrastructure teams, Database administrators.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A percentage threshold fires when it is too late or never stops firing | Each volume gets hours-until-full from its own trend, checked against a second window |
| A clean-up makes the trend look like it is falling | Only the data since the last jump in free space is used |
| The same full disk opens new alerts all week | One ticket per volume, commented when it gets worse, calmer or recovers |
| A host that stops exporting looks healthy | Registered volumes without metrics are listed, and an unreadable Prometheus is reported |

## How it works

**Trigger.** Every hour.

1. **Hourly schedule** (trigger). Sets a 24 hour window with one sample an hour.
2. **Read what is known** (store). Reads volume owners and the findings already open.
3. **Query Prometheus** (fetch). Free bytes, size, free inodes and inode totals.
4. **Forecast each volume** (logic). Fits a line to the last 6 hours and to the data since the last clean-up, then grades the volume.
5. **Page and clear** (action). Opens a PagerDuty incident for a new urgent volume and resolves it when the urgency passes.
6. **Track in Jira** (action). Opens one ticket per volume and comments on changes. A person closes it.
7. **Summarise** (action). One Slack message when something changed.

### Decision rules

- A rise in free space of more than 5% of the volume is a clean-up or resize. Only data after the last one is used.
- Hours left come from a least-squares line: over the last 6 hours (at least 3 samples) and over all data kept (at least 4).
- Page: under 3% free, or 4 hours or less on the 6 hour trend, or 24 hours or less confirmed by 48 hours or less on the longer trend while at most 40% is free.
- Ticket: under 10% free, or 14 days or less on the longer trend, or 24 hours or less on an unconfirmed recent burst.
- Inodes are graded the same way. The worse of space and inodes counts.
- A page clears only at 5% free or more with over 48 hours left on the recent trend. A ticket clears only at 12% or more with over 21 days left.
- A volume marked not pageable gets an urgent ticket instead of a page. A muted volume gets no new ticket, but can still page.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `volumes` | array of {instance, mountpoint, sizeBytes, free, inodesTotal, inodesFree} | Prometheus with node_exporter | yes | free and inodesFree are [unix time, value] points over 24 hours |
| `registered` | array of {key, owner, pageable, muteUntil} | Volumes tab | no | Who owns a volume, whether it may page, and a date until which new tickets are held |
| `findings` | array of {key, level, issueKey} | Findings tab | no | The last row per volume, unless it is ok |
| `metricsError` | text or null | Prometheus | yes | Set when any of the four queries failed |
| `now` | text | Clock | yes | ISO time |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `pages and resolves` | array | PagerDuty |  |
| `tickets, updates and recoveries` | array | Jira and the Findings tab |  |
| `missing` | array | Slack | Registered volumes with no metrics |
| `message` | text | Slack | Empty when nothing changed |

### Example

A database volume with 12 hours left pages, a slow log volume gets a ticket, an old ticket recovers.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-05T08:00:00.000Z",
  "metricsError": null,
  "volumes": [
    {
      "instance": "db-01:9100",
      "mountpoint": "/var/lib/postgresql",
      "sizeBytes": 500000000000,
      "free": [
        [
          1767513600,
          180000000000
        ],
        [
          1767535200,
          150000000000
        ],
        [
          1767556800,
          120000000000
        ],
        [
          1767578400,
          90000000000
        ],
        [
          1767582000,
          85000000000
        ],
        [
          1767585600,
          80000000000
        ],
        [
          1767589200,
          75000000000
        ],
        [
          1767592800,
          70000000000
        ],
        [
          1767596400,
          65000000000
        ],
        [
          1767600000,
          60000000000
        ]
      ],
      "inodesTotal": 32768000,
      "inodesFree": [
        [
          1767513600,
          30000000
        ],
        [
          1767535200,
          30000000
        ],
        [
          1767556800,
          30000000
        ],
        [
          1767578400,
          30000000
        ],
        [
          1767582000,
... 192 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "ok",
  "pages": [
    {
      "dedupKey": "disk:db-01:9100:/var/lib/postgresql",
      "summary": "db-01:9100 /var/lib/postgresql: 12% space free, full in about 12 h",
      "source": "db-01:9100",
      "owner": "dana@example.com"
    }
  ],
  "resolves": [],
  "tickets": [
    {
      "key": "db-01:9100 /var/lib/postgresql",
      "level": "page",
      "hoursLeft": 12,
      "summary": "Disk filling up: db-01:9100 /var/lib/postgresql",
      "description": "db-01:9100 /var/lib/postgresql: 12% space free, full in about 12 h\nOwner: dana@example.com\nLast 6 hours: 12 h left. Last 24 hours: 12 h left.\nFree space or grow the volume before it fills."
    },
    {
      "key": "web-01:9100 /var/log",
      "level": "ticket",
      "hoursLeft": 160,
      "summary": "Disk filling up: web-01:9100 /var/log",
      "description": "web-01:9100 /var/log: 40% space free, full in about 160 h\nOwner: sam@example.com\nLast 6 hours: 160 h left. Last 24 hours: 160 h left.\nFree space or grow the volume before it fills."
    }
  ],
  "updates": [],
  "recoveries": [
    {
      "key": "app-01:9100 /",
      "issueKey": "OPS-90",
      "comment": "Recovered: app-01:9100 /: 55% space free, no downward trend. Check the cause before closing."
    }
  ],
  "missing": [
    "backup-01:9100 /backup"
  ],
  "muted": [],
  "volumes": [
    {
      "key": "db-01:9100 /var/lib/postgresql",
      "level": "page",
      "cause": "space",
      "freePct": 12,
      "hoursLeft": 12
    },
    {
      "key": "web-01:9100 /var/log",
      "level": "ticket",
... 14 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Volumes (instance, mountpoint, owner, pageable, muteUntil) and Findings (key, level, issueKey, hoursLeft, loggedAt).
2. Set the Prometheus address, sheet ID, Slack channel and Jira project in Settings. Add the Prometheus token as a header credential.
3. Store the PagerDuty Events API v2 key in a Custom Auth credential as {"body": {"routing_key": "..."}}. The programs read PAGERDUTY_ROUTING_KEY and PROMETHEUS_TOKEN.
4. Run it for a few days against your own volumes and mute the ones with known sawtooth patterns.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every hour | scheduleTrigger | no |
| Settings | set | no |
| Read volume register | googleSheets | yes |
| Read open findings | googleSheets | yes |
| Set query window | code | no |
| Fetch free space | httpRequest | yes |
| Fetch volume size | httpRequest | yes |
| Fetch free inodes | httpRequest | yes |
| Fetch inode total | httpRequest | yes |
| Wait for all metrics | merge | no |
| Build input | code | no |
| Forecast volumes | code (logic.js) | no |
| Metrics readable? | if | no |
| Warn that monitoring is blind | slack | yes |
| One item per page | splitOut | no |
| Page on-call | httpRequest | yes |
| One item per cleared page | splitOut | no |
| Resolve page | httpRequest | yes |
| One item per new ticket | splitOut | no |
| Open ticket | jira | yes |
| Record ticket | googleSheets | yes |
| One item per changed ticket | splitOut | no |
| Comment change | jira | yes |
| Record change | googleSheets | yes |
| One item per recovery | splitOut | no |
| Comment recovery | jira | yes |
| Record recovery | googleSheets | yes |
| Anything changed? | if | no |
| Post summary | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `PAGERDUTY_ROUTING_KEY`, `PROMETHEUS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `PROMETHEUS_URL`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/devops-sre/disk-full-forecast/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin disk-full-forecast -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/disk-full-forecast` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Hourly schedule | Scheduler | Schedule by Zapier |
| Read what is known | Google Sheets | Google Sheets |
| Query Prometheus | HTTP | Webhooks by Zapier |
| Forecast each volume | HTTP to serve.py | Webhooks to serve.py |
| Page and clear | HTTP | PagerDuty |
| Track in Jira | Jira, Google Sheets | Jira, Google Sheets |
| Summarise | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Prometheus is down or a query fails | Nothing is forecast or cleared. Slack is told that monitoring is blind, once per run |
| A host stops exporting | Registered volumes with no series are listed, at 08:00 UTC or with other changes. Keep a separate target-down alert |
| Jira fails after the page was sent | No row is written, so the next run tries again. PagerDuty merges the repeat by its dedup key |
| A volume has fewer than 4 samples | No trend is used and an open finding is not cleared. The percent-free rules still apply |
| Growth comes in daily steps | A straight line misreads it. Widen the window in the queries or mute the volume and watch it by hand |

**Running it twice.** The last Findings row per volume is its state. A run with the same data sends no new page, ticket or comment. A failure between Jira and the sheet can open a second ticket on the next run.

**Security and privacy.** Needs a read token for Prometheus and a Jira account that can create issues. The PagerDuty routing key lives in a credential. No file contents are read.

**Limits.** A linear trend over one day. It does not learn weekly patterns, does not see read-only remounts, and never deletes or grows anything.

## Measure it

- Disks that filled without warning
- Pages that needed no action
- Hours of notice before a volume filled

## Sources

- [node_exporter mixin alert rules](https://raw.githubusercontent.com/prometheus/node_exporter/master/docs/node-mixin/alerts/alerts.libsonnet). How this is usually done: percent free combined with predict_linear, for bytes and inodes.
- [Prometheus HTTP API](https://prometheus.io/docs/prometheus/latest/querying/api/). Range query parameters and the matrix response.
- [PagerDuty: send an alert event](https://docs.pagerduty.com/developer/send-alert-event). Events API v2 endpoint and dedup keys.
