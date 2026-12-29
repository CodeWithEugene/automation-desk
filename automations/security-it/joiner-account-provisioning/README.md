# Joiner account provisioning

Turns the HR joiner list into staged Okta accounts with role groups, asks approval for privileged roles, and activates each account on its start day.

![Flow of Joiner account provisioning: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** identity, okta, onboarding, access-management

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/joiner-account-provisioning/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin joiner-account-provisioning` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

New starters arrive to find no account, or an account with access copied from a colleague. The details sit in an HR sheet, IT reads them by hand, and nobody can say later who approved administrator rights.

**Who it helps:** IT administrators, People operations, Security teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| IT retypes names into the identity provider | Accounts are created from the joiner row, with a free login chosen |
| Access is copied from whoever sat nearby | Groups come from a role matrix, and privileged roles need approval |
| Accounts are live weeks early or missing on day one | Accounts stay staged and are activated on the start date |

## How it works

**Trigger.** Every day at 06:00.

1. **Read the sheets** (trigger). Joiners, role matrix and log.
2. **Search Okta** (fetch). One search for old accounts, taken logins and managers.
3. **Plan** (logic). Decides per joiner what to do and why.
4. **Approve privileged roles** (human). IT confirms before the account exists.
5. **Create or activate** (action). Creates staged, or activates on the start date.
6. **Tell the manager** (action). Email with the login and state.
7. **Open a ticket** (action). One ticket per blocked joiner and reason.
8. **Log** (store). Every result, including refusals.

### Decision rules

- Joiners are handled from 7 days before the start date. Activated ones are skipped.
- A start date more than 14 days past is blocked, and so is a date that does not exist.
- Name, personal email, department, title and manager are required. Contractors also need an end date.
- The role row matches department and title, else department and *. No row means blocked.
- The manager must have an active account.
- The login is first.last with accents removed; a taken login gets 2, 3 and so on. Other scripts go to a person.
- An account with the same employee id is activated if staged and due, sent to a person if deactivated, and otherwise left alone.
- Privileged roles need approval; a refusal is logged and not asked again.
- A block is ticketed once per reason.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `joiners` | array | Joiners tab | yes | Employee id, name, personal email, department, title, manager, start date, type, end date |
| `roles` | array | Roles tab | yes | Department, title or *, group ids split by ;, privileged |
| `log` | array | Provisioning tab | no | What earlier runs did |
| `accounts` | array | Okta | yes | Matches by employee number, login and manager |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `plans` | array | Okta, Jira, Gmail and the log | create, approve, activate or block |
| `summary` | text | Slack |  |

### Example

A morning with one of each: create, approve, activate, block.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-06T06:00:00.000Z",
  "joiners": [
    {
      "employeeId": "E101",
      "firstName": "Zoë",
      "lastName": "Okafor",
      "personalEmail": "e101@example.net",
      "department": "Engineering",
      "title": "Engineer",
      "managerEmail": "grace@example.com",
      "startDate": "2026-01-12",
      "type": "employee",
      "endDate": ""
    },
    {
      "employeeId": "E102",
      "firstName": "Ivan",
      "lastName": "Petrov",
      "personalEmail": "e102@example.net",
      "department": "Engineering",
      "title": "Platform Admin",
      "managerEmail": "grace@example.com",
      "startDate": "2026-01-12",
      "type": "employee",
      "endDate": ""
    },
    {
      "employeeId": "E103",
      "firstName": "Mary",
      "lastName": "Atieno",
      "personalEmail": "e103@example.net",
      "department": "Engineering",
      "title": "Engineer",
      "managerEmail": "grace@example.com",
      "startDate": "2026-01-06",
      "type": "employee",
      "endDate": ""
    },
    {
      "employeeId": "E104",
      "firstName": "Sam",
      "lastName": "Lee",
      "personalEmail": "e104@example.net",
      "department": "Sales",
      "title": "Rep",
      "managerEmail": "grace@example.com",
      "startDate": "2026-01-12",
      "type": "employee",
      "endDate": ""
    }
  ],
  "log": [
    {
      "employeeId": "E103",
      "login": "mary.atieno@example.com",
      "status": "staged",
      "reason": ""
    }
  ],
  "roles": [
    {
      "department": "Engineering",
      "title": "*",
      "groups": "00g-eng;00g-vpn",
      "privileged": false
    },
    {
      "department": "Engineering",
      "title": "Platform Admin",
... 30 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "plans": [
    {
      "action": "create",
      "employeeId": "E101",
      "login": "zoe.okafor2@example.com",
      "manager": "grace@example.com",
      "status": "staged",
      "url": "https://example.okta.com/api/v1/users?activate=false",
      "body": {
        "profile": {
          "firstName": "Zoë",
          "lastName": "Okafor",
          "login": "zoe.okafor2@example.com",
          "email": "zoe.okafor2@example.com",
          "secondEmail": "e101@example.net",
          "employeeNumber": "E101",
          "department": "Engineering",
          "title": "Engineer",
          "manager": "grace@example.com"
        },
        "groupIds": [
          "00g-eng",
          "00g-vpn"
        ]
      },
      "question": "",
      "subject": "Account for Zoë Okafor",
      "text": "zoe.okafor2@example.com was created for Zoë Okafor with 2 group(s). It stays inactive until 2026-01-12."
    },
    {
      "action": "approve",
      "employeeId": "E102",
      "login": "ivan.petrov@example.com",
      "manager": "grace@example.com",
      "status": "staged",
      "url": "https://example.okta.com/api/v1/users?activate=false",
      "body": {
        "profile": {
          "firstName": "Ivan",
          "lastName": "Petrov",
          "login": "ivan.petrov@example.com",
          "email": "ivan.petrov@example.com",
          "secondEmail": "e102@example.net",
          "employeeNumber": "E102",
          "department": "Engineering",
          "title": "Platform Admin",
          "manager": "grace@example.com"
        },
        "groupIds": [
... 28 more lines in cases.json
```

</details>

## Set it up

1. Create tabs Joiners (employeeId, firstName, lastName, personalEmail, department, title, managerEmail, startDate, type, endDate), Roles (department, title, groups, privileged) and Provisioning (employeeId, login, status, reason, oktaId, at).
2. Add a header credential named Authorization with the value SSWS and your Okta API token.
3. Set oktaUrl and domain in Settings and connect Google Sheets, Slack, Gmail and Jira.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Read joiners | googleSheets | yes |
| Read role matrix | googleSheets | yes |
| Read provisioning log | googleSheets | yes |
| Wait for the sheets | merge | no |
| Shortlist due joiners | code | no |
| Anyone due? | if | no |
| Search Okta | httpRequest | yes |
| Build input | code | no |
| Plan each joiner | code (logic.js) | no |
| Anything to report? | if | no |
| Post morning summary | slack | yes |
| One item per joiner | splitOut | no |
| Route by action | switch | no |
| Create account | httpRequest | yes |
| Record account | googleSheets | yes |
| Tell manager | gmail | yes |
| Ask IT to approve | slack | yes |
| Approved? | if | no |
| Create privileged account | httpRequest | yes |
| Record privileged account | googleSheets | yes |
| Tell privileged manager | gmail | yes |
| Record refusal | googleSheets | yes |
| Activate account | httpRequest | yes |
| Record activation | googleSheets | yes |
| Tell manager it is live | gmail | yes |
| Open HR ticket | jira | yes |
| Record block | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `OKTA_AUTHORIZATION`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DOMAIN`, `IT_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LEAD_DAYS`, `OKTA_URL`, `SHEET_ID`.

```bash
python3 automations/security-it/joiner-account-provisioning/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin joiner-account-provisioning -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/joiner-account-provisioning` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read the sheets | Google Sheets | Google Sheets |
| Search Okta | HTTP | Webhooks by Zapier |
| Plan | HTTP to serve.py | Webhooks to serve.py |
| Approve privileged roles | Slack | Slack |
| Create or activate | HTTP | Okta |
| Tell the manager | Gmail | Gmail |
| Open a ticket | Jira | Jira |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Okta or the sheets are unavailable | The run fails before any change and the next morning repeats it |
| An account was created but the log write failed | The next run finds it by employee number and does not create a second one; the manager email is not resent |
| Nobody answers the approval | It counts as no and is logged as declined. Delete the log row to ask again |
| More than 200 accounts match the search | Only the first page is read. Run in smaller batches |

**Running it twice.** Accounts are matched by employee number before anything is created, and the log records activated, declined and blocked joiners.

**Security and privacy.** The Okta token needs user management only. Personal email addresses stay in the sheet and Okta. Privileged groups need a person.

**Limits.** Creates Okta accounts and group memberships; downstream apps follow from Okta app assignments. Movers and leavers are not handled. Dates in the sheet must be text.

## Measure it

- Accounts ready on the start date
- Days from HR entry to account
- Joiners blocked by reason
- Privileged approvals refused

## Sources

- [Okta Lifecycle Management](https://www.okta.com/products/lifecycle-management/). The usual answer: HR system as source of truth, which smaller teams often do not have connected.
- [Okta Users API](https://developer.okta.com/docs/api/openapi/okta-management/management/tag/User/). Create with activate, and group ids at creation.
- [Okta user lifecycle API](https://developer.okta.com/docs/api/openapi/okta-management/management/tag/UserLifecycle/). Activation.
