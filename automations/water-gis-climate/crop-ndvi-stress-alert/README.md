# Crop stress alerts from each field's own NDVI history

Compares every field's satellite greenness with the same field and crop at the same age in earlier seasons, sends a scout when two clear images in a row are low, and follows up until somebody has looked.

![Flow of Crop stress alerts from each field's own NDVI history: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** agriculture, remote-sensing, ndvi, sentinel-2, field-scouting

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/crop-ndvi-stress-alert/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin crop-ndvi-stress-alert` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

NDVI maps are easy to get and hard to act on. A value of 0.45 is normal for young maize and alarming for maize at flowering, so a fixed alarm level fires on every young or ripening field. Haze in one image looks like stress. A harvested field looks like a disaster. After a few wasted trips scouts stop reading the alerts, and nobody notices that a real one was never visited.

**Who it helps:** Farm managers and agronomists, Outgrower and cooperative field teams, Crop insurers and lenders with field portfolios.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone opens a map for each field and guesses what is normal | Each field is compared with its own earlier seasons of the same crop, at the same number of days after sowing |
| One hazy image starts an alarm | Cloudy pixels are masked, images under 70% clear are dropped, and two low images in a row are needed |
| A dry month sends a scout to forty fields | When half the fields of a crop are low at once, two are sampled and the agronomist gets one email |
| An alert is sent and forgotten | No visit within 4 days goes to the farm manager, and a scout's "no problem" silences that field for 21 days |

## How it works

**Trigger.** Monday and Thursday at 05:00. Sentinel-2 passes every few days, so more frequent runs add little.

1. **Monday and Thursday** (trigger). Reads fields, earlier seasons, the alert log and the scouts' visit reports.
2. **Plan image windows** (logic). Leaves out fields outside their judging period and lines up each earlier season of the same crop by days after sowing.
3. **Measure greenness** (fetch). Asks the Sentinel Hub Statistical API for daily NDVI and the clear share inside the field outline, for this season and up to five earlier ones.
4. **Fetch rain and water demand** (fetch). Gets 21 days of rainfall and reference evapotranspiration for a first hint at the cause.
5. **Judge every field** (decision). Scores the last two clear images and combines them with open alerts and scout answers.
6. **Look for a shared cause** (decision). Groups low fields by crop, keeps two sample visits and turns the rest into one email.
7. **Send the scout** (human). A text message with the figures, what to check first and a link to the visit form. The scout's answer changes the next run.
8. **Follow up** (action). Tells the agronomist when a field gets worse, the manager when no visit was reported, and the team when a field recovers.
9. **Log events** (store). Adds one row for each event of a field.

### Decision rules

- A field is judged only between the ages set for it, for example day 30 to 110. Before that soil dominates the image, and after that ripening lowers NDVI.
- The baseline is the mean over earlier seasons of the same crop in the same field, from images within 8 days of the same age. At least two seasons are needed.
- z is the difference from the baseline divided by the spread between seasons. The spread counts as at least 0.04, because two to five seasons give an unreliable spread.
- Stress needs z of -1.5 or lower and a drop of at least 0.08. Severe needs z of -2.5 or lower and a drop of at least 0.15. These are starting values to tune against scout reports, not published limits.
- Two clear images in a row must be low before anybody is sent. One low image is only watched.
- A fall of 0.3 or more to 0.25 or lower between two images looks like harvest. The scout is asked, and no stress alert is sent.
- A "no problem" answer silences the field for 21 days, unless the drop grows by 0.05 or more.
- If at least four fields of a crop are judged, half of them are low and three are new, two are visited and the others are grouped.
- Rain below 30% of water demand is called dry and above 200% very wet. This is a hint on where to look, not a diagnosis.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `fields` | array of {id, name, crop, sownOn, day, scoutPhone, failed, current, seasons, weather, events, visits} | Google Sheet, Copernicus Data Space and Open-Meteo | yes | Images are {date, day, ndvi, clearPct}, with day counted from sowing |
| `skipped` | array of {name, reason} | Fields and Seasons tabs | yes | Too young, ripening, too little history or an invalid outline |
| `settings` | object | Settings | yes | Limits for cloud, z-score, drop, reply time and silence |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `actions` | array of {action, fieldId, name, phone, text, sms} | SMS, Slack and email | action is visit, worse, escalate, recovered or cleared |
| `shared` | array of {crop, subject, text} | Agronomist |  |
| `rows` | array | Alerts tab | The event log that the next run reads |
| `summary` | text | Slack | Counts by status and every field that was not judged |
| `fields` | array of {id, status, level, usual, drop, z} | Test and audit |  |

### Example

recorded run: a dry field to visit, one visit overdue, two fields not judged.

<details><summary>Input</summary>

```json
{
  "now": "2026-10-19T05:00:00.000Z",
  "fields": [
    {
      "id": "north",
      "name": "North block",
      "crop": "maize",
      "sownOn": "2026-08-10",
      "day": 70,
      "scoutPhone": "+15005550011",
      "failed": false,
      "current": [
        {
          "date": "2026-10-11",
          "day": 62,
          "ndvi": 0.45,
          "clearPct": 100
        },
        {
          "date": "2026-10-13",
          "day": 64,
          "ndvi": 0.2,
          "clearPct": 20
        },
        {
          "date": "2026-10-16",
          "day": 67,
          "ndvi": 0.41,
          "clearPct": 95
        }
      ],
      "seasons": [
        {
          "sownOn": "2023-08-14",
          "images": [
            {
              "date": "2023-10-17",
              "day": 64,
              "ndvi": 0.6,
              "clearPct": 100
            }
          ]
        },
        {
          "sownOn": "2024-08-09",
          "images": [
            {
              "date": "2024-10-14",
              "day": 66,
              "ndvi": 0.64,
              "clearPct": 100
            }
          ]
        },
        {
          "sownOn": "2025-08-12",
          "images": [
            {
              "date": "2025-10-13",
              "day": 62,
              "ndvi": 0.59,
              "clearPct": 100
            },
            {
              "date": "2025-10-21",
              "day": 70,
              "ndvi": 0.65,
              "clearPct": 100
            }
          ]
... 98 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "fields": [
    {
      "id": "north",
      "status": "visit",
      "level": "severe",
      "usual": 0.62,
      "drop": 0.21,
      "z": -5.25
    },
    {
      "id": "hill",
      "status": "escalate",
      "level": "severe",
      "usual": 0.62,
      "drop": 0.15,
      "z": -3.75
    }
  ],
  "actions": [
    {
      "action": "visit",
      "fieldId": "north",
      "name": "North block",
      "phone": "+15005550011",
      "text": "North block (maize) needs a visit. NDVI 0.41 on day 67, usually 0.62 (severe). Dry: 12 mm of rain against 105 mm of water demand in 21 days. Check soil moisture and irrigation first.",
      "sms": "Please visit North block. NDVI 0.41 on day 67, usually 0.62. Dry: 12 mm of rain against 105 mm of water demand in 21 days. Check soil moisture and irrigation first. Report: https://forms.example.com/field-visit"
    },
    {
      "action": "escalate",
      "fieldId": "hill",
      "name": "Hill block",
      "phone": "+15005550012",
      "text": "Nobody has reported a visit to Hill block (maize), which was asked for more than 4 days ago. NDVI 0.47 on day 73, usually 0.62 (severe). Scout: +15005550012. Weather does not explain it: 84 mm of rain against 105 mm of water demand in 21 days. Check pests, disease and nutrients first.",
      "sms": ""
    }
  ],
  "shared": [],
  "rows": [
    {
      "fieldId": "north",
      "sownOn": "2026-08-10",
      "event": "visit",
      "level": "severe",
      "ndvi": 0.41,
      "usual": 0.62,
      "drop": 0.21,
      "z": -5.25
    },
    {
... 12 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet. Fields: id, name, crop, latitude, longitude, polygon (GeoJSON), sownOn, harvestedOn, judgeFromDay, judgeToDay, scoutPhone. Seasons: fieldId, crop, sownOn. Alerts: loggedAt, fieldId, sownOn, event, level, ndvi, usual, drop, z. Visits: visitedOn, fieldId, outcome, cause.
2. Format all dates as plain text such as 2026-08-10. Fill Visits from a form with the outcomes "confirmed" and "no problem".
3. Register an OAuth client in the Copernicus Data Space dashboard. In n8n use an OAuth2 credential with the client credentials grant. The Python and Rust versions read a token from CDSE_ACCESS_TOKEN.
4. Connect Google Sheets, Slack, Gmail and Twilio, and fill in Settings.
5. Run it for a month beside your normal scouting rounds, compare it with the Visits tab and adjust the limits.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Monday and Thursday | scheduleTrigger | no |
| Settings | set | no |
| Read fields | googleSheets | yes |
| Read earlier seasons | googleSheets | yes |
| Read alert log | googleSheets | yes |
| Read scout visits | googleSheets | yes |
| Plan image windows | code | no |
| Fields to judge? | if | no |
| One item per window | splitOut | no |
| Measure greenness | httpRequest | yes |
| Fetch rain and water demand | httpRequest | yes |
| Wait for images and weather | merge | no |
| Build input | code | no |
| Judge fields | code (logic.js) | no |
| One item per action | splitOut | no |
| Route by action | switch | no |
| Text the scout | twilio | yes |
| Post new visit | slack | yes |
| Text the scout again | twilio | yes |
| Email agronomist | gmail | yes |
| Email farm manager | gmail | yes |
| Post recovery | slack | yes |
| Ask if it was harvested | twilio | yes |
| One item per affected crop | splitOut | no |
| Email shared cause | gmail | yes |
| Post summary | slack | yes |
| Wait for messages | merge | no |
| Rows to log | code | no |
| Append alert log | googleSheets | yes |

</details>

### Python and Rust

Set `CDSE_ACCESS_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` in the environment.
Optional settings: `AGRONOMIST_EMAIL`, `ANSWER_DAYS`, `MANAGER_EMAIL`, `MIN_CLEAR_PCT`, `MIN_SEASONS`, `MUTE_DAYS`, `SD_FLOOR`, `SEVERE_DROP`, `SEVERE_Z`, `SHEET_ID`, `SLACK_CHANNEL`, `SMS_FROM`, `STRESS_DROP`, `STRESS_Z`, `VISIT_FORM_URL`.

```bash
python3 automations/water-gis-climate/crop-ndvi-stress-alert/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin crop-ndvi-stress-alert -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/crop-ndvi-stress-alert` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Monday and Thursday | Scheduler and Google Sheets | Schedule by Zapier and Google Sheets |
| Plan image windows | HTTP to serve.py | Webhooks to serve.py |
| Measure greenness | HTTP | Webhooks by Zapier |
| Fetch rain and water demand | HTTP | Webhooks by Zapier |
| Judge every field | HTTP to serve.py | Webhooks to serve.py |
| Look for a shared cause | Router | Paths |
| Send the scout | Twilio | Twilio |
| Follow up | Gmail and Slack | Gmail and Slack |
| Log events | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The image service fails for one field | That field is listed as not judged, and the others go on |
| Clouds for weeks | The field is listed with "no clear image in 25 days". Send a scout on a fixed round during the rains |
| Crop rotation leaves no earlier season of the same crop | The field is listed as not judged. It is never compared with another crop |
| The earlier seasons were bad as well | The baseline is low and stress is missed. Remove a failed season from the Seasons tab |
| A scout never fills in the form | The manager gets one email after 4 days. The alert stays open until the field recovers |

**Running it twice.** Alerts are events in a log, and an open alert is not repeated. The log is written after the messages, so a run that fails between the two sends its messages again on the next run.

**Security and privacy.** Field outlines go to the Copernicus Data Space, and coordinates go to Open-Meteo. The sheet holds scouts' phone numbers, so share it only with the team. Use a scoped OAuth client for the satellite service.

**Limits.** NDVI shows that a crop is less green, not why. It reacts late in dense canopies, and fields under about one hectare have too few clean 10 m pixels. Irrigated fields can be healthy when the rain hint says dry. The satellite request follows the published examples, but was not run against a live account.

## Measure it

- Share of visits that confirm a problem
- Days from the first low image to a visit
- Fields without a clear image for 25 days
- Alerts escalated for lack of a visit

## Sources

- [Copernicus Data Space: Statistical API examples](https://documentation.dataspace.copernicus.eu/APIs/SentinelHub/Statistical/Examples.html). Endpoint, request body, NDVI evalscript with a mask, and response shape.
- [Sentinel Hub: Statistical API](https://docs.sentinel-hub.com/api/latest/api/statistical/). Pixels outside the outline count as no data. That is why the clear share is measured as its own output.
- [Alabama Extension: vegetation indices in precision agriculture](https://www.aces.edu/blog/topics/crop-production/understanding-vegetation-indices-used-in-precision-agriculture/). Low NDVI is normal early and after harvest, dense canopies hide early stress, and results need checking on the ground.
- [Open-Meteo forecast API](https://api.open-meteo.com/v1/forecast?latitude=-0.75&longitude=36.4&daily=precipitation_sum,et0_fao_evapotranspiration&past_days=21&forecast_days=0&timezone=UTC). Rainfall and reference evapotranspiration for past days. Checked with a live request.
