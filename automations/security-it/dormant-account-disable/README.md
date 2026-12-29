# Disable accounts that have stopped signing in, with warning and approval

Finds idle Entra ID users each week, warns them and their manager, disables after a grace period once approved, and refuses to act when the data looks wrong.

![Flow of Disable accounts that have stopped signing in, with warning and approval: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** security, identity, entra-id, access-hygiene

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/dormant-account-disable/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin dormant-account-disable` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Accounts of people who moved on, contractors and old guests stay enabled for years and are a favourite target. Cleaning them up by script is risky: one missing permission makes every account look unused, and break-glass accounts are idle by design.

**Who it helps:** IT administrators, Security teams on Microsoft 365.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody exports sign-in dates now and then | A weekly run sorts every account |
| Accounts are disabled without notice and tickets follow | The owner and manager get 14 days notice, and signing in cancels it |
| A script disables service or emergency accounts | Group, sheet and name exemptions, and privileged accounts are only reported |
| Missing data disables everyone | Coverage and batch size checks stop the run |

## How it works

**Trigger.** Mondays.

1. **Weekly run** (trigger). Mondays.
2. **Read directory and history** (fetch). Users with sign-in activity, two groups, two sheet tabs.
3. **Sort the accounts** (decision). Warn, disable, clear, restore, flag or leave alone.
4. **Warn** (action). Mail to the user with the manager copied.
5. **Approve** (human). One Slack approval for the batch.
6. **Disable** (action). accountEnabled false and sessions revoked.
7. **Remember and report** (store). History rows and notes for IT.

### Decision rules

- Idle means days since the last successful sign-in, else the latest attempt, else creation. Members 90 days, guests 60.
- Exempt group, unexpired sheet exemption and names starting svc- or sa- are skipped.
- Privileged and on-premises accounts are reported, never changed.
- Warn first. Disable only 14 days later, still idle, with approval. A sign-in clears the warning.
- Re-enabled by someone else: left alone for 60 days.
- Disabled for 90 days: listed once for deletion review. Nothing is deleted.
- Stop when under half of accounts older than 30 days have any sign-in data.
- Hold the batch when it is over five accounts and over 5% of enabled accounts.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `users` | array | Graph users with signInActivity | yes |  |
| `exemptIds, privilegedIds` | arrays | Two Entra groups | yes |  |
| `log` | array of {userId, stage, at} | History tab | no |  |
| `exemptions` | array of {userPrincipalName, until} | Exemptions tab | no |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `warn` | array | Email to user and manager |  |
| `disable` | array | Entra ID after approval |  |
| `records` | array | History tab |  |
| `report` | string | Slack |  |

### Example

recorded run: one warning, one disable request.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-28T08:00:00.000Z",
  "users": [
    {
      "id": "ama",
      "upn": "ama@example.com",
      "mail": "ama@example.com",
      "enabled": true,
      "guest": false,
      "synced": false,
      "created": "2024-10-19T08:00:00.000Z",
      "lastSuccess": "2026-12-26T08:00:00.000Z",
      "lastInteractive": "",
      "lastNonInteractive": ""
    },
    {
      "id": "kofi",
      "upn": "kofi@example.com",
      "mail": "kofi@example.com",
      "enabled": true,
      "guest": false,
      "synced": false,
      "created": "2024-10-19T08:00:00.000Z",
      "lastSuccess": "2026-08-30T08:00:00.000Z",
      "lastInteractive": "",
      "lastNonInteractive": ""
    },
    {
      "id": "esi",
      "upn": "esi@example.com",
      "mail": "esi@example.com",
      "enabled": true,
      "guest": false,
      "synced": false,
      "created": "2024-10-19T08:00:00.000Z",
      "lastSuccess": "2026-09-19T08:00:00.000Z",
      "lastInteractive": "",
      "lastNonInteractive": ""
    },
    {
      "id": "old",
      "upn": "old@example.com",
      "mail": "old@example.com",
      "enabled": false,
      "guest": false,
      "synced": false,
      "created": "2024-10-19T08:00:00.000Z",
      "lastSuccess": "2026-06-11T08:00:00.000Z",
      "lastInteractive": "",
      "lastNonInteractive": ""
    }
  ],
  "exemptIds": [],
  "privilegedIds": [],
  "exemptions": [],
  "log": [
    {
      "userId": "esi",
      "stage": "warned",
      "at": "2026-12-14T08:00:00.000Z"
    },
    {
      "userId": "old",
      "stage": "disabled",
      "at": "2026-09-19T08:00:00.000Z"
    }
  ],
  "settings": {
    "memberDays": 90,
    "guestDays": 60,
... 13 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "stop": "",
  "warn": [
    {
      "id": "kofi",
      "userPrincipalName": "kofi@example.com",
      "mail": "kofi@example.com",
      "idle": 120,
      "text": "The account kofi@example.com has not been used for 120 days. Sign in before 2027-01-11 to keep it. After that it is disabled, not deleted, and IT can turn it back on."
    }
  ],
  "disable": [
    {
      "id": "esi",
      "userPrincipalName": "esi@example.com",
      "idle": 100
    }
  ],
  "records": [
    {
      "userId": "old",
      "userPrincipalName": "old@example.com",
      "stage": "flagged",
      "at": "2026-12-28T08:00:00.000Z"
    }
  ],
  "report": "Review for deletion: old@example.com, disabled 100 days ago.",
  "approvalText": "Disable 1 account(s) warned at least 14 days ago and still unused?\n- esi@example.com (idle 100 days)",
  "summary": "3 enabled account(s): 1 to warn, 1 to disable, 1 note(s)."
}
```

</details>

## Set it up

1. Register an app with User.Read.All, AuditLog.Read.All, GroupMember.Read.All, User.EnableDisableAccount.All, User.RevokeSessions.All and Mail.Send. Reading sign-in activity needs Entra ID P1 or P2.
2. Create the two groups and put break-glass accounts in the exempt one.
3. Create a Google Sheet with tabs History (userId, userPrincipalName, stage, at) and Exemptions (userPrincipalName, until, reason).
4. Run once with the Slack approval declined and check the warning list before letting warnings out.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Start the clock | code | no |
| List users | httpRequest | yes |
| List exempt members | httpRequest | yes |
| List privileged members | httpRequest | yes |
| Read history | googleSheets | yes |
| Read exemptions | googleSheets | yes |
| Wait for everything | merge | no |
| Build input | code | no |
| Sort the accounts | code (logic.js) | no |
| Data usable? | if | no |
| Say why nothing happened | slack | yes |
| One per warning | splitOut | no |
| Look up their manager | httpRequest | yes |
| Send the warning | httpRequest | yes |
| Record warning | googleSheets | yes |
| Anything to disable? | if | no |
| Ask to disable | slack | yes |
| Disable approved? | if | no |
| List approved accounts | code | no |
| Disable the account | httpRequest | yes |
| End their sessions | httpRequest | yes |
| Record disable | googleSheets | yes |
| Note the refusal | slack | yes |
| One per state change | splitOut | no |
| Record state | googleSheets | yes |
| Anything to tell IT? | if | no |
| Report to IT | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `GRAPH_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DELETE_REVIEW_DAYS`, `EXEMPT_GROUP_ID`, `GRACE_DAYS`, `GUEST_DAYS`, `MAX_DISABLE_FLOOR`, `MAX_DISABLE_PCT`, `MEMBER_DAYS`, `MIN_SIGNIN_COVERAGE`, `NEW_ACCOUNT_DAYS`, `PRIVILEGED_GROUP_ID`, `RESTORE_GRACE_DAYS`, `SENDER_MAILBOX`, `SERVICE_PREFIXES`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/security-it/dormant-account-disable/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin dormant-account-disable -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/dormant-account-disable` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekly run | Scheduler | Schedule by Zapier |
| Read directory and history | HTTP, Google Sheets | Webhooks, Google Sheets |
| Sort the accounts | HTTP to serve.py | Webhooks to serve.py |
| Warn | HTTP | Webhooks by Zapier |
| Approve | Slack | Slack |
| Disable | HTTP | Webhooks by Zapier |
| Remember and report | Google Sheets, Slack | Google Sheets, Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| No licence or permission for sign-in data | The coverage check stops the run |
| More users or members than one page | The run fails rather than work on part of the directory. Add paging |
| Nobody approves | Nothing is disabled; asked again next week |
| A warning is not delivered | Check the sender mailbox. The approval list is the last check before disabling |

**Running it twice.** Each stage is written to the History tab and read back, so a second run does not warn or flag twice.

**Security and privacy.** The app registration can disable users, so keep its secret safe and give it no more than it needs. Editors of the sheet can exempt accounts; limit who can edit.

**Limits.** Looks at sign-ins to Entra ID only. An account used solely by local passwords elsewhere looks idle. Accounts created before April 2020 may lack old dates. One page of 500 users without paging. Microsoft lists no application permission for reading a user's manager, so check that your token can; if not, the warning goes to the user only. Disabling an account that holds an admin role also needs a directory role on the app.

## Measure it

- Enabled accounts idle past the limit
- Accounts disabled per month
- Re-enable requests after disabling

## Sources

- [Microsoft Entra: manage inactive user accounts](https://learn.microsoft.com/en-us/entra/identity/monitoring-health/howto-manage-inactive-user-accounts). Queries, permissions, licence, 90 to 180 day window.
- [Graph signInActivity resource](https://learn.microsoft.com/en-us/graph/api/resources/signinactivity?view=graph-rest-1.0). Attempt and success dates and their history limits.
