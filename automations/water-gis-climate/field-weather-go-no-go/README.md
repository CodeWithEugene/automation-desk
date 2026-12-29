# Weather go or no-go for field crews

Checks every planned outdoor job against its own weather limits in two forecasts, tells crews to go, wait or hold, and asks a dispatcher before it moves a job to a better slot.

![Flow of Weather go or no-go for field crews: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** weather, field-crews, scheduling, safety, open-meteo

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/field-weather-go-no-go/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin field-weather-go-no-go` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A crew lead looks at a weather app at 06:00, sees a rain icon, and guesses. The icon does not know that a basket lift is limited by gusts, that paint needs dry hours after the work ends, or that concrete minds rain and cold but not wind. One forecast is treated as certain, although another may say the opposite. Crews travel to jobs that cannot run, or stay home on days that would have worked, and the concrete truck arrives anyway.

**Who it helps:** Utility and line crews, Building contractors, Survey and inspection teams, Facility maintenance.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The same rain icon decides painting, lifting and concrete work | Each task has its own limits for gusts, rain, heat, cold, dew and drying time, checked hour by hour |
| One forecast app is taken as fact | Two weather models must agree. If they do not, the crew is told to wait for the early check |
| A no-go means a round of calls to find another day | The nearest clear slot is found around weekends and the crew's other jobs, ready to approve |
| The crew hears of the change but the supplier does not | An approved change updates the job, the crew and the booked delivery together |

## How it works

**Trigger.** 05:00 and 16:00 every day. The afternoon run plans the next day. The early run settles jobs that were still open.

1. **Read the jobs** (trigger). Twice a day. Reads jobs of the next two days with task limits, earlier messages and the crew's other dates.
2. **Set broken rows aside** (decision). A job without coordinates, email or sensible hours is reported to the office and does not stop the others.
3. **Fetch two forecasts** (fetch). Asks Open-Meteo for the ECMWF and ICON models for all sites in one request.
4. **Test every hour** (logic). Compares each working hour, and the drying hours after it, with the limits of the task in both models.
5. **Find a better slot** (logic). Looks for the clear start nearest to the plan on the same day, then on later work days when the crew is free.
6. **Tell the crews** (action). Emails a go or a wait. A crew that was told to go gets a text message to hold as soon as the call changes.
7. **Ask the dispatcher** (human). Shows every proposed change with its reasons in one message. Keeping the plan is always possible.
8. **Carry out the change** (action). Moves the job if it has not moved in the meantime, then emails the crew and the supplier.
9. **Keep the record** (store). Stores every call with its reasons, who was told and what the dispatcher answered.

### Decision rules

- A job is clear only if every working hour is inside every limit in both forecasts. A value exactly at the limit passes.
- Open-Meteo stamps gusts and rain at the end of the hour they cover, so the work from 08:00 to 09:00 is judged by the value stamped 09:00. Temperatures and weather codes are judged at both ends of the hour.
- Rain above the task's limit during the drying hours after the job counts as a failure too.
- Thunder in either end of a working hour is always a failure, whatever the task.
- If one forecast is clear and the other is not, the crew waits. From 14 hours before the start the cautious forecast wins.
- The new slot is the clear start nearest to the planned hour on the same day, with at least 2 hours of notice. Otherwise it is the next work day when the crew has no other job. If there is none within 5 days the job goes on hold.
- A crew gets a message only if the call differs from the last one it received for the same plan. A refused change is not proposed again unless the new slot is different.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `jobs` | array of {id, crew, site, task, date, hour, durationHours, earliest, latest, limits, lastTold, refused, crewBusy, localNow, models} | Postgres and Open-Meteo | yes | Hours are local. Each model holds 120 hourly values from local midnight today |
| `jobs.limits` | {maxGustMs, maxRainMm, minTempC, maxFeelsC, minDewSpreadC, dryHoursAfter} or null | task_limits table | no | A blank limit is not checked. A task without limits goes to a person |
| `settings` | {finalHours, noticeHours, workDays} | Settings | yes | Forecasts may disagree until 14 hours before the start. A new start needs 2 hours of notice. Day 0 is Sunday |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `calls` | array of {jobId, route, outcome, toDate, toHour, safety, hold, reasons, subject, text, sms} | Gmail, Twilio and Postgres | Outcome is go, watch, move, postpone or check |
| `question` | text | Dispatcher in Slack | All proposed changes with their reasons |
| `board` | text | Slack | One line for each job |

### Example

recorded run: one go, one wait, one move and one postponement.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T13:00:00.000Z",
  "jobs": [
    {
      "id": "JOB-101",
      "crew": "Line crew A",
      "crewEmail": "crew-a@example.com",
      "crewPhone": "+254700000101",
      "supplierEmail": "",
      "site": "Nakuru substation",
      "task": "Basket lift",
      "date": "2026-03-11",
      "hour": 8,
      "durationHours": 4,
      "earliest": 7,
      "latest": 18,
      "limits": {
        "maxGustMs": 8.9,
        "maxRainMm": 2,
        "minTempC": null,
        "maxFeelsC": 35,
        "minDewSpreadC": null,
        "dryHoursAfter": 0
      },
      "lastTold": null,
      "refused": null,
      "crewBusy": [],
      "localNow": "2026-03-10T16:00",
      "models": [
        {
          "name": "ECMWF",
          "gust": [
            2.1,
            2.1,
            2.1,
            2.1,
            2.1,
            2.1,
            2.1,
            2.8,
            3.4,
            4.0,
            4.6,
            5.2,
            5.8,
            6.3,
            6.5,
            6.2,
            5.4,
            4.2,
            3.0,
            2.2,
            2.2,
            2.2,
            2.2,
            2.2,
            2.1,
            2.1,
            2.1,
            2.1,
            2.1,
            2.1,
            2.1,
            2.8,
            3.4,
            4.0,
            4.6,
            5.2,
            5.8,
            6.3,
... 5944 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "calls": [
    {
      "jobId": "JOB-101",
      "crew": "Line crew A",
      "crewEmail": "crew-a@example.com",
      "crewPhone": "+254700000101",
      "supplierEmail": "",
      "site": "Nakuru substation",
      "task": "Basket lift",
      "route": "go",
      "outcome": "go",
      "date": "2026-03-11",
      "hour": 8,
      "toDate": "2026-03-11",
      "toHour": 8,
      "safety": false,
      "hold": false,
      "reasons": [],
      "subject": "Go: Basket lift at Nakuru substation, 2026-03-11 08:00",
      "text": "Hello Line crew A,\n\nBoth forecasts are clear for Basket lift at Nakuru substation on 2026-03-11 08:00 to 12:00.\nHighest gust 5.8 m/s, total rain 0 mm in the worse forecast.\n\nThis is a forecast, not a measurement. Stop if conditions on site pass your limits, and for 30 minutes after any thunder.",
      "board": "GO Basket lift at Nakuru substation, 2026-03-11 08:00",
      "sms": "",
      "supplierText": ""
    },
    {
      "jobId": "JOB-103",
      "crew": "Civils crew",
      "crewEmail": "civils@example.com",
      "crewPhone": "+254700000103",
      "supplierEmail": "readymix@example.com",
      "site": "Kericho pump house",
      "task": "Concrete pour",
      "route": "change",
      "outcome": "postpone",
      "date": "2026-03-11",
      "hour": 9,
      "toDate": "2026-03-13",
      "toHour": 9,
      "safety": true,
      "hold": false,
      "reasons": [
        "thunder around 13:00, only in ICON",
        "5.1 mm of rain from 12:00 (limit 1 mm an hour), in every forecast",
        "3.2 mm of rain from 15:00, inside the 2 dry hours needed after finishing, in every forecast"
      ],
      "subject": "New time: Concrete pour at Kericho pump house, 2026-03-13 09:00",
      "text": "Hello Civils crew,\n\nConcrete pour at Kericho pump house on 2026-03-11 09:00 is off:\n- thunder around 13:00, only in ICON\n- 5.1 mm of rain from 12:00 (limit 1 mm an hour), in every forecast\n- 3.2 mm of rain from 15:00, inside the 2 dry hours needed after finishing, in every forecast\n\nThe new start is 2026-03-13 09:00. You will get a weather call for it.",
      "board": "CHANGE Concrete pour at Kericho pump house, 2026-03-11 09:00 to 2026-03-13 09:00: thunder around 13:00, only in ICON; 5.1 mm of rain from 12:00 (limit 1 mm an hour), in every forecast; 3.2 mm of rain from 15:00, inside the 2 dry hours needed after finishing, in every forecast",
      "sms": "",
... 57 more lines in cases.json
```

</details>

## Set it up

1. Create the tables. jobs: id, crew, crew_email, crew_phone, supplier_email, site, latitude, longitude, task, work_date date, start_hour, duration_hours, earliest_hour, latest_hour, status. task_limits: task, max_gust_ms, max_rain_mm, min_temp_c, max_feels_c, min_dew_spread_c, dry_hours_after. weather_calls: run_at timestamptz, job_id, outcome, route, for_date text, for_hour int, to_date text, to_hour int, reasons json, told_at timestamptz, answer, with a unique key on (run_at, job_id). weather_runs: run_at, jobs.
2. Fill task_limits from your equipment manuals, product data sheets and safety plan. Set dry_hours_after to 0 where it does not apply. The sample limits only show the format.
3. Connect Postgres, Slack, Gmail and Twilio, and set the office channel and the sender number in Settings.
4. Set the workflow timezone in n8n, so that 05:00 and 16:00 are local.
5. Run it for two weeks next to your current habit and compare the calls with what crews found on site.
6. Open-Meteo is free for non-commercial use. A company needs its paid plan and the customer address of the API.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Twice a day | scheduleTrigger | no |
| Settings | set | no |
| Read planned jobs | postgres | yes |
| Check the rows | code | no |
| Any broken rows? | if | no |
| Report broken rows | slack | yes |
| Any job to check? | if | no |
| Log quiet run | postgres | yes |
| Fetch two forecasts | httpRequest | yes |
| Build input | code | no |
| Make the calls | code (logic.js) | no |
| Save every call | postgres | yes |
| Post the board | slack | yes |
| One item per job | code | no |
| Route by call | switch | no |
| Email go | gmail | yes |
| Email not confirmed | gmail | yes |
| Ask for a manual call | slack | yes |
| Must the crew stop? | if | no |
| Text the crew to hold | twilio | yes |
| Mark as told | postgres | yes |
| Any change to approve? | if | no |
| Ask the dispatcher | slack | yes |
| Record the answer | postgres | yes |
| Change the plan? | if | no |
| Say the plan stands | slack | yes |
| Move the jobs | postgres | yes |
| Keep what moved | code | no |
| Email the new plan | gmail | yes |
| Delivery booked? | if | no |
| Email the supplier | gmail | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` in the environment.
Optional settings: `FINAL_HOURS`, `NOTICE_HOURS`, `OFFICE_CHANNEL`, `SMS_FROM`, `WORK_DAYS`.

```bash
python3 automations/water-gis-climate/field-weather-go-no-go/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin field-weather-go-no-go -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/field-weather-go-no-go` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read the jobs | Scheduler and PostgreSQL | Schedule and PostgreSQL |
| Set broken rows aside | Router | Paths |
| Fetch two forecasts | HTTP | Webhooks by Zapier |
| Test every hour | HTTP to serve.py | Webhooks to serve.py |
| Find a better slot | HTTP to serve.py | Webhooks to serve.py |
| Tell the crews | Gmail and Twilio | Gmail and Twilio |
| Ask the dispatcher | Slack | Slack |
| Carry out the change | PostgreSQL and Gmail | PostgreSQL and Gmail |
| Keep the record | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Both models are wrong | A grid cell is several kilometres wide and does not see a ridge or a local storm. The message says so, and the people on site keep the right to stop |
| The forecast has a gap or the task has no limits | No call is made. The office is asked to decide by hand |
| Open-Meteo does not answer | Three tries, then the run fails and nobody gets a call. Set an error workflow in n8n so that the office knows |
| Nobody answers the change question | The job stays as planned and crews that had a go have already been told to hold. The next run asks again with a fresh forecast |
| Someone clicks an old question | The update matches the date and hour that were on the job when the question was asked. If the job has moved nothing happens |
| An email or text message fails | The run stops and the job is not marked as told. The next run sends the message again |

**Running it twice.** Calls are stored under the run time and the job. Messages depend on the last call that was marked as told, so a repeated run stays quiet. A crash between sending and marking can repeat one message, which is safer than losing it.

**Security and privacy.** Only site coordinates go to Open-Meteo. Crew phone numbers stay in Postgres and Twilio. Give the database user access to jobs, task_limits, weather_calls and weather_runs only.

**Limits.** It supports a decision and does not replace a site risk assessment, an anemometer or the limits in the equipment manual. Gusts are forecast at 10 m above ground, and wind is often stronger at height. The dispatcher answers all changes in a run together. A change of clocks inside the forecast period can shift hours by one. Two jobs moved in the same run for the same crew can land on one day, so read the question before approving.

## Measure it

- Crew trips that ended in a weather stop
- Jobs moved with more than 12 hours of notice
- Go calls that turned into a hold
- Share of changes the dispatcher refuses

## Sources

- [Open-Meteo forecast API](https://open-meteo.com/en/docs). Fields, models, and the rule that gusts and rain describe the preceding hour. The combined request for two models was tried on 29 December 2026.
- [SafeWork NSW: high winds in construction](https://www.safework.nsw.gov.au/hazards-a-z/high-winds-in-construction). There is no single unsafe wind speed. Agree triggers for each activity, check forecasts first and monitor on site.
- [OSHA 1926.1431: hoisting personnel](https://www.osha.gov/laws-regs/regulations/standardnumber/1926/1926.1431). Above 20 mph (8.9 m/s) at the platform, a qualified person must judge whether lifting is safe. Used as the sample gust limit.
- [OSHA and NOAA: lightning safety when working outdoors](https://www.osha.gov/sites/default/files/publications/OSHA3863.pdf). Check forecasts before the work and stay in shelter for 30 minutes after the last thunder.
- [Sherwin-Williams: exterior product application questions](https://www.sherwin-williams.com/painting-contractors/resources/faqs/exterior-product-application-faqs). Most products need at least 4 hours to dry before moisture settles, and must stay above the dew point.
