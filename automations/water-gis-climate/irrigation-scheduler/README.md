# Daily irrigation plan from a soil water balance

Works out each morning how dry every block is, checks yesterday's water against the meter, shares limited pump hours and permit volume between the blocks that need it, and starts the valves.

![Flow of Daily irrigation plan from a soil water balance: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** irrigation, agriculture, fao-56, home-assistant, water-balance

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/irrigation-scheduler/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin irrigation-scheduler` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Most irrigation runs on a fixed timetable. It waters after rain and falls short in a hot week. A soil water balance fixes that on paper, but it drifts as soon as real life differs from the plan: a filter clogs and half the water arrives, a day is missed, a valve sticks open. When several blocks share one pump and one water permit, somebody also has to decide who goes without.

**Who it helps:** Farms with several blocks on one pump, Estates and parks with Home Assistant, Irrigation cooperatives.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Valves open on a timetable whatever the weather was | Each block has a daily balance of crop demand, rain and water, and is watered only when it nears its stress limit |
| The spreadsheet assumes that ordered water arrived | The meter reading goes into the balance, and too little, too much or unplanned flow opens a repair ticket |
| When the pump cannot serve everybody, the first valve wins | Crops in a sensitive stage come first, then the driest, and the grower sees who goes short before anything starts |
| A failed pump is noticed the next day | The first meter is read again after 15 minutes and the technician gets a text |

## How it works

**Trigger.** Every day at 05:00 farm time. A day that is already closed is not planned again.

1. **Every morning** (trigger). Finds the farm's date and stops if that day is already closed.
2. **Collect readings** (fetch). Reads the last balance and orders, the rain gauge, water used this month, all meters and sensors, and the weather.
3. **Check yesterday's water** (decision). Compares metered flow with the order and finds blockages and leaks.
4. **Update the balance** (logic). Adds crop demand and subtracts rain and metered water, for every day since the last balance.
5. **Share pump and permit** (decision). Gives minutes to sensitive crops first, then to the driest blocks, until pump hours or permit run out.
6. **Ask the grower** (human). Large plans and plans that leave a block short need a yes within 3 hours. No answer means no water.
7. **Start the valves** (action). Saves each order first and then starts the farm's own timed valve script.
8. **Check the flow** (decision). Reads the first meter after 15 minutes and texts the technician if too little water passed.
9. **Report and close the day** (store). Posts the figures for every block, saves the balance and closes the day.

### Decision rules

- Total water in mm is (field capacity - wilting point) x root depth in m x 1000. The crop factor follows the four FAO-56 stages.
- Each day: depletion = previous depletion + crop demand - rain - metered water x efficiency, kept between zero and total water. Rain below 20% of reference evapotranspiration is ignored.
- The stress limit is the crop's depletion fraction, adjusted by 0.04 for each mm that demand differs from 5 mm a day and kept between 0.1 and 0.8. Beyond the limit, demand falls in proportion.
- A block is watered when today's demand would take it past the limit. It waits one day if rain is at least 70% likely, half of the forecast amount is enough, and it is at most 10% over the limit.
- The order refills the block, less 10% of total water if rain is at least 50% likely within three days.
- Metered flow below 80% of the order is a supply fault. Above 125%, or more than 5 m3 without an order, puts the block on hold, because a valve may be stuck open.
- A soil sensor that differs from the balance by more than 25% of total water, or a balance older than 7 days, means a soil check and no watering.
- A run shorter than 30 minutes is postponed. The grower is asked when the plan exceeds 500 m3 or any block goes short.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `blocks` | array of blocks with soil, crop stages, sprinkler rate, last balance, meter and sensor readings | Postgres and Home Assistant | yes | depletionMm is how far the root zone is below full |
| `weather` | array of {day, et0Mm, rainMm, rainChancePct} | Open-Meteo | yes | 7 past days, today and 3 days ahead |
| `gauge` | array of {day, rainMm} | Postgres | no | A gauge reading replaces the modelled rain of that day |
| `usedM3` | number | Postgres | yes | Metered volume this month |
| `settings` | object | Settings | yes | Pump hours, monthly permit, volume that may start without asking, shortest useful run, leak limit |
| `today` | date | Clock and farm time zone | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `mode` | none, auto or ask | Routing |  |
| `orders` | array of {blockId, minutes, startAfter, volumeM3, script, expectedM3} | Postgres and Home Assistant |  |
| `faults` | array of {blockId, urgent, title, text} | Jira and SMS |  |
| `ledger` | array of {blockId, day, depletionMm, deliveredM3, meterM3} | Postgres |  |
| `report and question` | text | Slack |  |
| `soilCheckText` | text | Slack | Blocks whose balance cannot be trusted |
| `problem` | text | Slack | Set when weather data is missing. Nothing is planned then |

### Example

recorded run: one block to water, one short of water, one without a recent balance.

<details><summary>Input</summary>

```json
{
  "now": "2026-10-20T02:00:00.000Z",
  "today": "2026-10-20",
  "blocks": [
    {
      "id": "east",
      "name": "East",
      "crop": "onion",
      "areaHa": 0.8,
      "fieldCapacity": 0.28,
      "wiltingPoint": 0.14,
      "rootDepthM": 0.3,
      "depletionFraction": 0.3,
      "sownOn": "2026-08-20",
      "kcIni": 0.7,
      "kcMid": 1.05,
      "kcEnd": 0.75,
      "daysIni": 15,
      "daysDev": 25,
      "daysMid": 70,
      "daysLate": 40,
      "rateMmPerHour": 8,
      "efficiency": 0.8,
      "critical": false,
      "script": "script.irrigate_east",
      "meterEntity": "sensor.east_water_total",
      "moistureEntity": "sensor.east_soil_moisture",
      "ledgerDay": "2026-10-05",
      "depletionMm": 6,
      "lastMeterM3": 220,
      "orderedM3": 0,
      "meterM3": 220,
      "moisturePct": null
    },
    {
      "id": "north",
      "name": "North",
      "crop": "tomato",
      "areaHa": 2,
      "fieldCapacity": 0.3,
      "wiltingPoint": 0.15,
      "rootDepthM": 0.6,
      "depletionFraction": 0.4,
      "sownOn": "2026-07-27",
      "kcIni": 0.6,
      "kcMid": 1.15,
      "kcEnd": 0.8,
      "daysIni": 30,
      "daysDev": 40,
      "daysMid": 45,
      "daysLate": 30,
      "rateMmPerHour": 6,
      "efficiency": 0.85,
      "critical": true,
      "script": "script.irrigate_north",
      "meterEntity": "sensor.north_water_total",
      "moistureEntity": "sensor.north_soil_moisture",
      "ledgerDay": "2026-10-18",
      "depletionMm": 30,
      "lastMeterM3": 1000,
      "orderedM3": 0,
      "meterM3": 1000.4,
      "moisturePct": 24
    },
    {
      "id": "south",
      "name": "South",
      "crop": "beans",
      "areaHa": 1,
      "fieldCapacity": 0.28,
... 112 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "problem": "",
  "mode": "ask",
  "orders": [
    {
      "blockId": "north",
      "day": "2026-10-20",
      "name": "North",
      "script": "script.irrigate_north",
      "meterEntity": "sensor.north_water_total",
      "meterM3": 1000.4,
      "minutes": 315,
      "startAfter": 0,
      "volumeM3": 630,
      "expectedM3": 30
    }
  ],
  "faults": [
    {
      "blockId": "south",
      "urgent": false,
      "title": "Irrigation fault in South",
      "text": "South got 60 m3 of the 100 m3 ordered. Check the pump, filter and valve."
    }
  ],
  "ledger": [
    {
      "blockId": "north",
      "day": "2026-10-19",
      "depletionMm": 35.7,
      "deliveredM3": 0.4,
      "meterM3": 1000.4
    },
    {
      "blockId": "south",
      "day": "2026-10-19",
      "depletionMm": 19.6,
      "deliveredM3": 60,
      "meterM3": 560
    }
  ],
  "blocks": [
    {
      "id": "east",
      "status": "measure",
      "depletionMm": null,
      "limitMm": null
    },
    {
      "id": "north",
... 15 more lines in cases.json
```

</details>

## Set it up

1. Create the tables in Postgres. irrigation_blocks: id text primary key, name, crop, area_ha, field_capacity, wilting_point, root_depth_m, depletion_fraction, sown_on date, kc_ini, kc_mid, kc_end, days_ini, days_dev, days_mid, days_late, rate_mm_h, efficiency, critical boolean, script, meter_entity, moisture_entity, active boolean. rain_gauge: day date, rain_mm.
2. irrigation_ledger: block_id, day date, depletion_mm, delivered_m3, meter_m3, primary key (block_id, day). irrigation_orders: block_id, day date, minutes int, volume_m3, primary key (block_id, day). irrigation_runs: day date primary key, answer, report.
3. Take crop factors, stage lengths and depletion fractions from FAO-56 tables 11, 12 and 22. Measure soil moisture once in each block and enter the first ledger row.
4. In Home Assistant write one script for each block. It takes the variables minutes and start_after, waits, opens the valve, waits and closes it. Meters must count total m3, and soil sensors give percent by volume.
5. Fill in Settings, set the workflow time zone, and connect Postgres, Home Assistant (bearer token), Slack, Jira and Twilio.
6. Run it for two weeks with autoM3 at 0, so that every plan is approved by hand.

### n8n

The workflow has 38 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Farm date | code | no |
| Read today's run | postgres | yes |
| Still to plan? | if | no |
| Read blocks | postgres | yes |
| Read rain gauge | postgres | yes |
| Read water used | postgres | yes |
| Read meters and sensors | httpRequest | yes |
| Fetch weather | httpRequest | yes |
| Wait for all readings | merge | no |
| Build input | code | no |
| Balance and plan | code (logic.js) | no |
| Weather complete? | if | no |
| Report missing weather | slack | yes |
| One item per fault | splitOut | no |
| Open repair ticket | jira | yes |
| Can water be running? | if | no |
| Text technician now | twilio | yes |
| Soil checks needed? | if | no |
| Ask for soil checks | slack | yes |
| How to start | switch | no |
| Ask the grower | slack | yes |
| Plan accepted? | if | no |
| Save orders | postgres | yes |
| New orders? | if | no |
| New orders only | code | no |
| Start valves | httpRequest | yes |
| First order only | code | no |
| Wait 15 minutes | wait | no |
| Read first meter | httpRequest | yes |
| Check the flow | code | no |
| Water flowing? | if | no |
| Text about no flow | twilio | yes |
| Write report | code | no |
| Post daily report | slack | yes |
| Save soil balance | postgres | yes |
| Close the day | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `HOME_ASSISTANT_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` in the environment.
Optional settings: `AUTO_M3`, `FARM_TIMEZONE`, `HOME_ASSISTANT_URL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LATITUDE`, `LEAK_M3`, `LONGITUDE`, `MIN_RUN_MINUTES`, `MONTHLY_PERMIT_M3`, `PUMP_HOURS`, `SLACK_CHANNEL`, `SMS_FROM`, `TECHNICIAN_PHONE`, `UTC_OFFSET_HOURS`.

```bash
python3 automations/water-gis-climate/irrigation-scheduler/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin irrigation-scheduler -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/irrigation-scheduler` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every morning | Scheduler and PostgreSQL | Schedule by Zapier and PostgreSQL |
| Collect readings | PostgreSQL and HTTP | PostgreSQL and Webhooks |
| Check yesterday's water | HTTP to serve.py | Webhooks to serve.py |
| Update the balance | HTTP to serve.py | Webhooks to serve.py |
| Share pump and permit | HTTP to serve.py | Webhooks to serve.py |
| Ask the grower | Slack | Slack |
| Start the valves | PostgreSQL and HTTP | PostgreSQL and Webhooks |
| Check the flow | Sleep, HTTP and Twilio | Delay, Webhooks and Twilio |
| Report and close the day | Slack and PostgreSQL | Slack and PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Weather has a gap | No plan is made, and the missing dates are posted. The next run catches up day by day |
| Home Assistant cannot be read | The ordered volumes are assumed, each block gets a ticket, and the grower sees it. If it is still down at the start, the run stops with the orders saved, and the next morning's meters show the missing water |
| The run crashes after starting valves | A repeat finds the orders already saved and starts nothing. A missed watering is safer than a double one |
| The internet fails while a valve is open | The script on the farm holds the timer and closes the valve by itself |
| The balance drifts | Probe the soil every two weeks and enter the measured depletion as a new ledger row |

**Running it twice.** One order per block and day, one ledger row per block and day, and one closed run per day, all enforced by primary keys. Only orders that were new in the database start a valve. Repair tickets can repeat if a run fails before it closes the day.

**Security and privacy.** Reach Home Assistant over HTTPS with a long-lived token of a user who can only run the irrigation scripts. The coordinates go to Open-Meteo. Limit each script to a maximum run time on the farm side.

**Limits.** The balance ignores runoff, capillary rise, slope and growing roots, and uses one weather point for the whole farm. Only the first block's flow is checked after 15 minutes. The others are checked the next morning. One pump that serves one block at a time is assumed.

## Measure it

- Water applied per hectare and week
- Days a block spent beyond its limit
- Metered volume against ordered volume
- Hours from a fault to its repair

## Sources

- [FAO Irrigation and Drainage Paper 56, chapter 8](https://www.fao.org/4/x0490e/x0490e0e.htm). Total and readily available water, the adjustment of the depletion fraction, the daily depletion equation and the 20% rule for light rain.
- [NDSU Extension: irrigation scheduling by the checkbook method](https://www.ndsu.edu/agriculture/ag-hub/publications/irrigation-scheduling-checkbook-method). How growers keep the balance by hand, probe the soil every two weeks, use rain gauges and leave room for rain.
- [Home Assistant REST API](https://contributors.home-assistant.io/core/internals/rest-api/). Reading all states or one entity, and calling an action with a bearer token.
- [Home Assistant scripts](https://www.home-assistant.io/integrations/script/). Passing variables to script.turn_on, which does not wait for the script to finish.
- [Triage irrigation incidents (n8n template)](https://n8n.io/workflows/20430). A public workflow that reacts to telemetry alerts. It does not keep a balance or decide how much to water.
