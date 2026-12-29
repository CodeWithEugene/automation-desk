# Probation review reminders with decision deadlines

Works out each new starter's probation end and the last safe day to decide, chases the manager on a rising scale, and tells HR when a date is about to be missed or has passed.

![Flow of Probation review reminders with decision deadlines: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** hr, probation, bamboohr, reminders, compliance

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/probation-review-reminder/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin probation-review-reminder` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Probation reviews live in a manager's head or a spreadsheet column. The end date arrives while the manager is busy, and only then does someone ask whether the person passed. An extension agreed in a corridor may never be written down. By then there is too little time to give notice, and HR learns about it last.

**Who it helps:** HR generalists, People operations teams, Managers with new starters.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| HR keeps a tracker of end dates by hand | Hire dates are read from the HR system every morning and the dates are calculated |
| The reminder names the end date, when it is too late to act | The reminder names the last day a decision still leaves full notice |
| An extension is agreed but never confirmed in writing | An extension without written confirmation before the old end date does not move the date |
| Missed reviews are found months later | A passed end date opens one ticket and reaches the HR partner every week until it is resolved |

## How it works

**Trigger.** Weekdays at 07:00.

1. **Morning run** (trigger). Starts on weekdays.
2. **Collect records** (fetch). Reads employees and approved leave from BambooHR, and review forms, the reminder log and HR partners from a sheet.
3. **Work out deadlines** (logic). End date, valid extensions, decision deadline and reminder level for each person.
4. **Ask managers** (action). Emails the manager and books a review slot.
5. **Escalate** (action). Emails the HR partner, posts a digest and opens tickets for lapsed or failed probations.
6. **Human decision** (human). The manager records pass, extend or end. HR handles any ending of employment.
7. **Log reminders** (store). Records each reminder so it is sent once.

### Decision rules

- Only active people hired on or after the tracking start date are followed. A missing hire date is reported to HR.
- The end date is the custom field if set, else the hire date plus 6 calendar months, clamped to the end of a short month.
- An extension moves the date only if it names a later date and was confirmed in writing on or before the current end date. Otherwise it is flagged.
- The decision deadline is the end date minus 14 days of notice.
- Reminder from 21 days before the deadline, urgent from 7 days (HR digest), critical after the deadline (HR partner), lapsed after the end date (ticket).
- Each level is sent once. Critical and lapsed repeat every 7 days.
- A recorded pass closes the case. A recorded fail opens one HR ticket and sends nothing to anyone else.
- A mid-probation check-in is asked from 7 days before the midpoint until 14 days after it, if none is recorded.
- More than 20 days of approved leave inside probation is pointed out so an extension can be considered.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `employees` | array of {id, name, department, hireDate, managerEmail, status, endDateOverride} | BambooHR custom report | yes | customProbationEndDate is a custom field you add for anyone with non-standard terms |
| `leave` | array of {employeeId, start, end} | BambooHR time off requests | no | Approved leave only |
| `reviews` | array of {employeeId, stage, outcome, submittedAt, extendedTo, confirmedInWritingOn} | Reviews tab fed by a form | no | stage is midpoint or final; outcome is done, pass, extend or fail |
| `reminders` | array of {key, sentOn} | Reminders tab | no | What earlier runs sent |
| `partners` | array of {department, email} | Partners tab | no | HR partner for each department |
| `settings` | object | Settings | yes | Probation length, notice days and reminder windows |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `managerMails` | array | Gmail | Check-in or decision request |
| `bookings` | array | Google Calendar | A review slot when the first decision reminder goes out |
| `escalations` | array | HR partner by email | Decision date or end date passed |
| `tickets` | array | Jira | Lapsed dates and failed probations |
| `hrText` | text or null | Slack |  |
| `logRows` | array | Reminders tab |  |

### Example

recorded morning: every level at once.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T07:00:00.000Z",
  "employees": [
    {
      "id": "101",
      "name": "Amina Otieno",
      "department": "Engineering",
      "hireDate": "2026-07-15",
      "managerEmail": "lead@example.com",
      "status": "Active",
      "endDateOverride": null
    },
    {
      "id": "102",
      "name": "Brian Kiptoo",
      "department": "Sales",
      "hireDate": "2026-07-01",
      "managerEmail": "sam@example.com",
      "status": "Active",
      "endDateOverride": null
    },
    {
      "id": "103",
      "name": "Chipo Banda",
      "department": "Engineering",
      "hireDate": "2026-07-25",
      "managerEmail": "lead@example.com",
      "status": "Active",
      "endDateOverride": null
    },
    {
      "id": "104",
      "name": "Dev Patel",
      "department": "Engineering",
      "hireDate": "2026-10-01",
      "managerEmail": "lead@example.com",
      "status": "Active",
      "endDateOverride": null
    },
    {
      "id": "105",
      "name": "Esi Mensah",
      "department": "Engineering",
      "hireDate": "2026-06-01",
      "managerEmail": "lead@example.com",
      "status": "Active",
      "endDateOverride": null
    },
    {
      "id": "106",
      "name": "Farid Noor",
      "department": "Engineering",
      "hireDate": "2026-07-10",
      "managerEmail": "lead@example.com",
      "status": "Active",
      "endDateOverride": null
    },
    {
      "id": "107",
      "name": "Grace Wanjiru",
      "department": "Engineering",
      "hireDate": "2026-07-01",
      "managerEmail": "lead@example.com",
      "status": "Inactive",
      "endDateOverride": null
    }
  ],
  "leave": [
    {
      "employeeId": "103",
... 34 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "today": "2026-12-29",
  "managerMails": [
    {
      "employeeId": "101",
      "to": "lead@example.com",
      "subject": "Probation decision: Amina Otieno (urgent)",
      "text": "Amina Otieno's probation ends on 2027-01-15. Record your decision (pass, extend or end) by 2027-01-01; later than that leaves less than 14 days' notice. An extension must be confirmed to Amina Otieno in writing before 2027-01-15.\n\nReview form: https://forms.example.com/probation"
    },
    {
      "employeeId": "102",
      "to": "sam@example.com",
      "subject": "Probation decision: Brian Kiptoo (critical)",
      "text": "Brian Kiptoo's probation ends on 2027-01-01. Record your decision (pass, extend or end) by 2026-12-18; later than that leaves less than 14 days' notice. An extension must be confirmed to Brian Kiptoo in writing before 2027-01-01. The decision date has passed and HR has been told.\n\nReview form: https://forms.example.com/probation"
    },
    {
      "employeeId": "103",
      "to": "lead@example.com",
      "subject": "Probation decision: Chipo Banda (remind)",
      "text": "Chipo Banda's probation ends on 2027-01-25. Record your decision (pass, extend or end) by 2027-01-11; later than that leaves less than 14 days' notice. An extension must be confirmed to Chipo Banda in writing before 2027-01-25.\n\nReview form: https://forms.example.com/probation"
    },
    {
      "employeeId": "104",
      "to": "lead@example.com",
      "subject": "Probation check-in: Dev Patel (checkin)",
      "text": "Please hold a mid-probation check-in with Dev Patel around 2026-12-31 and record it in the review form.\n\nReview form: https://forms.example.com/probation"
    }
  ],
  "bookings": [
    {
      "employeeId": "103",
      "date": "2027-01-04",
      "attendee": "lead@example.com",
      "summary": "Probation review: Chipo Banda",
      "description": "Decision due 2027-01-11. Probation ends 2027-01-25."
    }
  ],
  "escalations": [
    {
      "employeeId": "102",
      "to": "hr-sales@example.com",
      "subject": "Probation critical: Brian Kiptoo",
      "text": "CRITICAL: Brian Kiptoo (Sales), probation ends 2027-01-01, decision due 2026-12-18.\n\nPlease reach the manager today."
    },
    {
      "employeeId": "105",
      "to": "hr-lead@example.com",
      "subject": "Probation lapsed: Esi Mensah",
      "text": "LAPSED: Esi Mensah (Engineering), probation ends 2026-12-01, decision due 2026-11-17.\n\nThe end date has passed with no recorded outcome. Do not assume either a pass or a fail: check the contract and take advice."
    }
... 56 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Reviews (employeeId, stage, outcome, submittedAt, extendedTo, confirmedInWritingOn), Reminders (key, employeeId, stage, level, sentOn) and Partners (department, email).
2. Point a review form at the Reviews tab, using plain dates (YYYY-MM-DD).
3. Add a BambooHR API key, then connect Gmail, Google Calendar, Slack and Jira.
4. Set probation length, notice days and the tracking start date in Settings to match your contracts.

### n8n

The workflow has 23 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday morning | scheduleTrigger | no |
| Settings | set | no |
| Read the clock | code | no |
| Read employees | httpRequest | yes |
| Read approved leave | httpRequest | yes |
| Read review forms | googleSheets | yes |
| Read reminder log | googleSheets | yes |
| Read HR partners | googleSheets | yes |
| Wait for records | merge | no |
| Build input | code | no |
| Review deadlines | code (logic.js) | no |
| One per manager mail | splitOut | no |
| Email manager | gmail | yes |
| One per review slot | splitOut | no |
| Book review slot | googleCalendar | yes |
| One per escalation | splitOut | no |
| Email HR partner | gmail | yes |
| One per HR ticket | splitOut | no |
| Open HR ticket | jira | yes |
| Anything for HR? | if | no |
| Post HR digest | slack | yes |
| One per log row | splitOut | no |
| Log reminders | googleSheets | yes |

</details>

### Python and Rust

Set `BAMBOOHR_API_KEY`, `BAMBOOHR_PASSWORD`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ABSENCE_FLAG_DAYS`, `BAMBOO_DOMAIN`, `CALENDAR_ID`, `HR_CHANNEL`, `HR_LEAD`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MIDPOINT_LEAD_DAYS`, `NOTICE_DAYS`, `PROBATION_MONTHS`, `REMIND_DAYS`, `REPEAT_DAYS`, `REVIEW_FORM_URL`, `SHEET_ID`, `TRACK_HIRES_FROM`, `URGENT_DAYS`.

```bash
python3 automations/people-hr/probation-review-reminder/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin probation-review-reminder -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/probation-review-reminder` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Morning run | Scheduler | Schedule by Zapier |
| Collect records | BambooHR, Google Sheets | BambooHR, Google Sheets |
| Work out deadlines | HTTP to serve.py | Webhooks to serve.py |
| Ask managers | Gmail, Google Calendar | Gmail, Google Calendar |
| Escalate | Gmail, Slack, Jira | Gmail, Slack, Jira |
| Human decision | Google Forms | Google Forms |
| Log reminders | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| BambooHR or the sheet is unavailable | The run fails and nothing is logged. The next morning sends what is due |
| A manager has left or has no email | The HR digest says the reminder reached nobody, every day until fixed |
| A run fails after some emails went out | The log is written last, so those emails can be sent twice. That is safer than not sending |
| A decision is recorded by email instead of the form | The flow does not see it and keeps escalating until the row is added |

**Running it twice.** Each reminder has a key of employee, stage, end date and level. A new end date after a valid extension starts a fresh cycle.

**Security and privacy.** Probation outcomes are personal data. Limit the sheet to HR, and give the BambooHR key a user who can see only these fields.

**Limits.** The dates and notice period are your policy, not legal advice. It counts calendar days, not working days, and does not know contract clauses. BambooHR marks the custom report endpoint for replacement by Datasets.

## Measure it

- Share of decisions recorded before the deadline
- Lapsed probations per quarter
- Days between final reminder and decision

## Sources

- [Acas: extending probation periods](https://www.acas.org.uk/probation-periods/extension). An extension must be confirmed before the original period ends and told in writing.
- [Acas: dismissal during probation](https://www.acas.org.uk/probation-periods/dismissal). Fair procedure and notice still apply, which is why the flow never acts on a fail.
- [BambooHR: request a custom report](https://documentation.bamboohr.com/reference/request-custom-report). Request body and the deprecation notice.
- [BambooHR: list time off requests](https://documentation.bamboohr.com/reference/list-time-off-requests). start, end and status parameters.
