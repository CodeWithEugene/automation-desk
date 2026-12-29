# Cron heartbeat monitor that notices silent failures

Jobs report start, success and failure; a sweep compares that with each job's cron schedule and finds runs that are missed, stuck, failed or finished far too fast.

![Flow of Cron heartbeat monitor that notices silent failures: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** cron, heartbeat, monitoring, pagerduty, postgres

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/cron-heartbeat-monitor/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin cron-heartbeat-monitor` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Cron is silent. A backup that stopped running weeks ago looks exactly like one that runs fine, until someone needs it. Simple "did it ping" monitors still miss a job that hangs, one that reports success after doing nothing, and they bury the real problem under alerts from every job that depends on it.

**Who it helps:** Platform and operations teams, Data engineers, Anyone who owns scheduled jobs.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A missed job is found when its output is needed | The sweep reports it once the schedule plus grace time has passed |
| A hung job looks like a running job | Each job has a time limit and an overrun is reported |
| A job that does nothing still exits 0 | A run far shorter than its usual duration is flagged |
| One broken job causes alerts from all that follow it | Jobs waiting on a broken upstream job are marked blocked, without their own alert |

## How it works

**Trigger.** Jobs post {event, job, runId} with event start, success or fail. A timer posts {event: sweep} every 5 minutes.

1. **Receive a ping or sweep** (trigger). Checks the token and the fields.
2. **Store the ping** (store). Saves it once and answers the job straight away.
3. **Load** (fetch). Reads the job register, recent pings and the alert states.
4. **Judge each job** (logic). Evaluates the cron schedule, run times and dependencies.
5. **Tell people** (action). Posts to the job's channel, pages for critical jobs, resolves on recovery and emails a lead after an hour.
6. **Check in with an outside watcher** (action). After each sweep, so a dead monitor is noticed.

### Decision rules

- A run is missed when the newest cron slot older than the grace time has no ping. A ping up to 1 minute early counts.
- An unfinished run older than the job's limit is an overrun.
- Suspicious: at least 5 earlier successful runs with a median of 5 minutes or more, and this run took under 20% of it. It never pages.
- A job waiting on a missed, stuck or failed upstream job is blocked and not alerted.
- Alert when a job turns bad or changes kind, remind after 240 minutes, email the lead after 60 minutes for critical jobs.
- Only a finished successful run recovers a job.
- Both day fields restricted means either may match, as in cron.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `jobs` | array of {job, schedule, graceMin, maxRunMin, since, pausedUntil, dependsOn, owner, channel, critical} | Jobs tab | yes | Schedule is a five-field cron expression in UTC |
| `pings` | array of {job, event, runId, at} | Postgres | yes | Last 35 days |
| `states` | array of {job, status, badSince, alertedAt, escalatedAt} | Postgres | no | What has already been said |
| `scope` | job name or null | Request | yes | A ping judges its own job; a sweep judges all |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `messages` | array | Slack |  |
| `pages and resolves` | array | PagerDuty |  |
| `escalations` | array | Gmail |  |
| `states` | array | Postgres | Only jobs whose record changed |

### Example

A sweep finds a missed backup and a failed sync, and does not blame the job that waits for the backup.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-05T08:00:00.000Z",
  "scope": null,
  "jobs": [
    {
      "job": "nightly-backup",
      "schedule": "0 2 * * *",
      "graceMin": 30,
      "maxRunMin": 120,
      "since": "2026-01-01",
      "pausedUntil": "",
      "dependsOn": "",
      "owner": "nightly-backup@example.com",
      "channel": "",
      "critical": true
    },
    {
      "job": "export-report",
      "schedule": "0 * * * *",
      "graceMin": 10,
      "maxRunMin": 60,
      "since": "2026-01-01",
      "pausedUntil": "",
      "dependsOn": "",
      "owner": "export-report@example.com",
      "channel": "#reports",
      "critical": false
    },
    {
      "job": "billing-sync",
      "schedule": "30 7 * * *",
      "graceMin": 10,
      "maxRunMin": 60,
      "since": "2026-01-01",
      "pausedUntil": "",
      "dependsOn": "",
      "owner": "billing-sync@example.com",
      "channel": "",
      "critical": true
    },
    {
      "job": "warehouse-load",
      "schedule": "0 4 * * *",
      "graceMin": 10,
      "maxRunMin": 60,
      "since": "2026-01-01",
      "pausedUntil": "",
      "dependsOn": "nightly-backup",
      "owner": "warehouse-load@example.com",
      "channel": "",
      "critical": false
    }
  ],
  "pings": [
    {
      "job": "nightly-backup",
      "event": "start",
      "runId": "b1",
      "at": "2026-01-04T02:00:00.000Z"
    },
    {
      "job": "nightly-backup",
      "event": "success",
      "runId": "b1",
      "at": "2026-01-04T02:40:00.000Z"
    },
    {
      "job": "warehouse-load",
      "event": "success",
      "runId": "w1",
... 32 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "attention",
  "jobs": [
    {
      "job": "nightly-backup",
      "status": "missed"
    },
    {
      "job": "export-report",
      "status": "ok"
    },
    {
      "job": "billing-sync",
      "status": "failed"
    },
    {
      "job": "warehouse-load",
      "status": "blocked"
    }
  ],
  "messages": [
    {
      "channel": "#ops",
      "text": ":red_circle: nightly-backup is missed: no ping for the 2026-01-05 02:00 UTC run (1 run(s) missed). Owner: nightly-backup@example.com."
    },
    {
      "channel": "#ops",
      "text": ":red_circle: billing-sync is failed: the last run reported failure at 07:36 UTC. Owner: billing-sync@example.com."
    }
  ],
  "pages": [
    {
      "dedupKey": "cron:nightly-backup",
      "summary": "nightly-backup missed: no ping for the 2026-01-05 02:00 UTC run (1 run(s) missed)",
      "source": "nightly-backup"
    },
    {
      "dedupKey": "cron:billing-sync",
      "summary": "billing-sync failed: the last run reported failure at 07:36 UTC",
      "source": "billing-sync"
    }
  ],
  "resolves": [],
  "escalations": [],
  "states": [
    {
      "job": "nightly-backup",
      "status": "missed",
      "badSince": "2026-01-05T08:00:00.000Z",
      "alertedAt": "2026-01-05T08:00:00.000Z",
... 11 more lines in cases.json
```

</details>

## Set it up

1. Create the tables: pings(job text, event text, run_id text, at timestamptz, UNIQUE(job, run_id, event)) and monitor_state(job text PRIMARY KEY, status text, bad_since timestamptz, alerted_at timestamptz, escalated_at timestamptz).
2. Create a Jobs tab with the columns listed under inputs, one row per job.
3. In each job: run_id=$(date +%s)-$$, post start, run the command, then post success or fail with the same runId.
4. Start the sweep every 5 minutes: make a second n8n workflow with a Schedule Trigger and an HTTP Request that posts {"event": "sweep"} to the webhook with its auth header, or call it with curl from cron on another machine. Without it, missed jobs are noticed only when another job pings. Then create a check at an outside dead man's switch service for watcherUrl.

### n8n

The workflow has 26 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Heartbeat received | webhook | yes |
| Settings | set | no |
| Read request | code | no |
| Valid request? | if | no |
| Reject request | respondToWebhook | no |
| Is it a sweep? | if | no |
| Store ping | postgres | yes |
| Answer ping | respondToWebhook | no |
| Read job register | googleSheets | yes |
| Read recent pings | postgres | yes |
| Read job states | postgres | yes |
| Build input | code | no |
| Judge heartbeats | code (logic.js) | no |
| One item per state | splitOut | no |
| Save job state | postgres | yes |
| One item per message | splitOut | no |
| Tell the job owner | slack | yes |
| One item per page | splitOut | no |
| Page on-call | httpRequest | yes |
| One item per recovered job | splitOut | no |
| Resolve page | httpRequest | yes |
| One item per escalation | splitOut | no |
| Email the ops lead | gmail | yes |
| Was this a sweep? | if | no |
| Ping the outside watcher | httpRequest | yes |
| Answer sweep | respondToWebhook | no |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ESCALATE_MIN`, `ESCALATE_TO`, `MIN_HISTORY`, `MIN_MEDIAN_MIN`, `OPS_CHANNEL`, `REMIND_MIN`, `SHEET_ID`, `SHORT_RATIO`, `WATCHER_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/cron-heartbeat-monitor/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin cron-heartbeat-monitor -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/cron-heartbeat-monitor` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive a ping or sweep | Webhooks | Webhooks by Zapier |
| Store the ping | Postgres | Postgres |
| Load | Google Sheets, Postgres | Google Sheets, Postgres |
| Judge each job | HTTP to serve.py | Webhooks to serve.py |
| Tell people | Slack, PagerDuty, Gmail | Slack, PagerDuty, Gmail |
| Check in with an outside watcher | HTTP | Webhooks by Zapier |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The monitor or its timer stops | Each sweep pings an outside dead man's switch, which alerts when the pings stop |
| A ping is delivered twice | The database keeps one row per job, run and event |
| A job sends no run ID | The request is rejected with a 400 that says what is needed |
| An alert fails to send after the state was saved | The next sweep does not repeat it until the reminder is due. Watch the workflow's error runs |
| Two runs of one job overlap | Each has its own run ID. Only the newest unfinished run is timed |

**Running it twice.** Pings are unique on job, run and event. A state row is written only when something changes, so repeated sweeps stay quiet.

**Security and privacy.** The webhook needs a token, or anyone could fake a success. Job names are limited to safe characters. Messages contain job names and times only.

**Limits.** Schedules are read as UTC with numbers, ranges, lists and steps; month and day names, @daily and time zones are not supported. Cron slots are searched 35 days back, so yearly jobs are not covered.

## Measure it

- Missed runs found before anyone needed the output
- Time from due time to alert
- Alerts that needed no action

## Sources

- [Healthchecks.io: measuring script run time](https://healthchecks.io/docs/measuring_script_run_time/). How hosted monitors pair start and success pings with run IDs.
- [crontab(5) manual page](https://man7.org/linux/man-pages/man5/crontab.5.html). Field ranges and the either-day rule.
- [PagerDuty: send an alert event](https://docs.pagerduty.com/developer/send-alert-event). Trigger and resolve with a dedup key.
