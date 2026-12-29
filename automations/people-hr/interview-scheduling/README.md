# Panel interview scheduling with a calendar re-check

Picks interviewers by skill and load, finds times that work in every time zone, asks the recruiter, checks the calendars again and only then sends the invitation.

![Flow of Panel interview scheduling with a calendar re-check: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** recruiting, calendar, scheduling, google-calendar, load-balancing

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/interview-scheduling/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin interview-scheduling` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A panel interview needs several people with different skills and one candidate in another time zone. A coordinator compares calendars by eye, asks the same willing interviewers again and again, and books a time that was taken while the message waited.

**Who it helps:** Recruiting coordinators, Recruiters, Hiring managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Comparing several calendars by hand | Free and busy times are read in one call and intersected with everyone's working hours |
| The same interviewers are always picked | The least loaded qualified person is chosen, within daily and weekly caps |
| A slot is gone by the time someone says yes | Calendars are read again after approval and the next free option is used |
| A retried request books a second meeting | A booked stage is refused and the event id is fixed per application, stage and attempt |

## How it works

**Trigger.** A recruiter or ATS stage change posts applicationId, jobId, stage and the candidate's name, email and UTC offset.

1. **Receive the request** (trigger). One application and one stage.
2. **Read plan and log** (fetch). Skills needed, interviewers and earlier bookings. A booked stage stops here.
3. **Read calendars** (fetch). One freeBusy call for every qualified interviewer.
4. **Plan the panel** (logic). Walks the next days in 30 minute steps, fills the hardest seat first and keeps the lightest panel of each day.
5. **Recruiter approves** (human). Sees the options and panels in Slack.
6. **Check again** (decision). Reads the calendars a second time and takes the first option still free.
7. **Book** (action). Creates the event with a Meet link and invitations, emails the candidate and tells the panel.
8. **Hand back** (action). No time, no approval, a lost slot or a failed insert goes to a person.
9. **Log** (store). Booked and not booked attempts.

### Decision rules

- Each skill in the stage plan needs its own person. The seat with the fewest free people is filled first, with backtracking.
- A time counts only on a weekday inside 9 to 18 for the candidate and inside each interviewer's working hours, on their own clock.
- No busy time within 15 minutes before or after. At least 24 hours of notice, at most 10 days ahead.
- An interviewer at the daily or weekly cap is not used. Among the free, fewer interviews that week wins, then email order.
- Offer the lightest, then earliest, panel of each day, for up to three days.
- A calendar with an error is left out and named. If a skill has nobody left, the request is blocked.
- After approval an option must still be free and still 24 hours away.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `request` | object | Webhook | yes | utcOffsetMinutes is the candidate's offset from UTC |
| `stage` | {durationMinutes, skills} or null | Stages tab | yes | One seat per skill |
| `interviewers` | array | Interviewers tab | yes | Skills, UTC offset, working hours, daily and weekly caps |
| `busy` | object | Google Calendar freeBusy | yes | Busy periods by email |
| `booked` | array of {start, interviewers} | Bookings tab | no | Counts toward caps |
| `settings` | object | Settings | yes | Notice 24 h, 10 days ahead, 15 min buffer, 30 min steps, candidate hours 9 to 18 |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | proposed, no_slot or blocked | Routing |  |
| `options` | array of {startUtc, endUtc, candidateTime, panel, load} | Recruiter message | Up to three, on different days |
| `warnings` | array | Recruiter message | Calendars that could not be read |
| `message` | text | Slack and Jira |  |

### Example

Three days, hardest seat first, buffer respected.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T08:00:00.000Z",
  "request": {
    "applicationId": "APP-1042",
    "jobId": "BE-7",
    "stage": "onsite",
    "candidate": {
      "name": "Jordan Lee",
      "email": "jordan.lee@example.com",
      "emailOk": true,
      "utcOffsetMinutes": 60
    }
  },
  "stage": {
    "durationMinutes": 60,
    "skills": [
      "coding",
      "system"
    ]
  },
  "interviewers": [
    {
      "email": "ana@example.com",
      "name": "Ana Ruiz",
      "skills": [
        "coding"
      ],
      "utcOffsetMinutes": 0,
      "startHour": 9,
      "endHour": 17,
      "dailyCap": 2,
      "weeklyCap": 4
    },
    {
      "email": "ben@example.com",
      "name": "Ben Okafor",
      "skills": [
        "coding"
      ],
      "utcOffsetMinutes": 60,
      "startHour": 9,
      "endHour": 17,
      "dailyCap": 2,
      "weeklyCap": 4
    },
    {
      "email": "cy@example.com",
      "name": "Cy Moreau",
      "skills": [
        "system"
      ],
      "utcOffsetMinutes": 0,
      "startHour": 9,
      "endHour": 17,
      "dailyCap": 2,
      "weeklyCap": 4
    }
  ],
  "busy": {
    "ana@example.com": [
      {
        "start": "2027-01-04T09:00:00Z",
        "end": "2027-01-04T10:00:00Z"
      }
    ],
    "ben@example.com": [],
    "cy@example.com": [
      {
        "start": "2026-12-30T00:00:00Z",
        "end": "2027-01-01T23:00:00Z"
... 44 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "proposed",
  "applicationId": "APP-1042",
  "stage": "onsite",
  "options": [
    {
      "startUtc": "2027-01-04T09:00:00Z",
      "endUtc": "2027-01-04T10:00:00Z",
      "candidateTime": "2027-01-04 10:00 (UTC+01:00)",
      "load": 0,
      "panel": [
        {
          "skill": "coding",
          "email": "ben@example.com",
          "name": "Ben Okafor"
        },
        {
          "skill": "system",
          "email": "cy@example.com",
          "name": "Cy Moreau"
        }
      ]
    },
    {
      "startUtc": "2027-01-05T09:00:00Z",
      "endUtc": "2027-01-05T10:00:00Z",
      "candidateTime": "2027-01-05 10:00 (UTC+01:00)",
      "load": 0,
      "panel": [
        {
          "skill": "coding",
          "email": "ana@example.com",
          "name": "Ana Ruiz"
        },
        {
          "skill": "system",
          "email": "cy@example.com",
          "name": "Cy Moreau"
        }
      ]
    },
    {
      "startUtc": "2027-01-06T09:00:00Z",
      "endUtc": "2027-01-06T10:00:00Z",
      "candidateTime": "2027-01-06 10:00 (UTC+01:00)",
      "load": 0,
      "panel": [
        {
          "skill": "coding",
          "email": "ana@example.com",
... 14 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Stages (jobId, stage, durationMinutes, skills), Interviewers (email, name, skills, utcOffsetMinutes, startHour, endHour, dailyCap, weeklyCap) and Bookings (loggedAt, applicationId, stage, status, start, interviewers, eventId).
2. Connect Google Sheets, Google Calendar, Slack, Gmail and Jira, and set the IDs and channel in Settings.
3. Post a test request with your own email as the candidate.

### n8n

The workflow has 30 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Schedule request | webhook | yes |
| Settings | set | no |
| Read stage plan | googleSheets | yes |
| Read interviewers | googleSheets | yes |
| Read booking log | googleSheets | yes |
| Wait for reads | merge | no |
| Prepare search | code | no |
| Already booked? | if | no |
| Say it is booked | slack | yes |
| Fetch free busy | httpRequest | yes |
| Build input | code | no |
| Plan panel | code (logic.js) | no |
| Route by status | switch | no |
| Ask recruiter | slack | yes |
| Recruiter approved? | if | no |
| Recheck free busy | httpRequest | yes |
| Pick free slot | code | no |
| Still free? | if | no |
| Create calendar event | httpRequest | yes |
| Event created? | if | no |
| Email candidate | gmail | yes |
| Tell the panel | slack | yes |
| Log booking | googleSheets | yes |
| Report booking failure | slack | yes |
| Report slot taken | slack | yes |
| Report no approval | slack | yes |
| Log not booked | googleSheets | yes |
| Ask candidate for times | gmail | yes |
| Open scheduling task | jira | yes |
| Report blocked request | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CALENDAR_ID`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `RECRUITING_CHANNEL`, `SHEET_ID`, `bufferMinutes`, `candidateEndHour`, `candidateStartHour`, `horizonDays`, `maxOptions`, `noticeHours`, `stepMinutes`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/people-hr/interview-scheduling/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin interview-scheduling -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/interview-scheduling` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the request | Webhooks | Webhooks by Zapier |
| Read plan and log | Google Sheets | Google Sheets |
| Read calendars | Google Calendar | Google Calendar |
| Plan the panel | HTTP to serve.py | Webhooks to serve.py |
| Recruiter approves | Slack | Slack |
| Check again | Google Calendar and Router | Google Calendar and Paths |
| Book | Google Calendar, Gmail, Slack | Google Calendar, Gmail, Slack |
| Hand back | Slack, Jira, Gmail | Slack, Jira, Gmail |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A calendar is not shared with the account | The person is left out and named in the message |
| The slot is taken while the recruiter decides | The next proposed option is booked. If none is free nothing is booked |
| The insert fails or the event id already exists | The recruiter is told to check the calendar. Nothing is emailed to the candidate |
| The candidate declines the invitation | Not watched by this flow. Set the log row to cancelled, then send the request again |

**Running it twice.** A stage with a booked row is refused. The event id is built from application, stage and the number of cancellations, so a repeated insert is rejected by Google.

**Security and privacy.** The calendar account needs free and busy access to interviewers and write access to one calendar. Only busy times are read, not meeting titles. Candidates cannot see the other guests. The webhook needs a secret header.

**Limits.** Offsets are fixed numbers. A date range that crosses a daylight saving change can be an hour wrong, so update the offsets or keep the range short. Public holidays and leave count only if they are in the calendar. Two requests run at the same moment can propose the same person; the second check narrows that gap but does not close it. The freeBusy call takes at most 50 calendars.

## Measure it

- Hours from request to booked interview
- Interviews per interviewer per week
- Share of bookings needing a second option
- Share handed back to a person

## Sources

- [Google Calendar API: freebusy.query](https://developers.google.com/workspace/calendar/api/v3/reference/freebusy/query). Request, per-calendar errors and the 50 calendar limit.
- [Google Calendar API: events.insert](https://developers.google.com/workspace/calendar/api/v3/reference/events/insert). Client event ids, sendUpdates and conference creation.
- [Workable: scheduling multiple interviews](https://resources.workable.com/tutorial/how-to-schedule-interviews-with-multiple-candidates). Advises a daily cap per interviewer and small panels.
