# Incremental API extract with a safe checkpoint

Copies only changed Zendesk tickets and users into Postgres, and moves the saved cursor only after the rows are confirmed in the table.

![Flow of Incremental API extract with a safe checkpoint: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Data engineering and analytics](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** incremental-sync, elt, zendesk, postgres, checkpointing

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/data-analytics/incremental-api-extract/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin incremental-api-extract` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Scripts that pull an API on a timer usually save the new position first and load second, or filter on an updated time that the source does not bump for every change. A crash, a rate limit or one odd record then leaves a hole that nobody sees until a report disagrees with the source months later.

**Who it helps:** Data engineers, Analytics engineers, Support operations analysts.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A failed load still advances the bookmark | The cursor is saved only when the database confirms every row |
| Re-reading a page creates duplicates or restores an old version | An upsert keeps one row per ID and ignores older copies |
| The pipeline is silent for days | Refused tokens, held pages and stale streams reach Slack and Jira |

## How it works

**Trigger.** Every 15 minutes, one page of up to 1,000 records for each stream. A backlog is worked off over later runs.

1. **Schedule** (trigger). Runs often enough to keep up with the rate limit.
2. **Plan requests** (decision). Uses the saved cursor. Without one, starts 10 minutes before the watermark.
3. **Fetch a page** (fetch). Calls the cursor based incremental export. A failure is passed on rather than ending the run.
4. **Assess pages** (logic). Classifies each reply, removes repeats, quarantines bad records and works out the next checkpoint.
5. **Load** (store). Upserts rows without letting an older copy win.
6. **Verify and checkpoint** (decision). Counts the rows now present and saves a cursor only for streams that are complete.
7. **Report** (action). Posts problems, opens a ticket for the ones that need a person and logs the run.

### Decision rules

- HTTP 429 changes nothing and counts as no failure. The next run asks again.
- HTTP 400 or 422 on a saved cursor drops the cursor. The next run restarts from the watermark.
- HTTP 401 or 403 opens a ticket at once, one time.
- If more than 5% of a page lacks an id or a UTC updated_at, nothing from it is loaded. At 5% or less the bad records are quarantined.
- For a repeated id, the copy with the newest updated_at wins.
- If more data is reported but the cursor does not change, the stream is marked stalled.
- A third failure in a row opens a ticket. No success for 6 hours is added to the alert.
- A cursor is saved only after the rows of that stream are counted in the table.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `pages` | array of {stream, state, httpStatus, items, afterCursor, endOfStream} | Zendesk and Postgres | yes |  |
| `settings` | object | Settings | yes | Hold a page above 5% bad records, ticket after 3 failures, stale after 6 hours |
| `now` | text | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `rows` | array | Postgres raw_records |  |
| `rejects` | array | Postgres extract_quarantine |  |
| `states` | array | Postgres extract_state |  |
| `alerts` | array | Slack |  |
| `tickets` | array | Jira |  |

### Example

recorded run: a repeat is removed, a deletion flagged, users still catching up.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T05:00:00.000Z",
  "settings": {
    "maxBadPct": 5,
    "failAlert": 3,
    "staleHours": 6
  },
  "pages": [
    {
      "stream": "tickets",
      "state": {
        "cursor": "c0",
        "watermark": "2026-12-29T04:00:00Z",
        "failures": 0,
        "lastSuccessAt": "2026-12-29T04:45:00Z"
      },
      "httpStatus": null,
      "items": [
        {
          "id": 501,
          "updatedAt": "2026-12-29T04:50:00Z",
          "deleted": false,
          "payload": {
            "id": 501,
            "updated_at": "2026-12-29T04:50:00Z",
            "status": "open",
            "subject": "Login fails"
          }
        },
        {
          "id": 501,
          "updatedAt": "2026-12-29T04:55:00Z",
          "deleted": false,
          "payload": {
            "id": 501,
            "updated_at": "2026-12-29T04:55:00Z",
            "status": "pending",
            "subject": "Login fails"
          }
        },
        {
          "id": 502,
          "updatedAt": "2026-12-29T04:52:00Z",
          "deleted": true,
          "payload": {
            "id": 502,
            "updated_at": "2026-12-29T04:52:00Z",
            "status": "deleted",
            "subject": "Spam"
          }
        }
      ],
      "afterCursor": "c1",
      "endOfStream": true
    },
    {
      "stream": "users",
      "state": {
        "cursor": "u0",
        "watermark": "2026-12-29T04:00:00Z",
        "failures": 0,
        "lastSuccessAt": "2026-12-29T04:45:00Z"
      },
      "httpStatus": null,
      "items": [
        {
          "id": 9001,
          "updatedAt": "2026-12-29T04:30:00Z",
          "deleted": false,
          "payload": {
... 13 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "rows": [
    {
      "stream": "tickets",
      "id": 501,
      "updatedAt": "2026-12-29T04:55:00Z",
      "deleted": false,
      "payload": {
        "id": 501,
        "updated_at": "2026-12-29T04:55:00Z",
        "status": "pending",
        "subject": "Login fails"
      }
    },
    {
      "stream": "tickets",
      "id": 502,
      "updatedAt": "2026-12-29T04:52:00Z",
      "deleted": true,
      "payload": {
        "id": 502,
        "updated_at": "2026-12-29T04:52:00Z",
        "status": "deleted",
        "subject": "Spam"
      }
    },
    {
      "stream": "users",
      "id": 9001,
      "updatedAt": "2026-12-29T04:30:00Z",
      "deleted": false,
      "payload": {
        "id": 9001,
        "updated_at": "2026-12-29T04:30:00Z",
        "active": true,
        "name": "Amina Otieno",
        "email": "amina@example.com"
      }
    }
  ],
  "rejects": [],
  "alerts": [],
  "states": [
    {
      "stream": "tickets",
      "cursor": "c1",
      "watermark": "2026-12-29T04:55:00Z",
      "failures": 0,
      "succeeded": true,
      "status": "loaded"
... 32 more lines in cases.json
```

</details>

## Set it up

1. Create raw_records (stream, id, updated_at, deleted, payload, primary key stream and id), extract_state (stream primary key, cursor, watermark, failures, status, last_success_at), extract_quarantine and extract_runs.
2. Set the Zendesk subdomain, start time, channel and Jira project in Settings, and connect Zendesk, Postgres, Slack and Jira.
3. For another API, change the plan and input steps. The checkpoint rules stay the same.

### n8n

The workflow has 22 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 15 minutes | scheduleTrigger | no |
| Settings | set | no |
| Read extract state | postgres | yes |
| Plan requests | code | no |
| Fetch page | httpRequest | yes |
| Build input | code | no |
| Assess pages | code (logic.js) | no |
| One bad record each | splitOut | no |
| Quarantine record | postgres | yes |
| Anything to load? | if | no |
| One row each | splitOut | no |
| Upsert row | postgres | yes |
| Rows written | code | no |
| Verify load | postgres | yes |
| Confirm cursors | code | no |
| One state each | splitOut | no |
| Save cursor | postgres | yes |
| Anything to tell? | if | no |
| Tell the data team | slack | yes |
| One ticket each | splitOut | no |
| Open ticket | jira | yes |
| Log run | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `FAIL_ALERT`, `INITIAL_START_TIME`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LOOKBACK_MINUTES`, `MAX_BAD_PCT`, `PAGE_SIZE`, `SLACK_CHANNEL`, `STALE_HOURS`, `STREAMS`, `ZENDESK_SUBDOMAIN`.

```bash
python3 automations/data-analytics/incremental-api-extract/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin incremental-api-extract -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/incremental-api-extract` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Schedule | Scheduler | Schedule by Zapier |
| Plan requests | Postgres | PostgreSQL |
| Fetch a page | HTTP | Webhooks by Zapier |
| Assess pages | HTTP to serve.py | Webhooks to serve.py |
| Load | Postgres | PostgreSQL |
| Verify and checkpoint | Postgres | PostgreSQL |
| Report | Slack, Jira | Slack, Jira |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The run dies between load and checkpoint | The next run reads the same page again and the upsert makes it harmless |
| A record is changed without a new updated_at | Zendesk exports by generated_timestamp, so system changes are returned, and an equal updated_at still overwrites |
| Deleted records | Deleted tickets and inactive users arrive in the stream and are flagged rather than removed |
| A backlog larger than one page | Each run takes one page per stream. Shorten the interval, within the rate limit, to catch up faster |

**Running it twice.** Rows are keyed on stream and id and written with an upsert. Checkpoints are written last. A repeated run can repeat a quarantine row and an alert.

**Security and privacy.** Raw payloads hold names and email addresses, so restrict the schema as you would the source. Use a read-only token where your plan allows it. Alerts carry counts and status codes only.

**Limits.** The exact status Zendesk returns for an expired cursor was not confirmed, so 400 and 422 are both treated that way. Hard-deleted records that never appear in the export are not detected. Zendesk limits incremental exports to about 10 requests a minute.

## Measure it

- Minutes between a change and its row
- Failed runs per week
- Quarantined records
- Streams catching up

## Sources

- [Zendesk incremental exports](https://developer.zendesk.com/api-reference/ticketing/ticket-management/incremental_exports/). Cursor endpoints, after_cursor, end_of_stream, rate limits and the one-minute exclusion.
- [Airbyte incremental append and deduped](https://docs.airbyte.com/platform/using-airbyte/core-concepts/sync-modes/incremental-append-deduped). How cursor and primary key are used, and that delivery is at least once.
