# Flood gauge early warning

Every 15 minutes, reads river gauges and official forecasts, turns stage, rate of rise and expected crest into one flood level per site, and tells the right people when that level changes.

![Flow of Flood gauge early warning: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** flood, hydrology, river-gauge, usgs, noaa

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/flood-gauge-early-warning/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin flood-gauge-early-warning` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Teams with sites beside a river watch gauge pages by hand and learn about a fast rise too late. Simple threshold alerts make it worse. They repeat every few minutes, fire on a single bad reading, flap when the water sits near the line, and go silent when the gauge itself fails in the flood. A stage is also meaningless without the local flood stages and the datum they belong to.

**Who it helps:** Site and construction managers near rivers, County and municipal flood teams, Water utilities and environmental consultants.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody refreshes gauge pages through the night | One request reads all gauges every 15 minutes, and silence means that nothing changed |
| An alert fires only once the water is already over the line | The rate of rise and the official forecast raise the level before the stage is reached |
| One bad sensor reading wakes everybody up | Single spikes are dropped. A jump in the newest reading waits one interval, and is paged at once if it would mean flooding |
| The gauge fails at the peak and the dashboard looks calm | A silent gauge keeps the last flood level, pages the duty officer and opens a repair ticket |

## How it works

**Trigger.** Every 15 minutes, the usual recording interval of USGS gauges.

1. **Start every 15 minutes** (trigger). Reads the gauge list with contacts and any local limits.
2. **Collect stage and forecast** (fetch). Gets six hours of stage from USGS, and flood stages, a second reading and the river forecast from the National Weather Service.
3. **Recall the last run** (store). Loads the level, peak, messages and faults of each gauge from Postgres, and unanswered pages from PagerDuty.
4. **Clean the readings** (logic). Drops single spikes, holds back a sudden last jump, and compares USGS with the National Weather Service.
5. **Set the flood level** (decision). Takes the highest of the observed stage, the projected stage and the forecast crest. Hysteresis and a hold time stop flapping.
6. **Tell people by severity** (action). Action stage goes to Slack. Flooding also goes to the site contact. Moderate and major flooding page the duty officer.
7. **Look after failing gauges** (action). Posts the fault and opens a repair ticket. A gauge lost during flooding is paged.
8. **Chase unanswered pages** (human). After 15 minutes without an acknowledgement, the deputy gets an email and the channel is notified. This happens once per page.
9. **Record and report alive** (store). Saves state and a log row per gauge, then pings a watchdog that raises an alarm if the pings stop.

### Decision rules

- The observed level is the highest flood stage that the current reading has reached. Stages come from the gauge list, then from the National Weather Service, then from the last saved copy.
- The rate of rise is the least-squares slope of the last 2 hours. It needs at least 4 readings that span an hour.
- If the rate reaches the limit for the gauge (1 ft/h unless you set one), the stage is projected 3 hours ahead. A projection raises the level by one category at most, because rivers do not rise in a straight line. A fast rise in low water is a watch.
- A forecast crest within 48 hours counts in full if its category starts within 24 hours. A later one is a watch. A forecast issued more than 30 hours ago is ignored.
- The level falls only when the stage is at least 0.3 ft below the line and 3 hours have passed since the last message. It never falls while the gauge is silent.
- A reading that differs from both neighbours by more than 2 ft is dropped. A 2 ft jump in the newest reading waits for the next one.
- Readings older than 2 hours are stale. A gap above 0.5 ft between USGS and the National Weather Service is reported as a possible datum or sensor mismatch.
- Contacts get a message when the level changes and every 6 hours during flooding.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `gauges` | array of {id, name, contact, riseLimit, stages, nws, readings, forecast, state} | Google Sheet, USGS, National Weather Service and Postgres | yes | Stage in feet above gauge datum. Stages lists action, minor, moderate and major |
| `openPages` | array of {key, createdAt} | PagerDuty | yes | Pages that nobody has acknowledged |
| `settings` | object | Settings | yes | Limits for spikes, stale data, trend, forecast, hysteresis and acknowledgement |
| `now` | text | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `changes` | array | Slack, Gmail and PagerDuty | New, raised, lowered, cleared or still-flooding sites, with the route for each |
| `faults` | array | Slack, Jira and PagerDuty | Stale, jumping or badly configured gauges |
| `escalations` | array | Gmail and Slack | Pages without an answer |
| `rows` | array | Postgres | Level and reason for every gauge in every run |
| `highestLevel` | number from 0 to 4 | Run history |  |

### Example

Six gauges: a projected minor flood, a new moderate flood, an unanswered page, a gauge lost in high water, one back to normal, one far forecast.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-04T14:20Z",
  "gauges": [
    {
      "id": "PTTP1",
      "name": "Ohio River at Pittsburgh",
      "contact": "site-a@example.com",
      "riseLimit": 1,
      "stages": [
        18,
        22,
        25,
        28
      ],
      "nws": {
        "ft": 21.4,
        "time": "2026-03-04T14:15Z"
      },
      "readings": [
        {
          "time": "2026-03-04T12:15Z",
          "ft": 19.0
        },
        {
          "time": "2026-03-04T12:30Z",
          "ft": 19.3
        },
        {
          "time": "2026-03-04T12:45Z",
          "ft": 19.6
        },
        {
          "time": "2026-03-04T13:00Z",
          "ft": 27.1
        },
        {
          "time": "2026-03-04T13:15Z",
          "ft": 20.2
        },
        {
          "time": "2026-03-04T13:30Z",
          "ft": 20.5
        },
        {
          "time": "2026-03-04T13:45Z",
          "ft": 20.8
        },
        {
          "time": "2026-03-04T14:00Z",
          "ft": 21.1
        },
        {
          "time": "2026-03-04T14:15Z",
          "ft": 21.4
        }
      ],
      "forecast": {
        "issued": "2026-03-04T11:05Z",
        "points": [
          {
            "time": "2026-03-04T18:00Z",
            "ft": 22.6
          },
          {
            "time": "2026-03-05T00:00Z",
            "ft": 23.4
          },
          {
            "time": "2026-03-05T12:00Z",
            "ft": 21.9
... 389 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "highestLevel": 3,
  "changes": [
    {
      "gaugeId": "PTTP1",
      "name": "Ohio River at Pittsburgh",
      "kind": "raise",
      "route": "flood",
      "level": 2,
      "previousLevel": 1,
      "basis": "projected",
      "contact": "site-a@example.com",
      "email": true,
      "pageKey": null,
      "title": "Minor flooding expected soon at Ohio River at Pittsburgh",
      "text": "Stage 21.4 ft at 2026-03-04 14:15 UTC, rising 1.2 ft/h.\nMinor flooding starts at 22 ft, about 0.5 h away at this rate.\nForecast crest 23.4 ft (minor flooding) at 2026-03-05 00:00 UTC.\nAutomated notice from provisional gauge data. Follow official National Weather Service warnings."
    },
    {
      "gaugeId": "CLLP1",
      "name": "Youghiogheny River at Connellsville",
      "kind": "new",
      "route": "severe",
      "level": 3,
      "previousLevel": 0,
      "basis": "observed",
      "contact": "site-b@example.com",
      "email": true,
      "pageKey": "flood-CLLP1-2026-03-04T14:20Z-3",
      "title": "Moderate flooding reached at Youghiogheny River at Connellsville",
      "text": "Stage 16.4 ft at 2026-03-04 14:15 UTC, rising 0.8 ft/h.\nMajor flooding starts at 18 ft, about 2 h away at this rate.\nAutomated notice from provisional gauge data. Follow official National Weather Service warnings."
    },
    {
      "gaugeId": "CARP1",
      "name": "Chartiers Creek at Carnegie",
      "kind": "clear",
      "route": "clear",
      "level": 0,
      "previousLevel": 2,
      "basis": "none",
      "contact": "site-e@example.com",
      "email": true,
      "pageKey": null,
      "title": "Back below action stage at Chartiers Creek at Carnegie",
      "text": "Stage 12.1 ft at 2026-03-04 14:15 UTC, falling 0.4 ft/h.\nThe highest stage seen was 20.4 ft.\nAutomated notice from provisional gauge data. Follow official National Weather Service warnings."
    },
    {
      "gaugeId": "FREP1",
      "name": "Allegheny River at Freeport",
      "kind": "new",
      "route": "watch",
... 171 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with a Gauges tab: nwsId, usgsId, name, contactEmail, riseFtPerHour, actionFt, minorFt, moderateFt, majorFt. Find both IDs on the gauge page at water.noaa.gov. Leave stages blank to use the official ones.
2. Create the state table: CREATE TABLE flood_state (gauge_id text PRIMARY KEY, level int NOT NULL, opened_at timestamptz, notified_at timestamptz, peak_ft numeric, page_key text, escalated_at timestamptz, faults text, faults_at timestamptz, stages jsonb).
3. Create the log table: CREATE TABLE flood_log (decided_at timestamptz, gauge_id text, level int, basis text, action text, stage_ft numeric, rate_ft_per_hour numeric, crest_ft numeric, faults text, PRIMARY KEY (decided_at, gauge_id)).
4. Request a free USGS API key and store it as a header credential named X-Api-Key. Connect Google Sheets, Postgres, PagerDuty, Slack, Gmail and Jira. For the code versions, PAGERDUTY_AUTH holds the whole header value, Token token=...
5. Create a check at healthchecks.io or a similar watchdog with a 15 minute period and a 30 minute grace time, and put its address in Settings.
6. Replay a past flood for each gauge, set riseFtPerHour from it, and agree with each contact what every level means on their site.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 15 minutes | scheduleTrigger | no |
| Settings | set | no |
| Read gauge list | googleSheets | yes |
| Plan requests | code | no |
| Read gauge state | postgres | yes |
| Fetch USGS stages | httpRequest | yes |
| Fetch open pages | httpRequest | yes |
| One item per gauge | splitOut | no |
| Fetch flood stages | httpRequest | yes |
| Fetch river forecast | httpRequest | yes |
| Wait for all sources | merge | no |
| Build input | code | no |
| Assess every gauge | code (logic.js) | no |
| One item per change | splitOut | no |
| Route by severity | switch | no |
| Page duty officer | pagerDuty | yes |
| Post flood alert | slack | yes |
| Post watch note | slack | yes |
| Post all clear | slack | yes |
| Tell site contact? | if | no |
| Email site contact | gmail | yes |
| One item per gauge fault | splitOut | no |
| Blind or jumping in a flood? | if | no |
| Page about gauge | pagerDuty | yes |
| Post gauge problem | slack | yes |
| Needs a technician? | if | no |
| Open repair ticket | jira | yes |
| One item per unanswered page | splitOut | no |
| Email the deputy | gmail | yes |
| Post escalation | slack | yes |
| Save gauge state | postgres | yes |
| Log decisions | postgres | yes |
| Ping the watchdog | httpRequest | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `PAGERDUTY_AUTH`, `SLACK_BOT_TOKEN`, `USGS_API_KEY` in the environment.
Optional settings: `DEFAULT_RISE_LIMIT`, `DEPUTY_EMAIL`, `HEARTBEAT_URL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LIMITS`, `PAGERDUTY_FROM`, `PAGERDUTY_SERVICE`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/water-gis-climate/flood-gauge-early-warning/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin flood-gauge-early-warning -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/flood-gauge-early-warning` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Start every 15 minutes | Scheduler and Google Sheets | Schedule by Zapier and Google Sheets |
| Collect stage and forecast | HTTP | Webhooks by Zapier |
| Recall the last run | PostgreSQL and HTTP | PostgreSQL and PagerDuty |
| Clean the readings | HTTP to serve.py | Webhooks to serve.py |
| Set the flood level | HTTP to serve.py | Webhooks to serve.py |
| Tell people by severity | Router, Slack, Gmail and PagerDuty | Paths, Slack, Gmail and PagerDuty |
| Look after failing gauges | Jira, Slack and PagerDuty | Jira, Slack and PagerDuty |
| Chase unanswered pages | Gmail and Slack | Gmail and Slack |
| Record and report alive | PostgreSQL and HTTP | PostgreSQL and Webhooks by Zapier |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The gauge stops during a flood | The last level is kept, the duty officer is paged and a ticket is opened. The fault is repeated once a day |
| The National Weather Service API does not answer | Saved flood stages and the USGS reading keep the warning running without a forecast. In n8n this covers error answers; a connection that cannot be opened fails the run |
| USGS, Postgres, PagerDuty or a message fails, or n8n is down | The run stops before the watchdog ping. The watchdog alarms from outside after the grace time you set |
| A message is sent but the state is not saved | The next run sends it again. A repeated flood alert is better than a lost one |
| A real flash flood rises more than 2 ft in 15 minutes | The first jump pages the duty officer if it would mean flooding. The next reading confirms the level |
| Many gauges change at once | Each site gets its own message. PagerDuty and Slack rate limits apply above roughly one message per second |

**Running it twice.** Postgres holds one state row per gauge, so an unchanged level sends nothing. The log has one row per gauge and minute. Each rise gets its own page key, because PagerDuty refuses a second open incident with the same key and a refusal would hold back the flood alert.

**Security and privacy.** Uses public river data. Site contacts are the only personal data and stay in your sheet and mailbox. Give the database user access to the two flood tables only.

**Limits.** This is a supplement to official warnings, not a replacement. USGS stage is provisional and can arrive late, since stations send readings in batches. Gauges upstream or downstream of a site need local stages for that site. The rate limit has no universal value; take it from past floods at each gauge. As written it covers gauges in the United States that report in feet. Times are in UTC.

## Measure it

- Time from the first message to the crest
- Alerts per flood event
- Pages acknowledged within 15 minutes
- Hours without data per gauge

## Sources

- [USGS Water Data API: continuous values](https://api.waterdata.usgs.gov/ogcapi/v1/collections/continuous?f=json). Current source for 15-minute stage, called live while this was written.
- [USGS: WaterServices will be decommissioned](https://waterdata.usgs.gov/blog/api-waterservices-decom). The older waterservices.usgs.gov API that most examples use ends in the first quarter of 2027, so this automation uses its replacement.
- [USGS provisional data statement](https://waterdata.usgs.gov/provisional-data-statement/). Real-time stage can be wrong and may be revised.
- [National Water Prediction Service API](https://api.water.noaa.gov/nwps/v1/docs/). Flood stages, observed stage and forecasts per gauge. -999 and -9999 mean no value.
- [National Weather Service hydrology definitions](https://weather.gov/lot/hydrology_definitions). Meaning of action, minor, moderate and major flood stage.
- [Texas Water Development Board: Flood Early Warning Systems guidance](https://www.twdb.texas.gov/publications/reports/contracted_reports/doc/2101792481.pdf). How communities build these systems today, and why blocked or silted gauges mislead them.
- [Healthchecks.io HTTP API](https://healthchecks.io/docs/http_api/). The watchdog ping.
