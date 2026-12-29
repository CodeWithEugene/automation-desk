# Mean groundwater recharge from climate and soil layers

Produces the area-weighted mean annual recharge for a set of zones each month, checks it against a second rainfall source and the last published figure, and asks a hydrologist before a doubtful number goes out.

![Flow of Mean groundwater recharge from climate and soil layers: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** gis, hydrology, water-balance, soilgrids, nasa-power

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/groundwater-recharge-mean/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin groundwater-recharge-mean` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Water-resource teams often have a working GIS script that only its author can run. Each update means downloading climate layers, clipping them, fixing units, running the balance and copying one figure into a report. The figure is hard to defend later. Nobody recorded which months, soils or rainfall source went into it, and two respectable rainfall products can disagree by a third for the same place.

**Who it helps:** Hydrogeologists, Basin and county water authorities, Environmental consultants.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| One person reruns the GIS steps by hand for every new month | A schedule collects 12 months of climate, fills missing soil values and reruns the same balance |
| Missing months and wrong units surface after the report is out | Gaps and impossible values block the run, name the zone and month, and open an issue |
| Nobody knows whether the rainfall input is right | Every zone is compared with NASA POWER, and large gaps go to a hydrologist with the numbers |
| The figure is published without a range | The report states the mean and how far it moves if evapotranspiration is off by 10% |

## How it works

**Trigger.** Monthly, on the 8th, once the climate archive covers the whole previous month. A period that is already published is skipped.

1. **Monthly schedule** (trigger). Works out the last 12 complete months.
2. **Skip finished periods** (decision). Reads the run log. A published period is logged as skipped and nothing else happens.
3. **Collect climate and soil** (fetch). Asks Open-Meteo for daily rainfall and evapotranspiration, NASA POWER for a second rainfall figure, and SoilGrids for clay, sand and carbon in the top metre.
4. **Check the data** (decision). Rejects missing months, negative rainfall, evapotranspiration above 500 mm a month, and soils that cannot hold water.
5. **Run the water balance** (logic). Thornthwaite-Mather bookkeeping for each zone, repeated with evapotranspiration 10% higher and lower to give a range.
6. **Judge the figure** (decision). Compares rainfall sources and the last published mean. Large gaps turn the result into a review.
7. **Ask a hydrologist** (human). Shows the figure with the reasons for doubt. A refusal opens a task and is logged.
8. **Publish** (action). Writes the zone table, posts the figure and emails the report with any doubts that were accepted.
9. **Log the run** (store). Records published, rejected, skipped and blocked runs, so every figure can be traced.

### Decision rules

- Storage capacity in mm is (field capacity - wilting point) x root depth in m x 1000.
- Soil values in the zone table win. Otherwise they are estimated from SoilGrids texture with the Saxton and Rawls (2006) equations.
- In a wet month (rain at or above evapotranspiration) the surplus fills storage first. Only the overflow is recharge.
- In a dry month storage falls by exp(-(evapotranspiration - rain) / capacity) and recharge is zero.
- The basin figure is the mean of the zones weighted by area.
- A rainfall gap above 25%, a change above 30% since the last figure, or missing NASA data sends the result to a person.
- Any data problem blocks publication. A wrong mean is worse than a late one.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `zones` | array of {id, areaKm2, rootDepthM, fieldCapacity, wiltingPoint, soil} | Google Sheet and SoilGrids | yes | Water contents are fractions from 0 to 1. Leave them blank to use SoilGrids texture |
| `climate` | array of {zoneId, month, precipMm, petMm, nasaPrecipMm} | Open-Meteo and NASA POWER | yes | Monthly totals in mm for 12 consecutive months |
| `previous` | {period, meanAnnualRechargeMm} or null | Runs tab | no | Last published figure |
| `settings` | object | Settings | yes | Starting soil storage, and the limits on source gap (25%) and change (30%) |
| `period` | text | Clock | yes | For example 2025-01 to 2025-12 |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | ok, review or blocked | Routing |  |
| `meanAnnualRechargeMm` | number | Report, Slack and Google Sheet | Area-weighted mean |
| `lowMm and highMm` | number | Report and Slack | Mean with evapotranspiration 10% higher and lower |
| `rows` | array | Google Sheet | Rainfall, capacity, soil source and recharge for each zone |
| `reasons` | array | Hydrologist | Why the figure needs a look |
| `issues` | array | Slack and Jira | Data problems that block the run |

### Example

Kericho and Kakamega, 2025. Two rainfall sources disagree, so a person decides.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T06:00:00.000Z",
  "period": "2025-01 to 2025-12",
  "previous": {
    "period": "2024-12 to 2025-11",
    "meanAnnualRechargeMm": 471.6
  },
  "zones": [
    {
      "id": "kericho",
      "areaKm2": 300,
      "rootDepthM": 1,
      "fieldCapacity": null,
      "wiltingPoint": null,
      "soil": {
        "clayPct": 41.4,
        "sandPct": 34.4,
        "organicCarbonPct": 2.9
      }
    },
    {
      "id": "kakamega",
      "areaKm2": 100,
      "rootDepthM": 0.8,
      "fieldCapacity": 0.36,
      "wiltingPoint": 0.2,
      "soil": {
        "clayPct": 48.4,
        "sandPct": 25.1,
        "organicCarbonPct": 1.71
      }
    }
  ],
  "climate": [
    {
      "zoneId": "kericho",
      "month": "2025-01",
      "precipMm": 65.6,
      "petMm": 139.6,
      "nasaPrecipMm": 94.6
    },
    {
      "zoneId": "kericho",
      "month": "2025-02",
      "precipMm": 16.2,
      "petMm": 153.0,
      "nasaPrecipMm": 15.7
    },
    {
      "zoneId": "kericho",
      "month": "2025-03",
      "precipMm": 229.0,
      "petMm": 134.2,
      "nasaPrecipMm": 251.7
    },
    {
      "zoneId": "kericho",
      "month": "2025-04",
      "precipMm": 281.0,
      "petMm": 111.5,
      "nasaPrecipMm": 360.9
    },
    {
      "zoneId": "kericho",
      "month": "2025-05",
      "precipMm": 266.0,
      "petMm": 113.0,
      "nasaPrecipMm": 438.0
    },
    {
... 139 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "review",
  "period": "2025-01 to 2025-12",
  "meanAnnualRechargeMm": 509.1,
  "lowMm": 413.5,
  "highMm": 613.5,
  "rows": [
    {
      "period": "2025-01 to 2025-12",
      "zone": "kericho",
      "areaKm2": 300,
      "rainfallMm": 1984.4,
      "capacityMm": 127.7,
      "soilSource": "SoilGrids",
      "annualRechargeMm": 621.3,
      "basinMeanMm": 509.1
    },
    {
      "period": "2025-01 to 2025-12",
      "zone": "kakamega",
      "areaKm2": 100,
      "rainfallMm": 1563.6,
      "capacityMm": 128,
      "soilSource": "zone table",
      "annualRechargeMm": 172.3,
      "basinMeanMm": 509.1
    }
  ],
  "reasons": [
    "kericho: NASA rainfall differs from Open-Meteo by 36% (limit 25%)",
    "kakamega: NASA rainfall differs from Open-Meteo by 63% (limit 25%)"
  ],
  "issues": [],
  "message": "Mean annual recharge for 2025-01 to 2025-12 is 509.1 mm (413.5 to 613.5 mm if evapotranspiration is off by 10%), over 400 km2 in 2 zone(s)."
}
```

</details>

## Set it up

1. Create a Google Sheet with three tabs. Zones: id, areaKm2, latitude, longitude, fieldCapacity, wiltingPoint, rootDepthM. Recharge: period, zone, areaKm2, rainfallMm, capacityMm, soilSource, annualRechargeMm, basinMeanMm. Runs: period, status, meanAnnualRechargeMm, lowMm, highMm, reasons, loggedAt.
2. Fill in soil values you have measured and leave the others blank.
3. Put the sheet ID, Slack channel, report address and Jira project in Settings, and connect Google Sheets, Slack, Gmail and Jira.
4. Compare the first figure with a study you trust, then adjust the limits.
5. If you already have a GIS script, replace the climate request with a call to it.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every month | scheduleTrigger | no |
| Settings | set | no |
| Read zones | googleSheets | yes |
| Choose period | code | no |
| Read earlier runs | googleSheets | yes |
| Check history | code | no |
| New period? | if | no |
| Log skipped run | googleSheets | yes |
| Fetch daily climate | httpRequest | yes |
| One item per zone | splitOut | no |
| Fetch NASA rainfall | httpRequest | yes |
| Fetch soil texture | httpRequest | yes |
| Wait for all sources | merge | no |
| Build input | code | no |
| Water balance | code (logic.js) | no |
| Route by status | switch | no |
| Ask hydrologist | slack | yes |
| Approved? | if | no |
| Log rejected run | googleSheets | yes |
| Open review task | jira | yes |
| Prepare publication | code | no |
| One row per zone | splitOut | no |
| Append zone results | googleSheets | yes |
| Post the figure | slack | yes |
| Email the report | gmail | yes |
| Log published run | googleSheets | yes |
| Alert data owner | slack | yes |
| Open data issue | jira | yes |
| Log blocked run | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `INITIAL_STORAGE_FRACTION`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MAX_CHANGE_PCT`, `MAX_SOURCE_GAP_PCT`, `REPORT_TO`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/water-gis-climate/groundwater-recharge-mean/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin groundwater-recharge-mean -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/groundwater-recharge-mean` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Monthly schedule | Scheduler | Schedule by Zapier |
| Skip finished periods | Google Sheets and Router | Google Sheets and Filter |
| Collect climate and soil | HTTP | Webhooks by Zapier |
| Check the data | HTTP to serve.py | Webhooks to serve.py |
| Run the water balance | HTTP to serve.py | Webhooks to serve.py |
| Judge the figure | Router | Paths |
| Ask a hydrologist | Slack | Slack |
| Publish | Google Sheets, Slack, Gmail | Google Sheets, Slack, Gmail |
| Log the run | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| SoilGrids or NASA POWER is down | The request is retried three times and the run then fails without a log entry. The next run picks the period up again |
| One point does not represent a large zone | Split the zone or replace the point requests with zonal statistics from your rasters |
| Steep, irrigated or snow-covered basin | The method ignores runoff, irrigation and snow. Use a fuller model such as USGS SWB |
| Nobody answers the review message | The run waits and the figure stays unpublished. Set a time limit on the Slack node to escalate |

**Running it twice.** The run log is read first and written last. A published period is skipped, and a run that failed halfway is repeated. A failure between the zone table and the log can leave duplicate zone rows, which the period column makes easy to find.

**Security and privacy.** Holds no personal data. Only zone coordinates leave your systems. A private GIS script can stay private behind an HTTP endpoint that returns the same input.

**Limits.** A root-zone balance gives potential recharge, not measured recharge. Calibrate against water-table or baseflow data before using it for abstraction permits.

## Measure it

- Days from month end to published figure
- Share of runs that need review
- Gap between rainfall sources by zone
- Difference from an independent recharge estimate

## Sources

- [Google Earth Engine community tutorial: Thornthwaite-Mather procedure to map groundwater recharge](https://developers.google.com/earth-engine/tutorials/community/groundwater-recharge-estimation). The method, the texture equations and the stated limits on slope, snow and irrigation. Two constants in its printed equations look like typos, so this automation uses 0.015 and 0.02, which give realistic soils.
- [USGS Soil-Water-Balance (SWB) model](https://www.usgs.gov/software/soil-water-balance-swb-estimating-groundwater-recharge). Established gridded alternative that also uses land cover and flow direction.
- [Open-Meteo historical weather API](https://open-meteo.com/en/docs/historical-weather-api). Daily rainfall and FAO reference evapotranspiration.
- [NASA POWER monthly API](https://power.larc.nasa.gov/docs/services/api/temporal/monthly/). Independent rainfall estimate used for the cross-check.
- [ISRIC SoilGrids](https://www.isric.org/explore/soilgrids). Clay, sand and organic carbon by depth.
