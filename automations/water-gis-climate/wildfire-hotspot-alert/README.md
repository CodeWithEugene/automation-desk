# Wildfire alerts for sites from NASA satellites

Every 30 minutes, reads fire detections from four satellite feeds, works out how far each fire is from your sites and whether the wind drives it there, and pages, emails or posts only when the threat changes.

![Flow of Wildfire alerts for sites from NASA satellites: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** wildfire, nasa-firms, satellite, geospatial, incident

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/wildfire-hotspot-alert/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin wildfire-hotspot-alert` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

NASA publishes satellite fire detections free of charge within hours. Most people watch the map by hand or set a plain distance alarm. A distance alarm goes off every day for a kiln, says nothing about wind, repeats itself for the same fire, and falls silent when the feed breaks, which looks just like a day without fire.

**Who it helps:** Forest and farm managers, Power line and pipeline operators, Lodges and conservancies, Local fire associations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody opens the fire map several times a day | Each site is checked every 30 minutes and people hear only about changes |
| Every hot pixel within the radius raises the same alarm | Nearby pixels become one fire, graded by distance, wind and confirmation by a second satellite |
| Flares and kilns cause daily false alarms | Known heat sources count only when they burn far stronger than usual |
| A broken feed looks like a quiet day | The watch pages the duty officer when no satellite file has recent data |

## How it works

**Trigger.** Every 30 minutes.

1. **Load the sites** (trigger). Reads the site list and sets aside rows without a usable position.
2. **Fetch fires** (fetch). Downloads the last 24 hours from Suomi NPP, NOAA-20, NOAA-21 and MODIS. A missing file does not stop the run.
3. **Fetch wind and history** (fetch). Reads hourly wind for every site, the known heat sources and the open incidents.
4. **Group detections** (logic). Removes known heat sources and joins detections within 1.5 km into fires.
5. **Grade the threat** (decision). Combines distance, estimated arrival and confirmation into critical, warning or watch.
6. **Compare with open incidents** (decision). Reports a new fire, a growing threat, a second fire or the end, and nothing else.
7. **Tell people** (action). Critical pages on-call and texts the site, warning sends an email, and everything goes to Slack.
8. **Remember** (store). Adds one log row for each alert once the alerts are sent.

### Decision rules

- Detections within 1.5 km of each other are one fire. A fire with only low-confidence detections is ignored, because sun glint often causes them. MODIS confidence below 30 is low, and 80 or more is high.
- A detection inside a known heat source is ignored unless its power exceeds that source's usual maximum.
- A fire is confirmed by two satellites, one high-confidence detection, or three detections.
- Arrival is estimated hour by hour: the front moves at 10% of the wind speed, counted only as far as the wind blows towards the site, starting at the hour of detection.
- Critical: within 1 km of the site's edge, or confirmed and arriving within 3 hours. Warning: within the site's own alert distance, or arriving within 12 hours. Watch: within 20 km.
- A fire that no pass has seen for 14 hours raises no new alert, but keeps its incident open.
- An open incident is reported again when the level rises, the distance falls below half, or a fire of the same level appears more than 10 km from the first.
- An incident ends when no detection remains in the 24-hour files and at least two satellites have recent data. A file counts as silent when its newest detection in the region is over 18 hours old.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `sites` | array of {id, name, latitude, longitude, radiusKm, alertKm, email, phone} | Google Sheets | yes | radiusKm is the size of the site itself |
| `detections` | array of {satellite, latitude, longitude, at, confidence, frpMw} | NASA FIRMS 24-hour files | yes | Only those near a site |
| `feeds` | array of {name, newestAt} | NASA FIRMS | yes | newestAt is empty when a file cannot be read |
| `wind` | hourly speed and direction for each site | Open-Meteo | no | Without it, only distance counts |
| `heatSources` | array of {name, latitude, longitude, radiusKm, maxFrpMw} | Google Sheets | no | maxFrpMw is the strongest normal reading |
| `open` | array of {siteId, level, distanceKm, latitude, longitude} | Google Sheets | yes | Open incidents from the log |
| `rejected` | array of text | Google Sheets | yes | Site rows that cannot be used |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `events` | array of {siteId, action, level, route, title, text} | Slack, PagerDuty, SMS and email |  |
| `rows` | array of {siteId, at, action, level, distanceKm, latitude, longitude} | Google Sheets |  |
| `assessed` | array of {siteId, level, distanceKm, arrivalHours, sure} | Run history |  |
| `silent` | array of feed names | Alert text |  |

### Example

recorded run: a fire that the wind drives to an estate, a distant fire, a kiln and an old incident.

<details><summary>Input</summary>

```json
{
  "now": "2026-10-20T10:00:00.000Z",
  "sites": [
    {
      "id": "pine",
      "name": "Pine Ridge Estate",
      "latitude": -25,
      "longitude": 28,
      "radiusKm": 2,
      "alertKm": 5,
      "email": "ranger@example.com",
      "phone": "+15005550031"
    },
    {
      "id": "sub-4",
      "name": "Substation 4",
      "latitude": -26,
      "longitude": 29,
      "radiusKm": 0.5,
      "alertKm": 3,
      "email": "duty@example.com",
      "phone": "+15005550021"
    },
    {
      "id": "lodge",
      "name": "Old Mill Lodge",
      "latitude": -24,
      "longitude": 30,
      "radiusKm": 1,
      "alertKm": 5,
      "email": "lodge@example.com",
      "phone": "+15005550032"
    }
  ],
  "rejected": [
    "north-camp: latitude or longitude is not valid"
  ],
  "feeds": [
    {
      "name": "Suomi NPP",
      "newestAt": null
    },
    {
      "name": "NOAA-20",
      "newestAt": "2026-10-20T08:18:00Z"
    },
    {
      "name": "NOAA-21",
      "newestAt": "2026-10-20T08:40:00Z"
    },
    {
      "name": "MODIS",
      "newestAt": "2026-10-20T07:25:00Z"
    }
  ],
  "detections": [
    {
      "satellite": "NOAA-20",
      "latitude": -24.91,
      "longitude": 28,
      "at": "2026-10-20T08:12:00Z",
      "confidence": "nominal",
      "frpMw": 18.4
    },
    {
      "satellite": "NOAA-20",
      "latitude": -24.05,
      "longitude": 30,
      "at": "2026-10-20T08:12:00Z",
      "confidence": "low",
... 624 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "events": [
    {
      "siteId": "_feeds",
      "action": "over",
      "level": "critical",
      "route": "over",
      "icon": ":white_check_mark:",
      "title": "Satellite data is back",
      "text": "The fire watch is complete again.",
      "email": "duty@example.com",
      "phone": "+15005550021"
    },
    {
      "siteId": "_sites",
      "action": "new",
      "level": "warning",
      "route": "email",
      "icon": ":fire:",
      "title": "Some sites are not watched for fire",
      "text": "Correct these rows in the Sites tab: north-camp: latitude or longitude is not valid.",
      "email": "duty@example.com",
      "phone": "+15005550021"
    },
    {
      "siteId": "pine",
      "action": "new",
      "level": "critical",
      "route": "page",
      "icon": ":rotating_light:",
      "title": "Fire 8 km north of Pine Ridge Estate",
      "text": "2 detection(s) by NOAA-20, NOAA-21, last at 2026-10-20 08:40 UTC, up to 41.5 MW. With this wind it may arrive in about 1 hours. No recent data from Suomi NPP. Map: https://firms.modaps.eosdis.nasa.gov/map/#d:24hrs;@28,-24.91,12.0z",
      "email": "ranger@example.com",
      "phone": "+15005550031"
    },
    {
      "siteId": "sub-4",
      "action": "new",
      "level": "watch",
      "route": "post",
      "icon": ":eyes:",
      "title": "Fire 11.5 km east of Substation 4",
      "text": "1 detection(s) by NOAA-21, last at 2026-10-20 08:40 UTC, up to 7.3 MW. Not confirmed by a second satellite. The wind is not expected to bring it there within 12 hours. No recent data from Suomi NPP. Map: https://firms.modaps.eosdis.nasa.gov/map/#d:24hrs;@29.12,-26,12.0z",
      "email": "duty@example.com",
      "phone": "+15005550021"
    },
    {
      "siteId": "lodge",
      "action": "over",
      "level": "warning",
... 82 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with the tabs Sites (id, name, latitude, longitude, radiusKm, alertKm, email, phone), HeatSources (name, latitude, longitude, radiusKm, maxFrpMw) and Incidents (siteId, at, action, level, distanceKm, latitude, longitude).
2. Set region to the FIRMS file region, for example Southern_Africa or Northern_and_Central_Africa. Open one file address in a browser to check it.
3. Choose alertKm from the time your crew needs. In grassland use a much larger distance.
4. Look at a month of detections around each site, and enter flares, kilns and smelters as heat sources with their usual maximum power.
5. Connect Google Sheets, Slack, PagerDuty (Events API v2 routing key as a custom credential that adds routing_key to the body), Twilio and Gmail.
6. Test with a site placed on a fire that the FIRMS map shows today.
7. Open one map link from a test alert and check that it shows the last 24 hours at the right place. NASA does not document the link format.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 30 minutes | scheduleTrigger | no |
| Settings | set | no |
| Read sites | googleSheets | yes |
| Check sites | code | no |
| Any valid site? | if | no |
| Report empty site table | slack | yes |
| Fetch Suomi NPP fires | httpRequest | yes |
| Fetch NOAA-20 fires | httpRequest | yes |
| Fetch NOAA-21 fires | httpRequest | yes |
| Fetch MODIS fires | httpRequest | yes |
| Fetch wind at sites | httpRequest | yes |
| Read known heat sources | googleSheets | yes |
| Read incident log | googleSheets | yes |
| Wait for all sources | merge | no |
| Read detections | code | no |
| Judge the threat | code (logic.js) | no |
| Anything changed? | if | no |
| One item per event | splitOut | no |
| Post to fire watch | slack | yes |
| How urgent | switch | no |
| Page on-call | httpRequest | yes |
| Text site contact | twilio | yes |
| Email site contact | gmail | yes |
| Was it paged? | if | no |
| Close the page | httpRequest | yes |
| Was the contact told? | if | no |
| Email all clear | gmail | yes |
| One item per log row | splitOut | no |
| Append incident log | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN`, `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` in the environment.
Optional settings: `CLUSTER_KM`, `CRITICAL_HOURS`, `DUTY_EMAIL`, `DUTY_PHONE`, `FIRMS_REGION`, `SHEET_ID`, `SLACK_CHANNEL`, `SMS_FROM`, `WARNING_HOURS`, `WATCH_KM`.

```bash
python3 automations/water-gis-climate/wildfire-hotspot-alert/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin wildfire-hotspot-alert -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/wildfire-hotspot-alert` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Load the sites | Scheduler and Google Sheets | Schedule by Zapier and Google Sheets |
| Fetch fires | HTTP | Webhooks |
| Fetch wind and history | HTTP and Google Sheets | Webhooks and Google Sheets |
| Group detections | HTTP to serve.py | Webhooks to serve.py |
| Grade the threat | HTTP to serve.py | Webhooks to serve.py |
| Compare with open incidents | HTTP to serve.py | Webhooks to serve.py |
| Tell people | Slack, PagerDuty, Twilio and Gmail | Slack, PagerDuty, Twilio and Gmail |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| One or more satellite files are missing | The others are used, and each alert names the missing ones |
| All files are missing or old | The duty officer is paged once, and no incident is closed until data is back |
| Wind data is missing | Distance alone decides, and the alert says so |
| A site row has a wrong position | The other sites are still watched, and the duty officer gets one email naming the row |
| An alert cannot be sent | The log is not written, so the next run sends it again. PagerDuty ignores the repeat, but other messages can arrive twice |

**Running it twice.** The last log row of each site is its state, so an unchanged fire is not reported twice. PagerDuty events share one key for each site.

**Security and privacy.** The fire files and wind data need no key. The site coordinates go to Open-Meteo, so leave out sites whose position is confidential. Keep the PagerDuty routing key in the credential.

**Limits.** This is an early hint and does not replace fire lookouts or official warnings. Satellites pass about twice a day each, files follow up to 3 hours later, and cloud, smoke and small or short fires are missed. The 10% rule was derived for forests and shrublands in dry conditions and does not apply to grassland, where fire can move much faster. Sites are circles, wind is taken at the site, and each site has one open incident that shows only its worst fire.

## Measure it

- Hours from detection to alert
- Share of alerts that were real fires
- Fires that people reported before the watch did
- Hours without satellite data

## Sources

- [NASA FIRMS: static thermal anomalies](https://wiki.earthdata.nasa.gov/spaces/FIRMS/blog/2025/02/28/425855667/FIRMS+incorporates+static+thermal+anomalies+data+to+help+users+differentiate+between+vegetation+and+non+vegetation+fires.). Why industrial heat sources appear as fires and how NASA marks them.
- [VIIRS NOAA-20 active fire data in Earth Engine](https://developers.google.com/earth-engine/datasets/catalog/NASA_LANCE_NOAA20_VIIRS_C2). Meaning of low, nominal and high confidence, and of fire radiative power.
- [Northern Rockies Fire Science Network: the 10% wind speed rule](https://www.nrfirescience.org/node/19774). Cruz and Alexander 2019, with its error and the fuels it does not fit.
- [Home Assistant community: wildfire monitoring with NASA FIRMS](https://community.home-assistant.io/t/wildfire-monitoring-with-nasa-firms-live-fire-map-proximity-alerts-zero-custom-components/1016485). How people do it today, with false alarms from a factory, duplicate detections and about 3 hours of delay.
- [CSIR: South Africa's fire-spotting system](https://www.csir.co.za/south-africas-fire-spotting-system-now-faster-and-more-accurate). How Eskom gets a text when a fire burns within 1 km of a power line.
