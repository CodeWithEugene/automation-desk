# New hire onboarding tasks with approvals and chasing

Every working morning, plans each new hire's tasks against working days, opens them in order, asks before granting access, chases late work and unwinds it when an offer is withdrawn.

![Flow of New hire onboarding tasks with approvals and chasing: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** onboarding, hr, it, jira, checklist

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/new-hire-onboarding/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin new-hire-onboarding` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Onboarding is a checklist spread over HR, IT, the manager and the new person. It usually lives in one spreadsheet that somebody has to remember to read. Laptops are ordered late, access is granted before anyone agreed to it, and accounts stay open when a candidate never arrives.

**Who it helps:** People operations, IT service desks, Hiring managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone works out the dates for every hire by hand | Due dates are counted in working days from the start date, skipping public holidays |
| Every task is sent on day one | A task opens a few days before it is due and only when the task it depends on is done |
| Access is set up on request of whoever asks | Access tickets open only after an IT lead approves them |
| Late tasks surface on the first day | Owners are reminded, and blocking tasks near a start date go to a people lead |
| A withdrawn offer leaves accounts behind | Open tasks are cancelled and granted access gets a removal ticket |

## How it works

**Trigger.** Weekdays at 07:00. Public holidays do nothing.

1. **Weekday schedule** (trigger). Starts every working morning.
2. **Read hires and history** (fetch). The new hire list, the task template and the task log.
3. **Read holidays** (fetch). This year and the next.
4. **Plan the tasks** (logic). Applies the template by role and employment type and counts working days.
5. **Open the work** (action). Jira tickets for teams, one email to the new hire, one note for managers.
6. **Approve access** (human). An IT lead approves the batch of access requests.
7. **Chase and escalate** (action). Reminds owners and alerts a people lead about starts at risk.
8. **Unwind withdrawn offers** (action). Cancels open tasks and opens tickets to remove access.
9. **Log** (store). One row per task and state.

### Decision rules

- Due date is the start date plus offsetDays working days. A task opens leadDays working days before that.
- A task with a dependency waits until the dependency is logged done. A dependency the hire does not have is ignored.
- Sensitive tasks need approval. A refusal or silence logs nothing, so they are asked again the next working day.
- A blocking task that is due and not done within two working days of the start is escalated. Other overdue open tasks are reminded.
- When an offer is withdrawn, open tasks are cancelled. Sensitive tasks that are open or done get a removal ticket, once.
- On weekends and public holidays nothing happens.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `hires` | array of {hireId, name, personalEmail, role, employment, startDate, status} | Hires tab | yes | status is active, withdrawn or anything else to ignore |
| `tasks` | array | Template tab | yes | taskId, title, owner, offsetDays in working days, appliesTo, dependsOn, blocking, sensitive |
| `log` | array of {hireId, taskId, status} | Tasks tab | no | open, done, cancelled or revoke_requested. The latest row wins |
| `holidays` | array of dates | Nager.Date | yes | Nationwide public holidays for this year and next |
| `settings` | object | Settings | yes | leadDays 5, soonDays 2 |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `tickets` | array | Jira | Work for IT, HR and facilities |
| `approvals` | array | IT lead | Sensitive tasks |
| `welcome` | array | New hire by email |  |
| `reminders and escalations` | array | Slack |  |
| `cancel and revoke` | array | Sheet and Jira |  |
| `status` | work, nothing or closed_day | Run result |  |

### Example

A normal morning with three hires.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T07:00:00.000Z",
  "today": "2026-12-29",
  "hires": [
    {
      "hireId": "H-1",
      "name": "Priya Nair",
      "personalEmail": "h-1@example.com",
      "role": "engineer",
      "employment": "employee",
      "startDate": "2027-01-04",
      "status": "active"
    },
    {
      "hireId": "H-2",
      "name": "Tom Weber",
      "personalEmail": "h-2@example.com",
      "role": "engineer",
      "employment": "employee",
      "startDate": "2026-12-28",
      "status": "active"
    },
    {
      "hireId": "H-3",
      "name": "Ada Cole",
      "personalEmail": "h-3@example.com",
      "role": "engineer",
      "employment": "employee",
      "startDate": "2027-01-11",
      "status": "withdrawn"
    }
  ],
  "tasks": [
    {
      "taskId": "i9-1",
      "title": "Complete Form I-9 section 1",
      "owner": "hire",
      "offsetDays": 0,
      "appliesTo": "employee",
      "dependsOn": "",
      "blocking": "yes",
      "sensitive": "no"
    },
    {
      "taskId": "laptop",
      "title": "Prepare laptop",
      "owner": "it",
      "offsetDays": -2,
      "appliesTo": "*",
      "dependsOn": "",
      "blocking": "yes",
      "sensitive": "no"
    },
    {
      "taskId": "repo",
      "title": "Grant code repository access",
      "owner": "it",
      "offsetDays": 0,
      "appliesTo": "engineer",
      "dependsOn": "",
      "blocking": "no",
      "sensitive": "yes"
    },
    {
      "taskId": "buddy",
      "title": "Pick a buddy",
      "owner": "manager",
      "offsetDays": -3,
      "appliesTo": "*",
      "dependsOn": "",
... 71 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "work",
  "loggedAt": "2026-12-29T07:00:00.000Z",
  "tickets": [
    {
      "hireId": "H-1",
      "name": "Priya Nair",
      "taskId": "laptop",
      "title": "Prepare laptop",
      "owner": "it",
      "due": "2026-12-30"
    },
    {
      "hireId": "H-2",
      "name": "Tom Weber",
      "taskId": "i9-2",
      "title": "Verify I-9 documents (section 2)",
      "owner": "hr",
      "due": "2026-12-31"
    }
  ],
  "approvals": [
    {
      "hireId": "H-1",
      "name": "Priya Nair",
      "taskId": "repo",
      "title": "Grant code repository access",
      "owner": "it",
      "due": "2027-01-04"
    },
    {
      "hireId": "H-2",
      "name": "Tom Weber",
      "taskId": "repo",
      "title": "Grant code repository access",
      "owner": "it",
      "due": "2026-12-28"
    }
  ],
  "managerTasks": [
    {
      "hireId": "H-1",
      "name": "Priya Nair",
      "taskId": "buddy",
      "title": "Pick a buddy",
      "owner": "manager",
      "due": "2026-12-29"
    }
  ],
  "welcome": [
... 65 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Hires (hireId, name, personalEmail, role, employment, startDate, status), Template (taskId, title, owner, offsetDays, appliesTo, dependsOn, blocking, sensitive) and Tasks (loggedAt, hireId, taskId, status, due). Write dates as text, YYYY-MM-DD.
2. Write your template. Mark every access grant as sensitive.
3. Set the sheet, channels, country and Jira project in Settings, and connect Google Sheets, Slack, Gmail and Jira.
4. Run it once with test rows before adding real hires.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Read new hires | googleSheets | yes |
| Read task template | googleSheets | yes |
| Read task log | googleSheets | yes |
| Fetch holidays this year | httpRequest | yes |
| Fetch holidays next year | httpRequest | yes |
| Wait for reads | merge | no |
| Build input | code | no |
| Plan onboarding | code (logic.js) | no |
| One ticket per task | splitOut | no |
| Open task ticket | jira | yes |
| Log ticket tasks | googleSheets | yes |
| One email per hire | splitOut | no |
| Email new hire | gmail | yes |
| Each emailed task | splitOut | no |
| Log emailed tasks | googleSheets | yes |
| Manager tasks? | if | no |
| Post manager tasks | slack | yes |
| Each manager task | splitOut | no |
| Log manager tasks | googleSheets | yes |
| Access to approve? | if | no |
| Ask IT lead | slack | yes |
| Access approved? | if | no |
| Approved requests | code | no |
| Open access ticket | jira | yes |
| Log access tasks | googleSheets | yes |
| Say access is held | slack | yes |
| Anything overdue? | if | no |
| Remind owners | slack | yes |
| Start at risk? | if | no |
| Alert people lead | slack | yes |
| Data problems? | if | no |
| Report data problems | slack | yes |
| Each cancelled task | splitOut | no |
| Log cancelled tasks | googleSheets | yes |
| Each access to revoke | splitOut | no |
| Open revoke ticket | jira | yes |
| Log revoke requests | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `COUNTRY`, `HR_CHANNEL`, `IT_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LEAD_CHANNEL`, `LEAD_DAYS`, `OPS_CHANNEL`, `SHEET_ID`, `SOON_DAYS`.

```bash
python3 automations/people-hr/new-hire-onboarding/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin new-hire-onboarding -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/new-hire-onboarding` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekday schedule | Scheduler | Schedule by Zapier |
| Read hires and history | Google Sheets | Google Sheets |
| Read holidays | HTTP | Webhooks by Zapier |
| Plan the tasks | HTTP to serve.py | Webhooks to serve.py |
| Open the work | Jira, Gmail, Slack | Jira, Gmail, Slack |
| Approve access | Slack | Slack |
| Chase and escalate | Slack | Slack |
| Unwind withdrawn offers | Jira and Google Sheets | Jira and Google Sheets |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A start date or email is unusable | The hire is named in a data problem message and nothing is guessed |
| Jira or Gmail fails part way | The run stops. Tasks already created but not yet logged are created again next run, so check for duplicates |
| Nobody marks tasks done | Dependent tasks stay closed and reminders repeat each working day until the row is marked done |
| The holiday API is down | The request is retried and the run fails rather than count a holiday as a working day |

**Running it twice.** A task with any log row is not opened again. Removal requests are logged so they are raised once. Reminders and escalations repeat daily by design.

**Security and privacy.** The sheet holds names and personal email addresses, so restrict it to people operations. The flow creates tickets about access and never grants access itself.

**Limits.** Holidays are one country's nationwide days; regional and company days are not included. It does not read Jira back, so someone or another automation must mark tasks done in the sheet. Form I-9 timing shown in the sample template is a US rule; check your own obligations.

## Measure it

- Share of blocking tasks done before the start date
- Days a task stays overdue
- Access removed for withdrawn offers

## Sources

- [USCIS: completing Form I-9 section 2](https://www.uscis.gov/i-9-central/completing-form-i-9/completing-section-2-employer-review-and-attestation). Employers complete section 2 within three business days.
- [Nager.Date public holiday API](https://date.nager.at/api/v3/PublicHolidays/2027/US). Fields date, global and types.
