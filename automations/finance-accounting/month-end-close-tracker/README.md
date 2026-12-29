# Month-end close tracker that checks the ledger

Works out each morning which close tasks can be done now, checks finished tasks against Xero, forecasts the closing day, and follows the period until it is really locked.

![Flow of Month-end close tracker that checks the ledger: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** month-end, close, xero, checklist, controller

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/month-end-close-tracker/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin month-end-close-tracker` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Most finance teams run the close from a checklist in a spreadsheet. The list shows what is ticked, not what is true. A task is marked done while bills are still in draft. Someone waits two days for a colleague who did not know that anyone was waiting. The controller learns on workday 5 that the books will close on workday 8. A reminder to everybody about everything does not help, because most people on the list cannot start yet.

**Who it helps:** Controllers, Finance managers, Accounting firms that close books for clients.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Everyone gets the same reminder | Only people who can start today get an email, with the names of those who wait for them |
| A tick in the list is believed | Bank, drafts, suspense and trial balance are checked in Xero, and a task that does not hold is reopened |
| The delay is noticed on the target day | The closing day is forecast every morning from the chain of open tasks |
| The period is signed off but never locked | The lock date is read back from Xero before the period counts as closed |

## How it works

**Trigger.** 08:00 on weekdays. It stops on public holidays and once the period is closed.

1. **Every weekday** (trigger). Starts at 08:00.
2. **Work out the day** (logic). Counts working days with the public holidays of your region.
3. **Read tasks and status** (fetch). Reads the plan, the last status of each task and earlier runs.
4. **Read evidence from Xero** (fetch). Trial balance, unapproved invoices, unreconciled bank lines and the lock date.
5. **Weigh the close** (logic). Checks the plan, reopens tasks, finds what can start and forecasts the closing day.
6. **Route by stage** (decision). Five paths, from work in progress to closed.
7. **Email owner** (action). One email for each person who can start now.
8. **Email controller** (action). Only when the forecast moves past the target or a decisive task is 2 days late.
9. **Ask for sign-off** (human). The controller signs off when all tasks hold.
10. **Log the run** (store). Keeps the forecast and outcome of each day.

### Decision rules

- A task can start when every task it depends on is done and holds.
- A done task is reopened when its check fails: unreconciled bank lines, draft or submitted invoices, a suspense balance, or a trial balance that does not add up. It is also reopened when it was ticked before a task it depends on.
- The forecast follows the longest chain of open tasks from today. It assumes that a person can work on several tasks at once.
- The controller hears about it when the forecast is past the target and differs from the last run, or when a task that sets the date can start and is 2 or more workdays late.
- The target of 5 workdays comes from a common close checklist. Change it to your own.
- A period is closed only when Xero shows a lock date on or after its last day. A sign-off alone is not enough.
- A plan with a loop, a missing owner or an unknown dependency stops the tracking, and the controller gets the list of errors.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `tasks` | array of {id, name, owner, dueWorkday, days, dependsOn, check, status} | Tasks and Status tabs | yes | days may be a fraction. check is bank, drafts, suspense, balance or empty |
| `evidence` | {suspense, difference, drafts, unreconciled} | Xero | yes | State of the ledger for the period |
| `workday, targetWorkday` | number | Public holidays and Settings | yes | Working days since the start of the month |
| `period, periodEnd` | text | Date of the run | yes | The month before the run |
| `lockDate` | date or null | Xero organisation | yes |  |
| `previous` | {outcome, forecast} or null | Runs tab | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `stage` | working, signoff, lock, closed or plan | Routing |  |
| `forecast, critical` | number, array of task ids | Slack and Runs tab | The expected closing workday and the tasks that set it |
| `reopened` | array of {taskId, name, owner, reason} | Status tab |  |
| `owners` | array of {owner, taskIds, text} | Gmail | One email for each person who can work today |
| `escalate, escalation` | boolean, text | Email to the controller |  |
| `board` | text | Slack |  |

### Example

recorded run.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-08T07:00:00.000Z",
  "today": "2026-04-08",
  "period": "2026-03",
  "periodEnd": "2026-03-31",
  "workday": 4,
  "targetWorkday": 5,
  "tasks": [
    {
      "id": "T1",
      "name": "Reconcile bank accounts",
      "owner": "ana.silva@example.com",
      "dueWorkday": 1.0,
      "days": 1.0,
      "dependsOn": [],
      "check": "bank",
      "status": "done"
    },
    {
      "id": "T2",
      "name": "Approve supplier bills",
      "owner": "ben.okafor@example.com",
      "dueWorkday": 2.0,
      "days": 1.0,
      "dependsOn": [],
      "check": "drafts",
      "status": "done"
    },
    {
      "id": "T3",
      "name": "Post payroll journal",
      "owner": "ana.silva@example.com",
      "dueWorkday": 2.0,
      "days": 0.5,
      "dependsOn": [],
      "check": "",
      "status": "done"
    },
    {
      "id": "T4",
      "name": "Post accruals",
      "owner": "ben.okafor@example.com",
      "dueWorkday": 3.0,
      "days": 1.0,
      "dependsOn": [
        "T2"
      ],
      "check": "",
      "status": "open"
    },
    {
      "id": "T5",
      "name": "Run depreciation",
      "owner": "ana.silva@example.com",
      "dueWorkday": 3.0,
      "days": 0.5,
      "dependsOn": [],
      "check": "",
      "status": "open"
    },
    {
      "id": "T6",
      "name": "Clear suspense",
      "owner": "ben.okafor@example.com",
      "dueWorkday": 4.0,
      "days": 0.5,
      "dependsOn": [
        "T1"
      ],
      "check": "suspense",
... 42 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "stage": "working",
  "doneCount": 2,
  "taskCount": 8,
  "forecast": 7,
  "critical": [
    "T2",
    "T4",
    "T7",
    "T8"
  ],
  "reopened": [
    {
      "taskId": "T2",
      "name": "Approve supplier bills",
      "owner": "ben.okafor@example.com",
      "reason": "2 invoice(s) or bill(s) dated in the period are still draft or awaiting approval"
    },
    {
      "taskId": "T6",
      "name": "Clear suspense",
      "owner": "ben.okafor@example.com",
      "reason": "the suspense account still holds 125.50"
    }
  ],
  "owners": [
    {
      "owner": "ben.okafor@example.com",
      "taskIds": [
        "T2",
        "T6"
      ],
      "text": "You can work on these tasks now for the close of 2026-03:\n- T2 Approve supplier bills: due workday 2, 2 day(s) late, sets the closing date, reopened: 2 invoice(s) or bill(s) dated in the period are still draft or awaiting approval\n- T6 Clear suspense: due workday 4, reopened: the suspense account still holds 125.50\n\nWaiting for you: Review trial balance (ines.costa@example.com).\n\nAdd a row with status \"done\" in the Status tab when you finish one."
    },
    {
      "owner": "ana.silva@example.com",
      "taskIds": [
        "T5"
      ],
      "text": "You can work on these tasks now for the close of 2026-03:\n- T5 Run depreciation: due workday 3, 1 day(s) late\n\nWaiting for you: Review trial balance (ines.costa@example.com).\n\nAdd a row with status \"done\" in the Status tab when you finish one."
    }
  ],
  "escalate": true,
  "board": "Close of 2026-03, workday 4 (target 5): 2 of 8 tasks done. Forecast: workday 7.\nCan be done now:\n- T2 Approve supplier bills: due workday 2, 2 day(s) late, sets the closing date, reopened: 2 invoice(s) or bill(s) dated in the period are still draft or awaiting approval (ben.okafor@example.com)\n- T5 Run depreciation: due workday 3, 1 day(s) late (ana.silva@example.com)\n- T6 Clear suspense: due workday 4, reopened: the suspense account still holds 125.50 (ben.okafor@example.com)\nWaiting:\n- T4 Post accruals: needs T2\n- T7 Review trial balance: needs T4, T5, T6\n- T8 Send management report: needs T7",
  "escalation": "The close of 2026-03 is heading for workday 7. The target is 5.\nThese tasks set the date:\n- T2 Approve supplier bills, ben.okafor@example.com, 1 day(s)\n- T4 Post accruals, ben.okafor@example.com, 1 day(s)\n- T7 Review trial balance, ines.costa@example.com, 1 day(s)\n- T8 Send management report, ines.costa@example.com, 1 day(s)\nLate by 2 days or more: T2."
}
```

</details>

## Set it up

1. Create a Google Sheet. Tasks: id, name, owner, dueWorkday, days, dependsOn, check. Status: period, taskId, status, by, on, note. Runs: period, on, workday, done, tasks, forecast, outcome.
2. Fill Tasks with your own close. Put the ids of earlier tasks in dependsOn, separated by commas. The owner is an email address.
3. Finish a task by adding a row to Status with the period (such as 2026-03), the task id and the word done.
4. Set the country, the region, the target day and the code of your suspense account in Settings.
5. Connect Xero with read access to reports, transactions and settings, and connect Google Sheets, Slack and Gmail.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Read public holidays | httpRequest | yes |
| Work out the day | code | no |
| Working day? | if | no |
| Read run log | googleSheets | yes |
| Find last run | code | no |
| Still open? | if | no |
| Read task list | googleSheets | yes |
| Read task status | googleSheets | yes |
| Read trial balance | httpRequest | yes |
| Read unapproved invoices | httpRequest | yes |
| Read bank transactions | httpRequest | yes |
| Read lock date | httpRequest | yes |
| Wait for evidence | merge | no |
| Build input | code | no |
| Weigh the close | code (logic.js) | no |
| Route by stage | switch | no |
| Post the board | slack | yes |
| One item per owner | splitOut | no |
| Email owner | gmail | yes |
| One item per reopened task | splitOut | no |
| Reopen task | googleSheets | yes |
| Date in danger? | if | no |
| Email controller | gmail | yes |
| Log working day | googleSheets | yes |
| Ask for sign-off | slack | yes |
| Signed off? | if | no |
| Log sign-off | googleSheets | yes |
| Ask to set the lock date | gmail | yes |
| Report no sign-off | slack | yes |
| Log no sign-off | googleSheets | yes |
| Log missing lock | googleSheets | yes |
| Announce the close | slack | yes |
| Log close | googleSheets | yes |
| Report plan errors | gmail | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `XERO_ACCESS_TOKEN` in the environment.
Optional settings: `CONTROLLER_EMAIL`, `COUNTRY`, `REGION`, `SHEET_ID`, `SLACK_CHANNEL`, `SUSPENSE_CODE`, `TARGET_WORKDAY`, `XERO_TENANT_ID`.

```bash
python3 automations/finance-accounting/month-end-close-tracker/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin month-end-close-tracker -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/month-end-close-tracker` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every weekday | Scheduler | Schedule |
| Work out the day | HTTP, Tools | Webhooks, Code |
| Read tasks and status | Google Sheets | Google Sheets |
| Read evidence from Xero | Xero | Webhooks by Zapier |
| Weigh the close | HTTP to serve.py | Webhooks to serve.py |
| Route by stage | Router | Paths |
| Email owner | Gmail | Gmail |
| Email controller | Gmail | Gmail |
| Ask for sign-off | Slack | Slack |
| Log the run | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Xero or the holiday service does not answer | The run stops before anything is sent. Set an error workflow in n8n so that somebody sees it |
| The controller does not answer | After 20 hours it counts as no, and the question returns on the next working day |
| Somebody posts into the period after sign-off | The checks run again until the lock date is set. If one fails, the task is reopened |
| The books were locked while tasks are open | The board in Slack says so in its second line |

**Running it twice.** Each run reads the last status and the last run of the period. A second run on the same day sends the emails again but does not reopen a task twice, because a reopened task is no longer done.

**Security and privacy.** The Xero connection only needs read scopes. The channel shows account balances only when the suspense or trial balance check fails. Sign-off is a button in Slack, so keep the channel to people who may press it.

**Limits.** The Xero API shows the lock date but offers no way to set it, so a person does that. Manual journals in draft are not checked. The forecast knows nothing about holidays of staff. On the first day of a new month the tracker moves to the next period, even if the old one was never locked. Tasks without a check are taken on trust.

## Measure it

- Workday on which each period was locked
- Tasks reopened by a check
- Difference between the first forecast and the real closing day

## Sources

- [Numeric: the month-end close process](https://www.numeric.io/blog/month-end-close-process). How teams order the close and where it stalls.
- [Rework: month-end close checklist](https://resources.rework.com/guides/controller-playbooks/month-end-close-checklist). A day by day plan with a lock on day 5, and benchmark closing times.
- [Xero OpenAPI description](https://raw.githubusercontent.com/XeroAPI/Xero-OpenAPI/master/xero_accounting.yaml). Trial balance layout, invoice filters and PeriodLockDate.
- [Nager.Date public holidays](https://date.nager.at/api/v3/PublicHolidays/2026/GB). Holidays by country and region, without a key.
