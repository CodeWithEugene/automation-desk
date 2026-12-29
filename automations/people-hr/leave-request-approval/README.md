# Leave request checks and approval

Checks a leave request for balance, notice, team cover and blackout dates, sends it to the right approver, checks again before booking, and never declines on its own.

![Flow of Leave request checks and approval: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** leave, hr, approvals, google-calendar, scheduling

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/leave-request-approval/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin leave-request-approval` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A leave request is a short message that needs four lookups: how many days are left, who else is away, whether the dates are closed, and who can decide while the manager is out. Managers approve from memory and find the gap in cover later.

**Who it helps:** Team managers, People operations, Small companies without an HR system.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The manager opens a spreadsheet to count days | The request arrives with working days, balance and public holidays already counted |
| Two people are approved for the same week | Dates where too much of the team would be away are named |
| Requests sit while the manager is on holiday | The manager's own manager or HR is asked instead |
| Two approvals use the same days | The log is read again before anything is booked |

## How it works

**Trigger.** A form or Slack shortcut posts requestId, employeeId, type, start, end and halfDay.

1. **Receive the request** (trigger). One request from a form.
2. **Read the context** (fetch). People, policies, blackouts, earlier leave and public holidays.
3. **Check the request** (logic). Counts working days, balance and team cover and picks the approver.
4. **Route** (decision). Problems go back to the employee, sick leave is recorded, the rest is decided by a person.
5. **Manager decides** (human). Sees days, balance and flags.
6. **HR decides exceptions** (human). Only for a short balance or a blackout.
7. **Check again** (decision). Reads the log again for overlaps and spent days.
8. **Book** (action). Adds an all-day calendar entry, emails the employee and tells the team the dates.
9. **Log** (store). approved, recorded, waiting, held or invalid.

### Decision rules

- Leave days are weekdays that are not public holidays. A half day is 0.5 and must be a single date.
- A balance is the yearly allowance minus approved, recorded and waiting days of that type in that year.
- Flags: notice shorter than the policy, a block longer than maxDays, more than 40% of the team away on any day, or a blackout.
- A short balance or a blackout needs HR after the manager.
- Leave types that need no approval, such as sick leave, are recorded and never refused.
- The manager decides unless away today, then their manager, then HR. Nobody approves their own leave.
- A missing yes is not a no: the request stays open and HR takes it.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `request` | object | Webhook | yes | Dates as YYYY-MM-DD |
| `employees` | array | Employees tab | yes | team, managerId, slack, vacationDays |
| `policies` | array | Policies tab | yes | noticeDays, maxDays, needsBalance, needsApproval |
| `blackouts` | array | Blackouts tab | no | team or * for everyone |
| `log` | array | Leave tab | no | approved, recorded and waiting rows count against the balance |
| `holidays` | array of dates | Nager.Date | yes | Nationwide public holidays of the start year |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | decide, record, invalid or duplicate | Routing |  |
| `days and remaining` | number | Approver message |  |
| `flags` | array | Approver message | Policy points to weigh |
| `needsHr` | boolean | Second approval | Set by a short balance or a blackout |
| `approverSlack` | text | Slack |  |

### Example

A clean request goes to the manager.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "today": "2026-12-29",
  "request": {
    "requestId": "L-7",
    "employeeId": "E1",
    "type": "vacation",
    "start": "2027-01-18",
    "end": "2027-01-22",
    "halfDay": false
  },
  "employees": [
    {
      "employeeId": "E1",
      "name": "Noor Haddad",
      "email": "e1@example.com",
      "team": "data",
      "managerId": "M1",
      "slack": "@e1",
      "vacationDays": 10
    },
    {
      "employeeId": "E2",
      "name": "Sam Ortiz",
      "email": "e2@example.com",
      "team": "data",
      "managerId": "M1",
      "slack": "@e2",
      "vacationDays": 20
    },
    {
      "employeeId": "E3",
      "name": "Kim Sato",
      "email": "e3@example.com",
      "team": "data",
      "managerId": "M1",
      "slack": "@e3",
      "vacationDays": 20
    },
    {
      "employeeId": "M1",
      "name": "Ola Berg",
      "email": "m1@example.com",
      "team": "data",
      "managerId": "D1",
      "slack": "@m1",
      "vacationDays": 20
    },
    {
      "employeeId": "D1",
      "name": "Vic Lane",
      "email": "d1@example.com",
      "team": "leads",
      "managerId": "",
      "slack": "@d1",
      "vacationDays": 20
    }
  ],
  "policies": [
    {
      "type": "vacation",
      "noticeDays": 14,
      "maxDays": 10,
      "needsBalance": true,
      "needsApproval": true
    },
    {
      "type": "sick",
      "noticeDays": 0,
      "maxDays": 30,
... 32 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "decide",
  "requestId": "L-7",
  "employeeId": "E1",
  "type": "vacation",
  "start": "2027-01-18",
  "end": "2027-01-22",
  "days": 4,
  "remaining": 7,
  "needsHr": false,
  "problems": [],
  "flags": [],
  "approver": "Ola Berg",
  "approverSlack": "@m1",
  "email": "e1@example.com",
  "name": "Noor Haddad",
  "endExclusive": "2027-01-23",
  "message": "Noor Haddad: vacation leave, 2027-01-18 to 2027-01-22 (4 working day(s))\nBalance before this request: 7 day(s)\nNo policy checks were raised.",
  "problemText": "Your leave request L-7 could not be processed:\n"
}
```

</details>

## Set it up

1. Create a Google Sheet with tabs Employees (employeeId, name, email, team, managerId, slack, vacationDays), Policies (type, noticeDays, maxDays, needsBalance, needsApproval), Blackouts (team, start, end, reason) and Leave (loggedAt, requestId, employeeId, type, start, end, days, status).
2. Write dates as text, YYYY-MM-DD.
3. Set the sheet, team calendar, country and channels in Settings and connect Google Sheets, Calendar, Slack and Gmail.

### n8n

The workflow has 34 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Leave request | webhook | yes |
| Settings | set | no |
| Read employees | googleSheets | yes |
| Read policies | googleSheets | yes |
| Read blackouts | googleSheets | yes |
| Read leave log | googleSheets | yes |
| Fetch public holidays | httpRequest | yes |
| Wait for reads | merge | no |
| Build input | code | no |
| Check the request | code (logic.js) | no |
| Route by status | switch | no |
| Explain the problem | gmail | yes |
| Log invalid | googleSheets | yes |
| Say it is a repeat | slack | yes |
| Tell manager about absence | slack | yes |
| Mark absence on calendar | httpRequest | yes |
| Log recorded | googleSheets | yes |
| Ask approver | slack | yes |
| Approver said yes? | if | no |
| Needs HR too? | if | no |
| Ask HR | slack | yes |
| HR said yes? | if | no |
| Read leave log again | googleSheets | yes |
| Check again | code | no |
| Still valid? | if | no |
| Add to team calendar | httpRequest | yes |
| Log approved | googleSheets | yes |
| Confirm to employee | gmail | yes |
| Tell the team | slack | yes |
| Report conflict | slack | yes |
| Log held | googleSheets | yes |
| Pass to HR | slack | yes |
| Log waiting | googleSheets | yes |
| Tell employee it waits | gmail | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CALENDAR_ID`, `COUNTRY`, `HR_CHANNEL`, `MAX_AWAY_SHARE`, `SHEET_ID`, `TEAM_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/people-hr/leave-request-approval/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin leave-request-approval -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/leave-request-approval` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the request | Webhooks | Webhooks by Zapier |
| Read the context | Google Sheets and HTTP | Google Sheets and Webhooks |
| Check the request | HTTP to serve.py | Webhooks to serve.py |
| Route | Router | Paths |
| Manager decides | Slack | Slack |
| HR decides exceptions | Slack | Slack |
| Check again | Google Sheets | Google Sheets |
| Book | Google Calendar, Gmail, Slack | Google Calendar, Gmail, Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Two requests are approved at once | The second reading catches most cases; a true simultaneous write can still slip through |
| The holiday API is down | The request is retried and the run fails before anyone is asked |
| The calendar entry already exists | The event id is fixed per request, so Google rejects a second copy |
| The approver does not answer in two days | The request is logged as waiting and passed to HR |

**Running it twice.** A request id that already has a log row other than invalid does nothing. The calendar event id is built from the request id.

**Security and privacy.** Leave type can reveal health information. The team channel and calendar get names and dates only. Restrict the sheet to HR.

**Limits.** One country's nationwide holidays and a Saturday and Sunday weekend. No part-time patterns, accrual by month or carry-over. A request may not cross a year end. Statutory leave rights differ by place and are not encoded here.

## Measure it

- Hours from request to decision
- Share of requests with flags
- Requests passed to HR for no answer
- Approved requests later changed

## Sources

- [Google Calendar API: events.insert](https://developers.google.com/workspace/calendar/api/v3/reference/events/insert). Client event ids.
- [Nager.Date public holiday API](https://date.nager.at/api/v3/PublicHolidays/2027/US). Fields date, global and types.
