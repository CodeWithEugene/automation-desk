# Payroll variance check before approval

Compares the next payroll draft with the last run and with approved changes, blocks leavers, unexplained hires and swapped bank accounts, and asks a second reviewer about the rest.

![Flow of Payroll variance check before approval: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** payroll, hr, finance, gusto, fraud-control

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/payroll-variance-check/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin payroll-variance-check` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Payroll is approved by looking at the total. A leaver still on the run, a raise entered twice, a bonus that was never agreed or a bank account quietly replaced all fit inside a total that looks normal. After the money has gone, getting it back is slow and sometimes impossible.

**Who it helps:** Payroll administrators, Finance managers, People operations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone scrolls the register comparing it with last month from memory | Every line is compared with the last run on the same pay schedule |
| Changes live in email and chat, so a difference cannot be explained quickly | Approved changes with an amount explain differences, and only the remainder is flagged |
| A replaced bank account is noticed when the employee complains | Account ids are compared with the last passed run before money moves |
| The person who typed the change also approves the run | Self-approved changes count for nothing and a second reviewer signs off |

## How it works

**Trigger.** Every two hours in the working day, so a draft that is corrected is checked again.

1. **Timer** (trigger). Looks for a draft that is due.
2. **Read the figures** (fetch). Draft, last run, employees, bank accounts, approved changes and the last snapshot.
3. **Check the run** (logic). Applies every rule to every line and to the total.
4. **Route by verdict** (decision). Blocked, review or clean.
5. **Second reviewer** (human). Reads the findings and releases or holds the run.
6. **Tell people** (action). Posts the report, emails finance and opens a ticket when blocked or held.
7. **Keep the record** (store). Findings, result and the bank snapshot of a passed run.

### Decision rules

- A change explains pay only if it is for this period and was approved by someone other than the person who entered it.
- Unexplained difference over 100 and over 10% of last pay is reviewed; over 30% blocks.
- Paid with no employee record, new with no approved hire, or left before the period with no approved final pay: blocked.
- Replaced or changed bank account with no approved bank change: blocked. Same routing number and visible digits as another person: reviewed.
- More than 40 overtime hours, zero pay, or someone paid last run and absent now: reviewed.
- Total gross moving more than 5% is reviewed.
- A list at the 100-item page limit blocks the run, because part of it was not read.
- The same result for the same draft is reported once.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `payroll` | {id, periodStart, periodEnd, checkDate, truncated} | Gusto payrolls | yes | The next draft with a check date today or later |
| `lines` | array of {employeeId, name, known, terminatedOn, excluded, gross, overtimeHours} | Gusto draft and employees | yes |  |
| `previous` | array of {employeeId, gross, name, terminatedOn} | Gusto last processed run | yes |  |
| `changes` | array of {employeeId, type, amount, periodEnd, enteredBy, approvedBy} | Changes tab | no | type is raise, bonus, unpaid_leave, other, new_hire, bank or termination_pay; amount is the change in gross |
| `accounts` | array of {employeeId, id, routing, last} | Gusto bank accounts | no | Account number arrives masked |
| `snapshot` | array of {employeeId, fingerprint, checkedAt} | Banks tab | no |  |
| `checked` | array of text | Checks tab | no | Results already reported |
| `settings` | object | Settings | yes | 100 and 10% to review, 30% to block, total 5%, overtime 40 h |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | blocked, review, clean or unchanged | Routing |  |
| `findings` | array of {severity, employeeId, code, message} | Findings tab, Slack, email and Jira |  |
| `report` | text | Slack, Gmail and Jira |  |
| `snapshot` | array | Banks tab | Stored only for a passed run |
| `signature` | text | Checks tab |  |

### Example

recorded run: leaver paid, ghost hire, unexplained jump and swapped account.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T07:00:00.000Z",
  "payroll": {
    "id": "pr-2",
    "periodStart": "2026-12-16",
    "periodEnd": "2026-12-31",
    "checkDate": "2027-01-04",
    "truncated": false
  },
  "lines": [
    {
      "employeeId": "u1",
      "name": "Amina Kamau",
      "known": true,
      "terminatedOn": null,
      "excluded": false,
      "gross": 3600,
      "overtimeHours": 45
    },
    {
      "employeeId": "u2",
      "name": "Brian Ouko",
      "known": true,
      "terminatedOn": null,
      "excluded": false,
      "gross": 2500,
      "overtimeHours": 0
    },
    {
      "employeeId": "u3",
      "name": "Chao Li",
      "known": true,
      "terminatedOn": "2026-11-30",
      "excluded": false,
      "gross": 1800,
      "overtimeHours": 0
    },
    {
      "employeeId": "u4",
      "name": "Dina Sato",
      "known": true,
      "terminatedOn": null,
      "excluded": false,
      "gross": 2100,
      "overtimeHours": 0
    },
    {
      "employeeId": "u5",
      "name": "Evan Mora",
      "known": true,
      "terminatedOn": null,
      "excluded": false,
      "gross": 2000,
      "overtimeHours": 0
    }
  ],
  "previous": [
    {
      "employeeId": "u1",
      "gross": 2400,
      "name": "Amina Kamau",
      "terminatedOn": null
    },
    {
      "employeeId": "u2",
      "gross": 2400,
      "name": "Brian Ouko",
      "terminatedOn": null
    },
    {
... 70 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "blocked",
  "payrollId": "pr-2",
  "checkDate": "2027-01-04",
  "signature": "pr-2|1200000|5|u1:variance|u3:terminated|u4:new|u5:bank-changed|u1:overtime|u2:shared-account|u4:shared-account|:total",
  "total": 12000,
  "previousTotal": 8600,
  "changePct": 39.5,
  "findings": [
    {
      "severity": "block",
      "employeeId": "u1",
      "name": "Amina Kamau",
      "code": "variance",
      "message": "Gross went from 2400.00 to 3600.00; 1200.00 is unexplained."
    },
    {
      "severity": "block",
      "employeeId": "u3",
      "name": "Chao Li",
      "code": "terminated",
      "message": "Left on 2026-11-30, before this pay period, and is still being paid 1800.00."
    },
    {
      "severity": "block",
      "employeeId": "u4",
      "name": "Dina Sato",
      "code": "new",
      "message": "New on the payroll at 2100.00 with no approved hire."
    },
    {
      "severity": "block",
      "employeeId": "u5",
      "name": "Evan Mora",
      "code": "bank-changed",
      "message": "Bank details changed since the last check with no approved bank change."
    },
    {
      "severity": "review",
      "employeeId": "u1",
      "name": "Amina Kamau",
      "code": "overtime",
      "message": "45 overtime hours in the period."
    },
    {
      "severity": "review",
      "employeeId": "u2",
      "name": "Brian Ouko",
      "code": "shared-account",
      "message": "Routing number and visible account digits match another person on this run."
... 111 more lines in cases.json
```

</details>

## Set it up

1. Create a sheet with tabs Changes (employeeId, type, amount, periodEnd, enteredBy, approvedBy), Banks (employeeId, fingerprint, checkedAt), Findings (payrollId, severity, employeeId, code, message, loggedAt) and Checks (signature, payrollId, result, loggedAt).
2. Protect the Changes tab so that only payroll and finance can edit it.
3. Add a Gusto token with read scopes for payrolls, employees and payment methods, then connect Google Sheets, Slack, Gmail and Jira.
4. Run it beside your current process for two pay cycles and tune the limits.

### n8n

The workflow has 37 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| List draft payrolls | httpRequest | yes |
| Read the clock | code | no |
| List processed payrolls | httpRequest | yes |
| Read check log | googleSheets | yes |
| Wait for history | merge | no |
| Choose the run | code | no |
| Run to check? | if | no |
| Nothing to compare | noOp | no |
| Read draft payroll | httpRequest | yes |
| Read last payroll | httpRequest | yes |
| Read employees | httpRequest | yes |
| Read approved changes | googleSheets | yes |
| Read bank snapshot | googleSheets | yes |
| One per person paid | splitOut | no |
| Read bank accounts | httpRequest | yes |
| Wait for everything | merge | no |
| Build input | code | no |
| Check the run | code (logic.js) | no |
| New result? | if | no |
| Already reported | noOp | no |
| One per finding | splitOut | no |
| Record findings | googleSheets | yes |
| Route by verdict | switch | no |
| Stop the run | slack | yes |
| Email finance | gmail | yes |
| Open blocker ticket | jira | yes |
| Log blocked run | googleSheets | yes |
| Second reviewer | slack | yes |
| Approved? | if | no |
| Open hold ticket | jira | yes |
| Log held run | googleSheets | yes |
| Report clean run | slack | yes |
| Take the snapshot | code | no |
| Store bank snapshot | googleSheets | yes |
| Log passed run | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `GUSTO_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BLOCK_PCT`, `FINANCE_EMAIL`, `GUSTO_COMPANY_ID`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MIN_DIFFERENCE`, `OVERTIME_HOURS`, `PAYROLL_CHANNEL`, `REVIEW_PCT`, `SHEET_ID`, `TOTAL_PCT`.

```bash
python3 automations/people-hr/payroll-variance-check/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin payroll-variance-check -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/payroll-variance-check` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Timer | Scheduler | Schedule by Zapier |
| Read the figures | HTTP, Google Sheets | Webhooks, Google Sheets |
| Check the run | HTTP to serve.py | Webhooks to serve.py |
| Route by verdict | Router | Paths |
| Second reviewer | Slack | Slack |
| Tell people | Slack, Gmail, Jira | Slack, Gmail, Jira |
| Keep the record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Gusto is unavailable | The run fails and nothing is logged. The next timer run checks again |
| The draft has not been calculated | Gusto returns no amounts, so people show as zero pay or the run fails. Calculate the draft first |
| No earlier run on the pay schedule | Nothing is checked. Check the first run by hand |
| The reviewer does not answer | Silence counts as no: the run is logged as held and a ticket is opened |

**Running it twice.** A result is identified by the draft, its total, headcount and findings. A corrected draft gives a new result and is checked again.

**Security and privacy.** Reads payroll only and never submits or changes it. The token needs read scopes. Amounts and names go to Slack and Jira, so restrict that channel and project.

**Limits.** Gusto does not know from this flow that a run is blocked: a person can still submit it. Over 100 employees needs paging. It compares gross pay, not tax or deductions, and cannot prove the approver is a different human from the one who typed the names in the sheet.

## Measure it

- Findings per run
- Share of findings that were real errors
- Corrections after payday
- Hours from draft to sign-off

## Sources

- [Gusto: get a single payroll](https://docs.gusto.com/embedded-payroll/reference/get-v1-companies-company_id-payrolls-payroll_id). employee_compensations, gross_pay and the page limit.
- [Gusto: list payrolls](https://docs.gusto.com/embedded-payroll/reference/get-v1-companies-company_id-payrolls). processing_statuses and pay schedule fields.
- [Gusto: list employee bank accounts](https://docs.gusto.com/embedded-payroll/reference/get-v1-employees-employee_id-bank_accounts). Account id, routing number and masked account number.
- [Netchex: the pre-payroll review](https://netchex.com/blog/the-pre-payroll-review-that-catches-errors-before-the-money-leaves/). The checks a manual variance review makes.
