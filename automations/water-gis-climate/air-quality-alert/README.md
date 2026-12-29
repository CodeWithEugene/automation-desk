# Air quality alerts per site, with persistence and a model cross-check

Every hour it computes a PM2.5 NowCast for each school, clinic or work site from a nearby monitor or the CAMS model, warns when it matters for that site, stands down only after calm persists, and asks before texting families or crews.

![Flow of Air quality alerts per site, with persistence and a model cross-check: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** air-quality, pm25, openaq, open-meteo, alerts, health

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/air-quality-alert/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin air-quality-alert` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A raw threshold on the latest reading fires on one smoky minute and clears on the next. Monitors go silent or stick on one number, and a city-wide index says nothing about which of your sites should keep children indoors.

**Who it helps:** Schools and childcare, Clinics and care homes, Outdoor work supervisors, Facilities teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone checks a public map when the sky looks bad | Each site is checked every hour against its own action level |
| Alerts flap with every reading | A NowCast over 12 hours, one message per worsening, and three calm checks before all clear |
| A broken sensor reads as clean or dirty air | Stuck and impossible values are dropped and the model is used, and the message says so |
| Warnings arrive after the activity has started | A forecast heads-up gives hours of notice |

## How it works

**Trigger.** Hourly at 20 past.

1. **Read sites and memory** (fetch). Site list with sensor ids, and what each site was last told.
2. **Measure** (fetch). Hourly averages from OpenAQ and modelled PM2.5 with a six-hour forecast from Open-Meteo.
3. **Judge each site** (logic). Cleans the readings, computes NowCast and applies the persistence rules.
4. **Tell the site** (action). Posts advice to the site channel and emails the manager for severe levels.
5. **Approve texts** (human). A duty manager approves mass texts.
6. **Save state** (store). Appends one row per site.

### Decision rules

- NowCast follows the US EPA method: 12 hours, weight min/max but at least 0.5, truncated to 0.1, and needs 2 of the last 3 hours.
- Categories use the 2024 PM2.5 breakpoints: 9.0, 35.4, 55.4, 125.4 and 225.4.
- Sensitive sites act from Unhealthy for sensitive groups; others from Unhealthy.
- Readings below 0 or above 1,000 are dropped. Six identical hours mark the sensor stuck.
- Without a usable monitor the model is used and the message says so. With neither, the problem is reported once.
- A model two or more categories away from the monitor is mentioned in the message.
- A message is sent when the category rises, and a reminder after 6 hours at an action level.
- All clear needs 3 checks in a row below the action level.
- A heads-up is sent when the forecast reaches the action level within 6 hours, at most every 12 hours.
- Very unhealthy or worse emails the manager and drafts a text, which waits for approval.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `sites` | array of {id, name, sensitive, channel, email, phone, monitor, model, forecast, previous} | Sites and State tabs, OpenAQ, Open-Meteo | yes | monitor and model hold 12 hourly values, newest first |
| `settings` | object | Settings | yes |  |
| `now` | text | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `results` | array of {siteId, value, level, source} | Run record |  |
| `messages` | array | Slack and Gmail | Advice, severe, all clear or no data |
| `sms` | array | Twilio after approval |  |
| `states` | array | State tab |  |

### Example

Recorded run: severe at a school, all clear at a depot, forecast warning for a clinic with no sensor.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T09:20:00.000Z",
  "settings": {
    "reminderHours": 6,
    "clearHours": 3,
    "headsUpHours": 12,
    "stuckHours": 6
  },
  "sites": [
    {
      "id": "school",
      "name": "Hill School",
      "sensitive": true,
      "channel": "#hill-school",
      "email": "head@example.com",
      "phone": "+15550100001",
      "monitor": [
        150,
        140,
        148,
        152,
        146,
        144,
        150,
        149,
        null,
        null,
        null,
        null
      ],
      "model": [
        80,
        80,
        80,
        80,
        80,
        80,
        80,
        80,
        80,
        80,
        80,
        80
      ],
      "forecast": [
        80,
        80,
        80,
        80,
        80,
        80
      ],
      "previous": null
    },
    {
      "id": "depot",
      "name": "East Depot",
      "sensitive": false,
      "channel": "#east-depot",
      "email": "depot@example.com",
      "phone": "",
      "monitor": [
        12,
        13,
        11,
        14,
        null,
        null,
        null,
        null,
... 82 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "results": [
    {
      "siteId": "school",
      "value": 147.2,
      "level": 4,
      "source": "monitor"
    },
    {
      "siteId": "depot",
      "value": 12.3,
      "level": 1,
      "source": "monitor"
    },
    {
      "siteId": "clinic",
      "value": 20,
      "level": 1,
      "source": "model"
    }
  ],
  "messages": [
    {
      "route": 0,
      "kind": "headsup",
      "siteId": "clinic",
      "site": "River Clinic",
      "channel": "#river-clinic",
      "email": "clinic@example.com",
      "text": "River Clinic: now Moderate. The model expects Unhealthy for sensitive groups in about 1 hour(s). Plan an indoor option."
    },
    {
      "route": 1,
      "kind": "alert",
      "siteId": "school",
      "site": "Hill School",
      "channel": "#hill-school",
      "email": "head@example.com",
      "text": "Hill School: PM2.5 NowCast 147.2 µg/m³, AQI 223, Very unhealthy. Cancel outdoor activity. Close windows and run filtration."
    },
    {
      "route": 2,
      "kind": "clear",
      "siteId": "depot",
      "site": "East Depot",
      "channel": "#east-depot",
      "email": "depot@example.com",
      "text": "East Depot: air has stayed below the action level for 3 checks. PM2.5 NowCast 12.3 µg/m³, AQI 57, Moderate. Normal activity can resume."
    }
  ],
... 36 more lines in cases.json
```

</details>

## Set it up

1. Create tabs Sites (siteId, name, latitude, longitude, sensorId, sensitive, channel, email, phone) and State (siteId, alerted, below, sentAt, headsUpAt, dataDown, updatedAt).
2. Find a PM2.5 sensor id near each site on OpenAQ, and set an OpenAQ API key as a header credential named X-API-Key.
3. Connect Google Sheets, Slack, Gmail and Twilio.
4. Credit CAMS and Open-Meteo where you show model figures.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every hour | scheduleTrigger | no |
| Settings | set | no |
| Read sites | googleSheets | yes |
| Plan run | code | no |
| Read site state | googleSheets | yes |
| Fetch model forecast | httpRequest | yes |
| List sites | code | no |
| One item per site | splitOut | no |
| Read monitor | httpRequest | yes |
| Build input | code | no |
| Judge the air | code (logic.js) | no |
| Anything to tell? | if | no |
| One item per message | splitOut | no |
| Route message | switch | no |
| Post advice | slack | yes |
| Post severe warning | slack | yes |
| Email site manager | gmail | yes |
| Post all clear | slack | yes |
| Report missing data | slack | yes |
| Texts to approve? | if | no |
| Ask duty manager | slack | yes |
| Texts approved? | if | no |
| List texts | code | no |
| One item per text | splitOut | no |
| Send text | twilio | yes |
| Note texts not sent | slack | yes |
| One row per site | splitOut | no |
| Save site state | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `OPENAQ_API_KEY`, `SLACK_BOT_TOKEN`, `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` in the environment.
Optional settings: `CLEAR_HOURS`, `HEADS_UP_HOURS`, `OPS_CHANNEL`, `REMINDER_HOURS`, `SHEET_ID`, `SMS_FROM`, `STUCK_HOURS`.

```bash
python3 automations/water-gis-climate/air-quality-alert/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin air-quality-alert -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/air-quality-alert` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read sites and memory | Google Sheets | Google Sheets |
| Measure | HTTP | Webhooks by Zapier |
| Judge each site | HTTP to serve.py | Webhooks to serve.py |
| Tell the site | Slack, Gmail | Slack, Gmail |
| Approve texts | Slack | Slack |
| Save state | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| OpenAQ is down or the site has no sensor | The model is used and labelled |
| Both sources are missing | The ops channel is told once, and the old alert state is kept |
| The duty manager does not answer | No texts are sent. Channel and email warnings have already gone |
| The model call fails | The run stops and the next hour tries again |

**Running it twice.** The last state row per site decides what is sent, so a rerun in the same hour sends nothing new.

**Security and privacy.** Phone numbers stay in your sheet and Twilio. Only coordinates and sensor ids go to the data services. Get consent before texting people.

**Limits.** PM2.5 only. A distant monitor may not reflect a site. The global model grid is about 45 km, so it misses local smoke. NowCast and categories are US ones; use your own authority's where they differ. Guidance, not medical advice. The command-line versions send the texts only when rerun with --approve.

## Measure it

- Hours of notice before a site crosses its level
- Alerts per site per week
- Share of hours on model estimate

## Sources

- [AirNow forum: NowCast for PM2.5](https://forum.airnowtech.org/t/the-nowcast-for-pm2-5-and-pm10/172). The calculation steps.
- [US EPA AQI update fact sheet](https://www.epa.gov/system/files/documents/2024-02/pm-naaqs-air-quality-index-fact-sheet.pdf). 2024 PM2.5 breakpoints.
- [OpenAQ hourly measurements](https://docs.openaq.org/api/operations/sensor_hourly_measurements_get_v3_sensors__sensors_id__hours_get). Endpoint, parameters and key header.
- [Open-Meteo Air Quality API](https://open-meteo.com/en/docs/air-quality-api). Model PM2.5, resolution and attribution.
