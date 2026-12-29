# Drought monitor with the standardised precipitation index

Each month, works out the 3, 6 and 12-month SPI for every area from two rainfall records, checks it against monitoring wells, and moves drought stages with a person's approval.

![Flow of Drought monitor with the standardised precipitation index: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** drought, spi, hydrology, groundwater, rainfall

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/drought-spi-monitor/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin drought-spi-monitor` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Drought plans are tied to an index, but the index is often worked out by hand in a spreadsheet and arrives late. The usual shortcuts give wrong answers. A mix of rainfall models looks like a climate shift, a record under 30 years gives a weak fit, months without rain break the gamma distribution, and a dry season produces alarming numbers from a few millimetres. Rain also says little about wells, where a shortage shows up months later.

**Who it helps:** County and basin water authorities, Hydrogeologists and groundwater consultants, Agriculture and humanitarian programmes.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| An analyst downloads rainfall and rebuilds the index in a spreadsheet | The archive is extended every month, late corrections included, and the index is recalculated the same way for all areas |
| Nobody can say whether a low value is drought or bad data | A second rainfall record with its own climatology is put through the same method, and disagreement goes to a person |
| Rain and groundwater are discussed in separate meetings | The newest well level is ranked against the same month in other years and decides between warning and emergency |
| Stages jump back and forth with each wet week | A drought ends only when the index turns positive, as the WMO defines it |

## How it works

**Trigger.** Monthly, on the 8th, when ERA5 covers the whole previous month.

1. **Start on the 8th** (trigger). Finds the month that just ended and the areas not assessed for it yet.
2. **Extend the rain archive** (fetch). Gets the full record for a new area, or the last 4 months for a known one, from ERA5 and NASA POWER.
3. **Read well levels** (fetch). Takes depth to water per well and month from the sheet.
4. **Work out the SPI** (logic). Fits a gamma distribution to 30 baseline years for each calendar month and turns the current total into a normal score.
5. **Set the drought stage** (decision). Combines the three time scales, the drought event since its onset, the second source and the well percentile.
6. **Ask the drought lead** (human). Changes into or out of warning and emergency, and changes on which the sources disagree, wait for approval.
7. **Publish** (action). Emails each area contact whose stage changed and sends one bulletin for all areas.
8. **Follow up** (action). Opens tasks for refused changes, data gaps and wells that need a visit.
9. **Record** (store). Saves the stage, the proposal, all index values and the reasons.

### Decision rules

- For each calendar month, the 3, 6 or 12-month rain totals of 1991 to 2020 get a gamma distribution, fitted with Thom's maximum likelihood estimate. All 30 years must be complete.
- Totals below 1 mm are dry and have their own probability: n0 / (n + 1) for the dry share, and (n0 + 1) / (2 (n + 1)) for a dry total itself. The result is limited to -3 to 3.
- An index is not used where dry seasons are so common that it could never reach -1, or where the normal total is below 10 mm per month.
- An event starts when the index, staying negative, reaches -1, and ends when it turns positive. Severe is -1.5 and extreme is -2.
- Watch: any time scale is in drought. Warning: the 12-month scale is in drought, or the 3 and 6-month values are both severe.
- Emergency: the 12-month value is severe and the well is below its 10th percentile for the month, with at least 10 other years to compare.
- Changes that touch warning or emergency, and any change while the two sources differ by 1.0 or more, need approval. Other changes are published.
- A low well without a 12-month rain drought is flagged as a possible pumping effect.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `areas` | array of {id, name, contact, wellId, previousStage, era5, nasa, wells} | Google Sheets, Open-Meteo, NASA POWER and Postgres | yes | Rain is a list of monthly totals in mm from a start month, null where a month is incomplete. Wells hold depth to water in metres |
| `month` | text | Clock | yes | The month that ended last, for example 2026-02 |
| `settings` | object | Settings | yes | Baseline years, minimum record and limits |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `areas` | array | Gmail, Slack and Postgres | Stage from 0 normal to 3 emergency, the decision route, three SPI values per source, onset, magnitude and reasons |
| `question` | text or null | Drought lead in Slack | All stage changes that need approval, with the evidence |
| `blocked` | array | Jira | Areas whose rainfall record cannot give an index |
| `wellRequests` | array | Jira | Areas in serious drought without a usable well reading |

### Example

Five areas: emergency to approve, a new watch, a missing well reading, a missing day of rain, and a low well without a rain drought.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-08T06:00:00.000Z",
  "month": "2026-02",
  "areas": [
    {
      "id": "kitui",
      "name": "Kitui",
      "contact": "kitui@example.com",
      "wellId": "W-07",
      "previousStage": 2,
      "era5": {
        "start": "1990-01",
        "mm": [
          39.1,
          15.9,
          119.1,
          23.9,
          67.3,
          7.0,
          3.0,
          1.1,
          1.0,
          22.7,
          353.4,
          133.3,
          55.5,
          12.2,
          164.4,
          72.6,
          61.0,
          8.8,
          6.4,
          6.4,
          5.6,
          62.8,
          94.8,
          143.1,
          57.7,
          53.1,
          144.7,
          61.9,
          62.6,
          4.0,
          8.7,
          2.7,
          9.1,
          62.9,
          255.9,
          86.2,
          82.8,
          55.3,
          84.4,
          334.0,
          25.3,
          4.1,
          6.9,
          3.1,
          1.8,
          94.6,
          335.6,
          58.1,
          14.5,
          28.4,
          76.4,
          214.3,
          140.5,
          17.9,
          4.7,
          4.9,
          6.0,
... 4487 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "month": "2026-02",
  "areas": [
    {
      "areaId": "kitui",
      "name": "Kitui",
      "contact": "kitui@example.com",
      "previousStage": 2,
      "stage": 3,
      "decision": "ask",
      "well": "low",
      "wellRequest": false,
      "reasons": [
        "3-month rain has been in drought since 2025-03 (SPI -1.18, magnitude 12.35)",
        "6-month rain has been in drought since 2024-11 (SPI -2.07, magnitude 20.99)",
        "12-month rain has been in drought since 2024-12 (SPI -2.21, magnitude 19.33)",
        "the well is much below normal for the month"
      ],
      "scales": [
        {
          "months": 3,
          "spi": -1.18,
          "nasaSpi": -1.2,
          "totalMm": 96.5,
          "dryTime": false,
          "problem": null,
          "inDrought": true,
          "severity": 1,
          "since": "2025-03",
          "magnitude": 12.35
        },
        {
          "months": 6,
          "spi": -2.07,
          "nasaSpi": -2.31,
          "totalMm": 253,
          "dryTime": false,
          "problem": null,
          "inDrought": true,
          "severity": 3,
          "since": "2024-11",
          "magnitude": 20.99
        },
        {
          "months": 12,
          "spi": -2.21,
          "nasaSpi": -2.37,
          "totalMm": 418,
          "dryTime": false,
          "problem": null,
... 237 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet. Areas tab: id, name, contactEmail, wellId, latitude, longitude. Wells tab: wellId, month, depthM. Format month as plain text such as 2026-02.
2. Create the rain table: CREATE TABLE rain_monthly (area_id text, source text, month date, mm numeric, PRIMARY KEY (area_id, source, month)).
3. Create the status table: CREATE TABLE drought_status (month date, area_id text, stage int, proposed int, decision text, spi3 numeric, spi6 numeric, spi12 numeric, nasa_spi3 numeric, nasa_spi6 numeric, nasa_spi12 numeric, well text, reasons text, PRIMARY KEY (area_id, month)).
4. Put the sheet ID, Slack channel, bulletin address and Jira project in Settings, and connect Google Sheets, Postgres, Slack, Gmail and Jira.
5. The first run downloads rain since 1990 for each area. Compare its values with an SPI you trust, such as the output of your weather service.
6. Match the stage rules to your drought plan before you send bulletins to anyone.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every month | scheduleTrigger | no |
| Settings | set | no |
| Read areas | googleSheets | yes |
| Read last stages | postgres | yes |
| Choose areas | code | no |
| Anything to assess? | if | no |
| Say it is done | slack | yes |
| Read rain archive | postgres | yes |
| Plan downloads | code | no |
| Fetch ERA5 rain | httpRequest | yes |
| Fetch NASA rain | httpRequest | yes |
| Read well levels | googleSheets | yes |
| Wait for all sources | merge | no |
| Make monthly totals | code | no |
| Save rain archive | postgres | yes |
| Build input | code | no |
| Drought index | code (logic.js) | no |
| Needs a decision? | if | no |
| Ask drought lead | slack | yes |
| Settle stages | code | no |
| One item per new stage | splitOut | no |
| Has a contact? | if | no |
| Email area contact | gmail | yes |
| Report missing contact | slack | yes |
| Post bulletin | slack | yes |
| Email bulletin | gmail | yes |
| One item per refusal | splitOut | no |
| Open review task | jira | yes |
| One item per blocked area | splitOut | no |
| Open data task | jira | yes |
| One item per well visit | splitOut | no |
| Request well reading | jira | yes |
| Save drought status | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BULLETIN_TO`, `FIRST_MONTH`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `REFRESH_MONTHS`, `RULES`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/water-gis-climate/drought-spi-monitor/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin drought-spi-monitor -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/drought-spi-monitor` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Start on the 8th | Scheduler | Schedule by Zapier |
| Extend the rain archive | HTTP and PostgreSQL | Webhooks by Zapier and PostgreSQL |
| Read well levels | Google Sheets | Google Sheets |
| Work out the SPI | HTTP to serve.py | Webhooks to serve.py |
| Set the drought stage | HTTP to serve.py | Webhooks to serve.py |
| Ask the drought lead | Slack | Slack |
| Publish | Gmail and Slack | Gmail and Slack |
| Follow up | Jira | Jira |
| Record | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A day of rainfall is missing | The month is left out, the area is blocked, its stage stays and a data task opens. The area is tried again in the next run |
| NASA POWER has not published the month yet | The index comes from ERA5 alone, and the message says that there is no second source |
| ERA5 is revised after publication | The last 4 months are downloaded again in every run and replace the stored values |
| The drought lead refuses a change | The earlier stage stays, a review task opens, and the question returns next month if the numbers still say so |
| Nobody answers | The run waits and nothing is published or recorded. Set a time limit on the Slack node to escalate |
| The well is influenced by pumping | Use a monitoring well away from production wells. The percentile cannot tell pumping from drought |

**Running it twice.** Areas that already have a result for the month are skipped. Rain and status are upserted on area and month, and the status is written last. A run that fails after the emails sends them again.

**Security and privacy.** Area contacts are the only personal data. Coordinates of the areas go to Open-Meteo and NASA. Refused and approved changes are stored with their reasons.

**Limits.** The SPI sees rain only, not heat, evaporation, snow or water use. ERA5 cells are about 25 km wide and can be poor in mountains; use station data where you have 30 years of it. The stage rules are a starting point and must match your own drought plan. Fitting all three scales to a gamma is standard, but the tails beyond -2 rest on very few years. The Open-Meteo free service is for non-commercial use.

## Measure it

- Days from month end to bulletin
- Share of proposals the drought lead refuses
- Gap between ERA5 and NASA SPI
- Months between the 12-month drought and the well response

## Sources

- [WMO-No. 1090: Standardized Precipitation Index user guide](https://www.droughtmanagement.info/literature/WMO_standardized_precipitation_index_user_guide_en_2012.pdf). Classes, start and end of an event, the 30-year minimum, time scales for groundwater, and the warning about dry seasons.
- [SCI package for R on CRAN](https://cran.r-project.org/src/contrib/SCI_1.0-3.tar.gz). Its source shows the probability of dry totals after Stagge and others, which this automation uses.
- [Pieper and others (2020), candidate distributions for the SPI](https://hess.copernicus.org/articles/24/4541/2020/hess-24-4541-2020.html). The two-parameter gamma describes observed 3-month totals well, and other distributions suit simulations better.
- [USGS National Ground-Water Monitoring Network: statistics methods](https://www.usgs.gov/apps/ngwmn/provider/statistics-methods). Same-month percentiles, the 10-year minimum and the class names.
- [Open-Meteo historical weather API](https://open-meteo.com/en/docs/historical-weather-api). Advises ERA5 or ERA5-Land alone for work over decades. ERA5 has a delay of 5 days.
- [NASA POWER monthly API](https://power.larc.nasa.gov/docs/services/api/temporal/monthly/). Second rainfall record, from MERRA-2.
