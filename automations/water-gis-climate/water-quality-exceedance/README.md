# Water quality exceedance response from lab results

When a lab report arrives, it checks every result against your limits, pages on-call for microbial or acute failures, opens incidents with resample deadlines, asks the lab about results it cannot trust, and sends a public notice or closes an incident only after a person agrees.

![Flow of Water quality exceedance response from lab results: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** water, drinking-water, lab-results, who-guidelines, compliance, alerts

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/water-quality-exceedance/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin water-quality-exceedance` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Lab results arrive as a file or an email. An E. coli detection can wait until someone opens it, units differ between labs, a non-detect with a poor method passes as clean, and incidents close on a single good sample.

**Who it helps:** Small water utilities, Rural water schemes, Schools and clinics with their own supply, NGO water programmes.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone reads each report when they have time | A failing result pages on-call within the run |
| Units and detection limits are checked by eye | Units are converted, and results that cannot clear a sample become questions |
| Resampling is remembered or forgotten | Each new incident gets a ticket with a deadline |
| One good sample closes the matter | Closure needs clean samples in a row and a person's approval |

## How it works

**Trigger.** Your lab system or a parser posts {reportId, pointId, sampledAt, receivedAt, results}. receivedAt is when the lab began the analysis.

1. **Gather context** (fetch). Limits, sampling points, past results and incidents.
2. **Judge results** (logic). Matches names, converts units and applies the limit, ratio, age and closure rules.
3. **Alert** (action). Pages on-call, tells water quality or notes operations, by severity.
4. **Follow up** (action). Opens incidents, orders resamples and asks the lab.
5. **Approve notice and closure** (human). A person approves anything public and any closure.
6. **Audit** (store). Logs each report.

### Decision rules

- A report id already in the Results tab is not processed again.
- Names are matched through aliases; ug/L and mg/L are converted; other unit mismatches, unknown names, missing or negative values and unregistered points become questions.
- A value above the maximum or below the minimum fails. A value on the limit passes.
- A non-detect passes only if its detection limit is at or under the limit.
- A clean result analysed later than the parameter's holding time does not count. A failing one still fails.
- Nitrate and nitrite also fail together when the sum of each value over its limit exceeds 1.
- A value more than 1,000 times its limit is flagged for a unit check.
- Microbial and acute failures are urgent, then health, then operational.
- An incident is opened once per point and parameter, with a resample due in 24 hours if urgent and 168 otherwise.
- An incident closes only after 2 clean samples in a row taken after it opened.
- A public notice is drafted only for urgent failures at a registered point that is not a raw source.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `report` | {id, pointId, sampledAt, receivedAt, results: [{parameter, value, unit, below}]} | Webhook | yes |  |
| `point` | {name, type, contactEmail} | Points tab | no |  |
| `limits` | array of {parameter, aliases, unit, max, min, severity, group, maxAgeHours} | Limits tab | yes |  |
| `history` | array | Results tab | no |  |
| `incidents` | array | Incidents tab | no |  |
| `settings` | object | Settings | yes |  |
| `now` | text | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `findings` | array of {parameter, status, severity, value, unit, text} | Results tab |  |
| `toOpen` | array | Incidents tab and Jira |  |
| `questions` | array | Email to the lab |  |
| `advisory` | text | Email list, after approval |  |
| `toClose` | array | Incidents tab, after approval |  |

### Example

Recorded run: E. coli, low chlorine and arsenic at a clinic tap, and a nitrate incident ready to close.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T09:00:00.000Z",
  "report": {
    "id": "R-1",
    "pointId": "P1",
    "sampledAt": "2026-03-09T09:00:00Z",
    "receivedAt": "2026-03-09T15:00:00Z",
    "results": [
      {
        "parameter": "E. coli",
        "value": 4,
        "unit": "CFU/100mL",
        "below": false
      },
      {
        "parameter": "Free chlorine",
        "value": 0.1,
        "unit": "mg/L",
        "below": false
      },
      {
        "parameter": "NO3",
        "value": 20,
        "unit": "mg/L",
        "below": false
      },
      {
        "parameter": "Arsenic",
        "value": 12,
        "unit": "µg/L",
        "below": false
      }
    ]
  },
  "point": {
    "name": "Clinic tap",
    "type": "tap",
    "contactEmail": "clinic@example.com"
  },
  "limits": [
    {
      "parameter": "E. coli",
      "aliases": [
        "E.coli",
        "Escherichia coli"
      ],
      "unit": "CFU/100mL",
      "max": 0,
      "min": null,
      "severity": "microbial",
      "group": null,
      "maxAgeHours": 30
    },
    {
      "parameter": "Nitrate",
      "aliases": [
        "NO3"
      ],
      "unit": "mg/L",
      "max": 50,
      "min": null,
      "severity": "acute",
      "group": "Nitrate plus nitrite",
      "maxAgeHours": 48
    },
    {
      "parameter": "Nitrite",
      "aliases": [
        "NO2"
      ],
... 77 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "severity": "urgent",
  "route": 0,
  "duplicate": false,
  "findings": [
    {
      "parameter": "E. coli",
      "status": "exceed",
      "severity": "microbial",
      "value": 4,
      "unit": "CFU/100mL",
      "text": "E. coli: 4 CFU/100mL is above the limit of 0"
    },
    {
      "parameter": "Free chlorine",
      "status": "exceed",
      "severity": "operational",
      "value": 0.1,
      "unit": "mg/L",
      "text": "Free chlorine: 0.1 mg/L is below the minimum of 0.2"
    },
    {
      "parameter": "Nitrate",
      "status": "ok",
      "severity": "acute",
      "value": 20,
      "unit": "mg/L",
      "text": "Nitrate: 20 mg/L"
    },
    {
      "parameter": "Arsenic",
      "status": "exceed",
      "severity": "health",
      "value": 0.012,
      "unit": "mg/L",
      "text": "Arsenic: 0.012 mg/L is above the limit of 0.01"
    }
  ],
  "rows": [
    {
      "reportId": "R-1",
      "pointId": "P1",
      "parameter": "E. coli",
      "value": 4,
      "unit": "CFU/100mL",
      "status": "exceed",
      "sampledAt": "2026-03-09T09:00:00Z",
      "loggedAt": "2026-03-10T09:00:00.000Z"
    },
    {
... 68 more lines in cases.json
```

</details>

## Set it up

1. Create tabs Limits (parameter, aliases separated by semicolons, unit, max, min, severity, group, maxAgeHours), Points (pointId, name, type, contactEmail), Results, Incidents and Reports.
2. Starting limits from WHO: E. coli 0 CFU/100mL (microbial); nitrate 50 and nitrite 3 mg/L (acute, group Nitrate plus nitrite); arsenic 0.01, fluoride 1.5, lead 0.01 and manganese 0.08 mg/L (health); free chlorine min 0.2, max 5 mg/L (operational).
3. Set maxAgeHours to your lab's holding times.
4. Connect Google Sheets, Slack, Twilio, Gmail and Jira, and set the webhook header secret.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Lab report arrives | webhook | yes |
| Settings | set | no |
| Read limits | googleSheets | yes |
| Read sampling points | googleSheets | yes |
| Read past results | googleSheets | yes |
| Read incidents | googleSheets | yes |
| Wait for the tabs | merge | no |
| Build input | code | no |
| Judge results | code (logic.js) | no |
| New report? | if | no |
| Note repeat delivery | slack | yes |
| One row per result | splitOut | no |
| Save results | googleSheets | yes |
| Route severity | switch | no |
| Page on-call channel | slack | yes |
| Text the on-call engineer | twilio | yes |
| Tell water quality | slack | yes |
| Email the supply owner | gmail | yes |
| Note for operations | slack | yes |
| One per new incident | splitOut | no |
| Open incident | googleSheets | yes |
| Order a resample | jira | yes |
| Questions for the lab? | if | no |
| Ask the lab | gmail | yes |
| Advisory needed? | if | no |
| Ask to publish notice | slack | yes |
| Publish approved? | if | no |
| Send the notice | gmail | yes |
| Record notice held | slack | yes |
| Anything to close? | if | no |
| Ask to close | slack | yes |
| Close approved? | if | no |
| List closures | code | no |
| One per closure | splitOut | no |
| Close incident | googleSheets | yes |
| Log report | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` in the environment.
Optional settings: `ADVISORY_LIST`, `CLEAN_TO_CLOSE`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LAB_EMAIL`, `ON_CALL_CHANNEL`, `ON_CALL_PHONE`, `OPS_CHANNEL`, `QUALITY_CHANNEL`, `RESAMPLE_HOURS`, `SHEET_ID`, `SMS_FROM`, `URGENT_RESAMPLE_HOURS`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/water-gis-climate/water-quality-exceedance/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin water-quality-exceedance -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/water-quality-exceedance` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Gather context | Google Sheets | Google Sheets |
| Judge results | HTTP to serve.py | Webhooks to serve.py |
| Alert | Slack, Twilio, Gmail | Slack, Twilio, Gmail |
| Follow up | Google Sheets, Jira | Google Sheets, Jira |
| Approve notice and closure | Slack | Slack |
| Audit | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The lab sends the same report twice | It is recognised by id and only noted |
| Nobody answers an approval | No notice is sent and no incident is closed |
| A send fails part way | Results are already saved, so a redelivery is skipped. Check the run log and finish by hand |
| A parameter has no limit | It is reported to the lab as a question |

**Running it twice.** The report id in the Results tab stops a redelivery. Open incidents are not duplicated.

**Security and privacy.** Protect the webhook with a header secret. Contact emails and phone numbers stay in your sheet and Settings.

**Limits.** It checks what the report contains and does not notice missed sampling. It does not know your national standard or reporting duties; put your own limits and holding times in the Limits tab. It does not average confirmation samples. The notice is a draft for your public health process. The command-line versions send the notice and closures only when rerun with --approve.

## Measure it

- Hours from report to on-call page
- Incidents resampled by the deadline
- Share of results returned as questions

## Sources

- [WHO guideline values summary tables](https://cdn.who.int/media/docs/default-source/wash-documents/water-safety-and-quality/dwq-guidelines-4/gdwq_4ed_with_third-addenda_ann-3-chemical-summary-tables.pdf?sfvrsn=d834e6a9_5). Chemical limits.
- [WHO chemical fact sheets](https://cdn.who.int/media/docs/default-source/wash-documents/water-safety-and-quality/dwq-guidelines-4/gdwq_4ed_with_third-addenda_chemical-fact-sheets.pdf). Nitrate plus nitrite ratio rule.
- [WHO microbial aspects chapter](https://cdn.who.int/media/docs/default-source/wash-documents/water-safety-and-quality/dwq-guidelines-4/gdwq4-with-add1-chap7.pdf). E. coli criterion and free chlorine residual.
- [Compliance rules in SAMSWater](https://njbsoft.com/2019/10/29/compliance-rules-in-samswater/). How utility software alerts and orders resamples.
