# Field survey quality checks

Checks every new KoboToolbox interview each evening for duplicates, wrong places, impossible answers and copied forms, puts the bad ones on hold, asks the enumerators, and proposes the clean ones for approval.

![Flow of Field survey quality checks: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** field-survey, data-quality, kobotoolbox, gps, monitoring

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/field-survey-qa/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin field-survey-qa` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Survey errors are cheap to fix on the same day and nearly impossible to fix a month later, when the team has left the village. Still, most teams look at the data for the first time after the fieldwork. Then two interviews share a household ID, a point lies in the next district, and an hour of questions was answered in eight minutes.

**Who it helps:** Survey and M&E managers, Field supervisors, Water, health and research programmes that use KoboToolbox.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A data manager exports the forms and checks them by hand once a week | Every new interview is checked the same evening, while the team is still nearby |
| Fixed limits flag half the sample in one survey and nothing in the next | Duration and numbers are compared with the median of this survey, besides fixed limits for impossible values |
| Questions to enumerators are spread over chat messages | Each enumerator gets one email with all questions, and unanswered ones are listed after 3 days |
| Supervisors choose the back-checks that are easy to reach | The sample is drawn from the form ID, a tenth for each enumerator and at least one |

## How it works

**Trigger.** Every evening at 19:00 in the time zone of the n8n instance, after the phones have sent their forms.

1. **Fetch submissions** (trigger). Reads the latest 1000 submissions with their validation status.
2. **Read plan and history** (fetch). Reads clusters, enumerators, earlier decisions and back-check results.
3. **Check each interview** (logic). Checks IDs, copied answers, place, GPS accuracy, duration, time of day, overlaps and unusual numbers.
4. **Grade the findings** (decision). A serious finding or two minor ones mean hold. One minor finding means a question to the enumerator.
5. **Set on hold** (action). One bulk call marks the interviews in KoboToolbox. Nothing is changed or deleted in the answers.
6. **Record the decisions** (store). Writes one row for each interview after the hold has worked.
7. **Ask the enumerators** (action). Sends each person one list with the reasons in plain words.
8. **Draw back-checks** (logic). Draws clean interviews by a number computed from the form ID, so nobody can choose them.
9. **Inform the team** (action). Posts counts and progress for each cluster. Sends patterns and old questions to the manager.
10. **Approve the clean ones** (human). A supervisor says yes to the list. Then one bulk call approves it in KoboToolbox.

### Decision rules

- Serious: the household ID is empty or used twice, the cluster is not in the plan, the point is 0, 0 or clearly outside the cluster, or 9 of 10 chosen answers equal another household of the same enumerator.
- A point is outside only if it is further away than the cluster radius plus its own GPS accuracy.
- Minor: no GPS point, accuracy above 25 m, two other households within 15 m, a very short interview, a start before 06:00 or from 20:00, two interviews at the same time, and an empty, impossible or unusual number.
- An interview is very short below 10 minutes or below half the median of the survey.
- A number is unusual if its modified z-score is above 3.5. This uses the median, so a few wrong values do not hide each other. It starts after 20 values.
- An edited form gets a new uuid in KoboToolbox and is checked again from the start.
- The manager hears about an enumerator if at least 5 interviews came in and 40% or more were flagged. The text asks for a talk and does not accuse.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `submissions` | array of {id, uuid, enumerator, household, cluster, start, end, gps, numbers, answers, status} | KoboToolbox API | yes | The latest 1000 submissions. Approved ones are used for comparison |
| `clusters` | array of {id, lat, lon, radiusM, target} | Google Sheets | yes | Planned places with their centre and radius |
| `enumerators` | array of {code, name, email} | Google Sheets | yes | The code is the answer in the form |
| `log` | array of {submissionId, uuid, enumerator, status, loggedAt} | Checks tab | no | What earlier runs decided |
| `backchecks` | array of {submissionId, uuid, result} | Backchecks tab | no | A supervisor writes ok or mismatch |
| `settings` | object | Settings | yes | Form field names and all limits |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `holdIds and approveIds` | arrays of numbers | KoboToolbox validation status | On hold is set at once. Approved is set only after a yes |
| `rows` | array of {submissionId, uuid, status, reasons} | Checks tab | Status is hold, query, backcheck or clean |
| `messages` | array of {to, subject, text} | Gmail | One email for each enumerator |
| `backchecks` | array of {submissionId, enumerator, household, cluster} | Backchecks tab | Interviews to repeat |
| `summary and managerText` | text | Slack and Gmail | Counts go to the team. Patterns by person go only to the manager |

### Example

recorded run: ten new interviews, a failed back-check and an old question.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-11T16:00:00.000Z",
  "submissions": [
    {
      "id": 101,
      "uuid": "uuid-101",
      "enumerator": "E1",
      "household": "H-001",
      "cluster": "K1",
      "start": "2026-03-04T08:10:00.000+03:00",
      "end": "2026-03-04T08:54:00.000+03:00",
      "gps": {
        "lat": -0.295,
        "lon": 36.103,
        "accuracy": 5.0
      },
      "numbers": {
        "members": 6,
        "water_minutes": 40,
        "litres_day": 100
      },
      "answers": [
        "6",
        "well",
        "40",
        "100",
        "no",
        "pit",
        "yes",
        "soap",
        "tile",
        "none"
      ],
      "status": "approved"
    },
    {
      "id": 102,
      "uuid": "uuid-102",
      "enumerator": "E1",
      "household": "H-002",
      "cluster": "K1",
      "start": "2026-03-04T10:10:00.000+03:00",
      "end": "2026-03-04T10:46:00.000+03:00",
      "gps": {
        "lat": -0.3,
        "lon": 36.104,
        "accuracy": 6.0
      },
      "numbers": {
        "members": 4,
        "water_minutes": 20,
        "litres_day": 60
      },
      "answers": [
        "4",
        "river",
        "20",
        "60",
        "yes",
        "slab",
        "no",
        "water",
        "tile",
        "aid"
      ],
      "status": "approved"
    },
    {
      "id": 103,
      "uuid": "uuid-103",
... 1039 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "rows": [
    {
      "submissionId": 117,
      "uuid": "uuid-117",
      "enumerator": "E2",
      "household": "H-017",
      "status": "hold",
      "reasons": "the back-check did not match",
      "loggedAt": "2026-03-11T16:00:00.000Z"
    },
    {
      "submissionId": 120,
      "uuid": "uuid-120",
      "enumerator": "E1",
      "household": "H-020",
      "status": "query",
      "reasons": "members is 45 (possible: 1 to 30)",
      "loggedAt": "2026-03-11T16:00:00.000Z"
    },
    {
      "submissionId": 121,
      "uuid": "uuid-121",
      "enumerator": "E1",
      "household": "H-003",
      "status": "hold",
      "reasons": "household H-003 was also submitted as 103",
      "loggedAt": "2026-03-11T16:00:00.000Z"
    },
    {
      "submissionId": 122,
      "uuid": "uuid-122",
      "enumerator": "E2",
      "household": "H-022",
      "status": "hold",
      "reasons": "the GPS point is 5.6 km or more from the centre of cluster K2 (radius 2 km)",
      "loggedAt": "2026-03-11T16:00:00.000Z"
    },
    {
      "submissionId": 123,
      "uuid": "uuid-123",
      "enumerator": "E2",
      "household": "H-023",
      "status": "query",
      "reasons": "GPS accuracy is 60 m (limit 25 m)",
      "loggedAt": "2026-03-11T16:00:00.000Z"
    },
    {
      "submissionId": 124,
      "uuid": "uuid-124",
... 104 more lines in cases.json
```

</details>

## Set it up

1. In KoboToolbox create an account with permission to view and validate submissions. Store its API token as a header credential: name Authorization, value Token followed by the token.
2. Copy the asset UID from the project URL. If you use the EU server or your own, change koboUrl.
3. The form needs start and end, an enumerator code, a household ID, a cluster and a GPS question outside a group. If fields are in a group, write the full name such as home/household_id in Settings.
4. Choose about ten questions whose answers differ between households for the copy check, and set possible ranges for your number questions.
5. Create a Google Sheet with the tabs Clusters: id, name, latitude, longitude, radiusM, target. Enumerators: code, name, email. Checks: submissionId, uuid, enumerator, household, status, reasons, loggedAt. Backchecks: submissionId, uuid, enumerator, household, cluster, drawnAt, result. Runs: runAt, submissions, checked, onHold, queries, backchecks, readyToApprove.
6. Run it on the pilot data first and look at every flag. Change the limits before the main survey starts.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every evening | scheduleTrigger | no |
| Settings | set | no |
| Fetch submissions | httpRequest | yes |
| Read clusters | googleSheets | yes |
| Read enumerators | googleSheets | yes |
| Read check log | googleSheets | yes |
| Read back-check results | googleSheets | yes |
| Wait for the sheets | merge | no |
| Build input | code | no |
| Check interviews | code (logic.js) | no |
| Any to hold? | if | no |
| Set on hold | httpRequest | yes |
| One row per decision | code | no |
| Append to check log | googleSheets | yes |
| One item per enumerator | splitOut | no |
| Email the enumerator | gmail | yes |
| One item per back-check | splitOut | no |
| Queue the back-check | googleSheets | yes |
| Post the summary | slack | yes |
| Anything for the manager? | if | no |
| Email the survey manager | gmail | yes |
| Log the run | googleSheets | yes |
| Any to approve? | if | no |
| Ask the supervisor | slack | yes |
| Approved? | if | no |
| Approve in KoboToolbox | httpRequest | yes |
| Say it is approved | slack | yes |
| Say nothing was approved | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `KOBO_AUTH`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `FIELDS`, `KOBO_ASSET_UID`, `KOBO_URL`, `RULES`, `SHEET_ID`, `SURVEY_MANAGER`, `TEAM_CHANNEL`.

```bash
python3 automations/water-gis-climate/field-survey-qa/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin field-survey-qa -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/field-survey-qa` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Fetch submissions | Scheduler and HTTP | Schedule and Webhooks by Zapier |
| Read plan and history | Google Sheets | Google Sheets |
| Check each interview | HTTP to serve.py | Webhooks to serve.py |
| Grade the findings | Router | Paths |
| Set on hold | HTTP | Webhooks by Zapier |
| Record the decisions | Google Sheets | Google Sheets |
| Ask the enumerators | Gmail | Gmail |
| Draw back-checks | HTTP to serve.py | Webhooks to serve.py |
| Inform the team | Slack, Gmail | Slack, Gmail |
| Approve the clean ones | Slack, HTTP | Slack, Webhooks by Zapier |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| KoboToolbox does not answer | The run stops before anything is written. The next run finds the same new interviews |
| The hold call fails | The decisions are not logged, so the check is repeated the next evening. The emails of that evening may be sent twice |
| The list for a bulk call is empty | The call is skipped. In KoboToolbox a call without a selection can mean every submission |
| The survey has more than 1000 submissions | The summary says that older ones were not compared. Raise the coverage with paging before you rely on the duplicate check |
| A good interview is flagged, for example in a block of flats | Hold is only a mark. A supervisor sets the status in KoboToolbox, and the flow leaves approved and not approved forms alone |
| The supervisor does not answer | The same interviews are proposed again the next evening |

**Running it twice.** The Checks tab holds the submission ID and uuid of every decision. A form is checked once for each uuid, and a second run sends no second question. Approval is proposed again until somebody sets a status.

**Security and privacy.** Answers stay in KoboToolbox and in the memory of the run. The sheet holds household IDs, enumerator codes and reasons, and a reason can contain one answer. Limit who can open the sheet, use a KoboToolbox account that may only view and validate, and tell enumerators which checks run.

**Limits.** The checks find signs, not proof. Similar answers are normal in a village where everybody uses the same well: Pew Research showed that a fixed match limit gives false alarms, so choose questions that differ between households. The limits are starting values and not a standard. Repeating groups, photos and audio are not checked. Only a back-check shows whether an interview took place.

## Measure it

- Share of interviews on hold by week
- Days from question to answer
- Share of back-checks that match
- Interviews approved against the target

## Sources

- [KoboToolbox API schema](https://kf.kobotoolbox.org/api/v2/schema/?format=json). Data list, record fields, paging, bulk validation status and token header.
- [J-PAL: data quality checks](https://www.povertyactionlab.org/resource/data-quality-checks). Checks during fieldwork, and back-checks of at least 10% of respondents with one or more for each enumerator.
- [IPA: high frequency checks](https://data.poverty-action.org/data-quality/high-frequency-checks.html). How survey teams do this today with daily scripts: duplicates, outliers and enumerator performance.
- [KoboToolbox: collecting GPS locations](https://support.kobotoolbox.org/collect_gps.html). A point is latitude, longitude, altitude and accuracy. About 5 m is a practical target.
- [NIST: detection of outliers](https://www.itl.nist.gov/div898/handbook/eda/section3/eda35h.htm). Modified z-score and the limit of 3.5.
- [Pew Research: detecting data falsification](https://www.pewresearch.org/global/2016/02/23/evaluating-a-new-proposal-for-detecting-data-falsification-in-surveys-2/). Why a high share of equal answers is not proof of a made-up interview.
