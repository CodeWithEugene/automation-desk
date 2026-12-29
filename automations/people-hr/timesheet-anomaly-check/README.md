# Weekly timesheet anomaly check before payroll

Checks last week's time entries for overlaps, very long days, missing breaks, unapproved overtime and gaps, asks the employee to fix them and lets payroll decide what to release.

![Flow of Weekly timesheet anomaly check before payroll: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** timesheets, payroll, harvest, overtime, compliance

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/timesheet-anomaly-check/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin timesheet-anomaly-check` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Payroll closes on a fixed day and somebody scans a week of time entries by eye. A running timer, a doubled entry or unplanned overtime is found after people are paid, and correcting it then is slower and more awkward.

**Who it helps:** Payroll administrators, Team managers, Agencies that bill by the hour.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Entries are scanned by eye on payroll day | Every person is checked with the same rules on Monday |
| Payroll chases people about their own mistakes | Each person gets their own points to fix or explain |
| Overtime is noticed on the invoice | Hours above 40 are compared with approvals |
| One questionable sheet delays everyone | Clean sheets can be released while serious ones are reviewed |

## How it works

**Trigger.** Mondays at 08:00 for the last complete Monday to Sunday week.

1. **Monday schedule** (trigger). Picks the last complete week.
2. **Gather** (fetch). Harvest entries, people, leave, overtime approvals, holidays and past results.
3. **Stop repeats** (decision). A week already in the log is not checked again.
4. **Find anomalies** (logic). Applies the rules below to each person.
5. **Ask the employee** (action). Lists the points for that person only.
6. **Tell managers and HR** (action). One digest per manager; repeat problems go to HR.
7. **Log** (store). One row per person and week.
8. **Payroll releases** (human). Payroll approves the clean list or takes over.

### Decision rules

- Serious: a running timer, two entries covering the same time, more than 12 hours in a day, or overtime above what was approved. These are held for review.
- Ask the employee: no time on a working day (35 hours a week or more), time on a leave day, a duplicate entry, or more than 5 hours without a 30 minute break where that rule applies.
- Note only: weekend or holiday work, a week identical to the one before (5 entries or more), or 3 or more entries added over 3 days late.
- Overtime is hours above 40 in the week, for non-exempt people.
- Serious findings this week and in 2 of the 3 before go to HR.
- A second page from Harvest or an empty employee list blocks the check.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `employees` | array | Employees tab | yes | userId in Harvest, weeklyHours, exempt, mealRule, manager |
| `entries` | array | Harvest time entries | yes | Two weeks, to compare with the week before |
| `leave and holidays` | array | LeaveDays tab and Nager.Date | yes |  |
| `overtime` | array of {userId, weekStart, hours} | Overtime tab | no | Approved in advance |
| `history` | array | Checks tab | no | Earlier weeks' worst severity |
| `settings` | object | Settings | yes | Daily 12 h, weekly 40 h, break after 5 h, 30 minute break, 3 days late |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `people` | array | Route, hours and findings per person |  |
| `asks` | array | Email to the employee |  |
| `managerDigests` | array | Slack |  |
| `ready and held` | array of names | Payroll |  |
| `logRows` | array | Google Sheet |  |

### Example

A long day with no break and unapproved overtime.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T08:00:00.000Z",
  "week": {
    "start": "2026-12-21",
    "end": "2026-12-27"
  },
  "done": false,
  "truncated": false,
  "employees": [
    {
      "userId": "11",
      "name": "Ana Silva",
      "email": "ana@example.com",
      "managerSlack": "@maria",
      "weeklyHours": 40,
      "exempt": false,
      "mealRule": true
    },
    {
      "userId": "12",
      "name": "Ben Hart",
      "email": "ben@example.com",
      "managerSlack": "@maria",
      "weeklyHours": 40,
      "exempt": false,
      "mealRule": true
    }
  ],
  "entries": [
    {
      "userId": "11",
      "date": "2026-12-21",
      "hours": 4,
      "started": "9:00am",
      "ended": "1:00pm",
      "project": "Atlas",
      "notes": "",
      "running": false,
      "createdAt": "2026-12-21T18:00:00Z"
    },
    {
      "userId": "11",
      "date": "2026-12-21",
      "hours": 4,
      "started": "1:30pm",
      "ended": "5:30pm",
      "project": "Atlas",
      "notes": "",
      "running": false,
      "createdAt": "2026-12-21T18:00:00Z"
    },
    {
      "userId": "11",
      "date": "2026-12-22",
      "hours": 4,
      "started": "9:00am",
      "ended": "1:00pm",
      "project": "Atlas",
      "notes": "",
      "running": false,
      "createdAt": "2026-12-22T18:00:00Z"
    },
    {
      "userId": "11",
      "date": "2026-12-22",
      "hours": 4,
      "started": "1:30pm",
      "ended": "5:30pm",
      "project": "Atlas",
      "notes": "",
... 150 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "weekStart": "2026-12-21",
  "weekEnd": "2026-12-27",
  "people": [
    {
      "userId": "11",
      "name": "Ana Silva",
      "email": "ana@example.com",
      "managerSlack": "@maria",
      "route": "clean",
      "hours": 32,
      "overtime": 0,
      "findings": []
    },
    {
      "userId": "12",
      "name": "Ben Hart",
      "email": "ben@example.com",
      "managerSlack": "@maria",
      "route": "review",
      "hours": 41,
      "overtime": 1,
      "findings": [
        {
          "severity": "high",
          "code": "long_day",
          "date": "2026-12-21",
          "detail": "14 hours in one day, above 12"
        },
        {
          "severity": "high",
          "code": "unapproved_overtime",
          "date": "",
          "detail": "1 overtime hours, 0 approved"
        },
        {
          "severity": "medium",
          "code": "no_meal_break",
          "date": "",
          "detail": "2 day(s) with more than 5 hours without a 30 minute break"
        }
      ]
    }
  ],
  "asks": [
    {
      "email": "ben@example.com",
      "subject": "Please check your timesheet for 2026-12-21",
      "text": "Hello Ben Hart,\n\nPlease look at these points in your time for 2026-12-21 to 2026-12-27:\n- 2026-12-21: 14 hours in one day, above 12\n- 1 overtime hours, 0 approved\n- 2 day(s) with more than 5 hours without a 30 minute break\n\nCorrect the entries, or reply to say why they are right. Nothing has been changed, and hours you worked will be paid."
    }
... 37 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Employees (userId, name, email, managerSlack, weeklyHours, exempt, mealRule), LeaveDays (userId, date), Overtime (userId, weekStart, hours) and Checks (weekStart, userId, severity, codes, hours).
2. Create a Harvest personal access token and put the account ID and a contact User-Agent in Settings.
3. Set channels and the payroll address, and connect Harvest, Google Sheets, Slack and Gmail.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Choose week | code | no |
| Read weekly log | googleSheets | yes |
| Read employees | googleSheets | yes |
| Read approved leave | googleSheets | yes |
| Read overtime approvals | googleSheets | yes |
| Fetch time entries | httpRequest | yes |
| Fetch public holidays | httpRequest | yes |
| Wait for reads | merge | no |
| Build input | code | no |
| Week already checked? | if | no |
| Say it was checked | slack | yes |
| Find anomalies | code (logic.js) | no |
| Could run? | if | no |
| Report blocked check | slack | yes |
| One email per person | splitOut | no |
| Ask to check entries | gmail | yes |
| One digest per manager | splitOut | no |
| Send manager digest | slack | yes |
| Repeated problems? | if | no |
| Tell HR about repeats | slack | yes |
| One row per person | splitOut | no |
| Append weekly log | googleSheets | yes |
| Ask payroll to release | slack | yes |
| Release approved? | if | no |
| Email payroll list | gmail | yes |
| Say payroll is not released | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `HARVEST_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `COUNTRY`, `HARVEST_ACCOUNT_ID`, `HARVEST_USER_AGENT`, `HR_CHANNEL`, `PAYROLL_CHANNEL`, `PAYROLL_EMAIL`, `SHEET_ID`, `dailyMax`, `lateDays`, `mealAfterHours`, `mealMinutes`, `weeklyLimit`.

```bash
python3 automations/people-hr/timesheet-anomaly-check/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin timesheet-anomaly-check -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/timesheet-anomaly-check` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Monday schedule | Scheduler | Schedule by Zapier |
| Gather | HTTP and Google Sheets | Webhooks and Google Sheets |
| Stop repeats | Router | Filter |
| Find anomalies | HTTP to serve.py | Webhooks to serve.py |
| Ask the employee | Gmail | Gmail |
| Tell managers and HR | Slack | Slack |
| Log | Google Sheets | Google Sheets |
| Payroll releases | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Entries have no start and end times | Overlap and break checks are skipped for them; the other rules still apply |
| More than 2000 entries in two weeks | The check stops and says so. Add paging before using it at that size |
| A flag is wrong | The person replies with the reason; nothing was changed |
| Payroll does not answer within a day | A message says the list was not released |

**Running it twice.** The log is read first. A week with any row is not checked again, so people are not emailed twice. A run that fails before the log is written repeats from the start.

**Security and privacy.** Time and leave data is personal. Each employee sees only their own points; managers see their own team.

**Limits.** The flow never edits or deletes time and never decides pay. Hours actually worked generally have to be paid even when unapproved. The 40 hour weekly rule is the US federal one; daily overtime and break rules differ by state and country, and the 5 hour break rule here follows California. Set mealRule per person. Night shifts that cross midnight are not paired.

## Measure it

- Corrections after payroll
- People asked per week
- Share released without review
- Repeat findings

## Sources

- [Harvest API: time entries](https://help.getharvest.com/api-v2/timesheets-api/timesheets/time-entries/). from, to, per_page and the entry fields.
- [US DOL fact sheet 23: FLSA overtime](https://www.dol.gov/agencies/whd/fact-sheets/23-flsa-overtime-pay). Over 40 hours in a fixed workweek.
- [California DIR: meal periods](https://www.dir.ca.gov/dlse/faq_mealperiods.htm). A meal period once work exceeds five hours.
