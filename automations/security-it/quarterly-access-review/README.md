# Run the quarterly access review as a tracked campaign

Opens a review each quarter from live Okta data, asks each application owner about each account, removes what they reject, confirms it is gone and sends the evidence.

![Flow of Run the quarterly access review as a tracked campaign: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** security, compliance, access-review, okta, audit

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/quarterly-access-review/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin quarterly-access-review` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Access reviews are exported to spreadsheets, mailed around and chased by hand. Reviewers see a list of names with no context, approve their own access, or never answer. Rejected accounts are not removed, and at audit time there is no record showing who decided what and whether it happened.

**Who it helps:** Security and compliance teams, IT managers preparing for SOC 2 or ISO 27001, Application owners.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Exports from each system are pasted into one sheet | Accounts and recent sign-ins are read from Okta for every listed app |
| Reviewers approve long lists with no context | Each line carries flags for leavers, unknown accounts, unused access, privileged roles and conflicts |
| Somebody chases reviewers by hand | A reminder on day 7, the backup on day 14, and closure with listed exceptions on day 21 |
| A revoke decision is never carried out | It is removed from the app and counted only once the account is really gone |

## How it works

**Trigger.** Every weekday. Each run works out whether to open, follow up, close or do nothing.

1. **Wake each weekday** (trigger). One schedule drives the whole campaign.
2. **Read state and access** (fetch). Campaign tabs, roster, app users and 90 days of sign-ins.
3. **Work out the phase** (logic). Flags accounts, or reads decisions and elapsed days.
4. **Open** (action). Writes one line per account, mails each reviewer, alerts security about leavers.
5. **Reviewers decide** (human). keep or revoke, signed with their address.
6. **Remove rejected access** (action). Unassigns the account from the Okta app and retries until it is gone.
7. **Chase and escalate** (action). Day 7 reviewer, day 14 backup.
8. **Close with evidence** (store). Mails counts and exceptions and records closure.

### Decision rules

- A campaign is named after the quarter and opens once; a closed quarter does not reopen.
- Unknown to HR or left: suggest revoke. No sign-in for 90 days on an account older than 90 days: suggest revoke.
- Listed service accounts, admin or owner roles, conflicting app pairs and unknown usage: suggest check.
- A sign-in list of 1000 or more is cut off, so missing use means unknown, not unused.
- Nobody reviews their own access: the backup takes it, and a decision signed by the account's owner or unsigned does not count.
- Reminder once from day 7 to day 13, escalation once from day 14, closure on day 21 or as soon as nothing is left.
- A removal is confirmed only when the account no longer appears.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `apps` | array of {app, appId, reviewer, backup} | Apps tab | yes |  |
| `accounts, lastUse, truncated` | arrays | Okta application users and System Log | yes |  |
| `roster` | array of {email, status} | Roster tab | yes |  |
| `items, events` | arrays | Items and Events tabs | no | Reviewers fill decision and decidedBy |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `phase` | open, followup, close or idle | Routing |  |
| `newItems` | array | Items tab |  |
| `emails` | array | Reviewers, backups or auditor |  |
| `revocations` | array | Okta |  |
| `events` | array | Events tab |  |

### Example

recorded run: opens the quarter.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "apps": [
    {
      "app": "Payroll",
      "appId": "0oaPAYROLL",
      "reviewer": "ines.marin@example.com",
      "backup": "raj.patel@example.com"
    },
    {
      "app": "Bank portal",
      "appId": "0oaBANK",
      "reviewer": "raj.patel@example.com",
      "backup": "ines.marin@example.com"
    }
  ],
  "accounts": [
    {
      "appId": "0oaPAYROLL",
      "userId": "00u1",
      "username": "ines.marin@example.com",
      "role": "admin",
      "created": "2025-01-10T00:00:00.000Z"
    },
    {
      "appId": "0oaPAYROLL",
      "userId": "00u2",
      "username": "sam.okoro@example.com",
      "role": null,
      "created": "2025-01-10T00:00:00.000Z"
    },
    {
      "appId": "0oaPAYROLL",
      "userId": "00u3",
      "username": "ci-bot@example.com",
      "role": null,
      "created": "2025-01-10T00:00:00.000Z"
    },
    {
      "appId": "0oaBANK",
      "userId": "00u1",
      "username": "ines.marin@example.com",
      "role": null,
      "created": "2025-01-10T00:00:00.000Z"
    },
    {
      "appId": "0oaBANK",
      "userId": "00u4",
      "username": "lee.wong@example.com",
      "role": null,
      "created": "2025-01-10T00:00:00.000Z"
    }
  ],
  "lastUse": [
    {
      "appId": "0oaPAYROLL",
      "userId": "00u1"
    },
    {
      "appId": "0oaPAYROLL",
      "userId": "00u3"
    },
    {
      "appId": "0oaBANK",
      "userId": "00u1"
    }
  ],
  "truncated": [],
  "roster": [
    {
... 31 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "phase": "open",
  "campaign": "2026-Q4",
  "day": 0,
  "newItems": [
    {
      "campaign": "2026-Q4",
      "itemId": "2026-Q4:0oaBANK:00u1",
      "app": "Bank portal",
      "appId": "0oaBANK",
      "userId": "00u1",
      "username": "ines.marin@example.com",
      "role": "",
      "flags": "also has Payroll",
      "suggestion": "check",
      "reviewer": "raj.patel@example.com",
      "decision": "",
      "decidedBy": ""
    },
    {
      "campaign": "2026-Q4",
      "itemId": "2026-Q4:0oaBANK:00u4",
      "app": "Bank portal",
      "appId": "0oaBANK",
      "userId": "00u4",
      "username": "lee.wong@example.com",
      "role": "",
      "flags": "no sign-in for 90 days",
      "suggestion": "revoke",
      "reviewer": "raj.patel@example.com",
      "decision": "",
      "decidedBy": ""
    },
    {
      "campaign": "2026-Q4",
      "itemId": "2026-Q4:0oaPAYROLL:00u1",
      "app": "Payroll",
      "appId": "0oaPAYROLL",
      "userId": "00u1",
      "username": "ines.marin@example.com",
      "role": "admin",
      "flags": "privileged role, also has Bank portal",
      "suggestion": "check",
      "reviewer": "raj.patel@example.com",
      "decision": "",
      "decidedBy": ""
    },
    {
      "campaign": "2026-Q4",
      "itemId": "2026-Q4:0oaPAYROLL:00u2",
... 50 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Apps (app, appId, reviewer, backup), Roster (email, status), Items (campaign, itemId, app, appId, userId, username, role, flags, suggestion, reviewer, decision, decidedBy) and Events (campaign, event, itemId, at).
2. Create an Okta API token and set the header value to SSWS followed by the token.
3. Set service accounts, conflicting app pairs, auditor address and Slack channel in Settings.
4. Run the first campaign with removals disabled and compare the list with the apps.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Start the clock | code | no |
| Read events | googleSheets | yes |
| Read items | googleSheets | yes |
| Read roster | googleSheets | yes |
| Read apps | googleSheets | yes |
| List app accounts | httpRequest | yes |
| List sign-ins | httpRequest | yes |
| Wait for state | merge | no |
| Build input | code | no |
| Run the campaign | code (logic.js) | no |
| Route by phase | switch | no |
| One per new item | splitOut | no |
| Add review items | googleSheets | yes |
| One per review request | splitOut | no |
| Ask reviewers | gmail | yes |
| Leavers with access? | if | no |
| Alert security | slack | yes |
| One per opening event | splitOut | no |
| Record opening | googleSheets | yes |
| One per removal | splitOut | no |
| Remove app access | httpRequest | yes |
| One per chaser | splitOut | no |
| Chase reviewers | gmail | yes |
| One per follow-up event | splitOut | no |
| Record follow-up | googleSheets | yes |
| One per report | splitOut | no |
| Send the evidence | gmail | yes |
| Announce closure | slack | yes |
| One per closing event | splitOut | no |
| Record closure | googleSheets | yes |
| Nothing due | noOp | no |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `OKTA_AUTH_HEADER`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `AUDITOR`, `CLOSE_DAY`, `CONFLICTS`, `ESCALATE_DAY`, `OKTA_URL`, `REMIND_DAY`, `SERVICE_ACCOUNTS`, `SHEET_ID`, `SLACK_CHANNEL`, `UNUSED_DAYS`.

```bash
python3 automations/security-it/quarterly-access-review/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin quarterly-access-review -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/quarterly-access-review` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Wake each weekday | Scheduler | Schedule by Zapier |
| Read state and access | Google Sheets, HTTP | Google Sheets, Webhooks |
| Work out the phase | HTTP to serve.py | Webhooks to serve.py |
| Open | Google Sheets, Gmail, Slack | Google Sheets, Gmail, Slack |
| Reviewers decide | Google Sheets | Google Sheets |
| Remove rejected access | HTTP | Webhooks by Zapier |
| Chase and escalate | Gmail | Gmail |
| Close with evidence | Gmail, Google Sheets | Gmail, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| An app user list cannot be read or has 500 or more entries | The run stops. Guessing would mark accounts as removed. Add pagination before using larger apps |
| A removal fails or the app is group-assigned | The account stays, is retried daily and appears as an exception at closure |
| A run is missed | The next run acts on elapsed days |
| Accounts created outside Okta | Not seen. List those systems separately |

**Running it twice.** Opening, reminder, escalation, confirmation and closure are recorded as events and not repeated. Removal is repeated only while the account still exists.

**Security and privacy.** Sheet editors can write decisions, so limit who can edit and check the sheet's version history; decidedBy is not authenticated. The Okta token can remove app assignments.

**Limits.** Reviews Okta application assignments only, not permissions inside an app. Sign-in data shows single sign-on use, not use through API keys or local passwords. Roles come from the app profile field "role", which not every app sends.

## Measure it

- Days to close a campaign
- Share of accounts removed
- Exceptions at closure
- Leaver accounts found per quarter

## Sources

- [Okta API: list application users](https://developer.okta.com/docs/api/openapi/okta-management/management/tags/applicationusers/other/listapplicationusers). Paging limit of 500 and the unassign operation.
- [Okta System Log query](https://developer.okta.com/docs/reference/system-log-query/). Filters, paging and 90 day retention.
- [Zluri: user access review pain points](https://www.zluri.com/eye-on-identity/user-access-reviews-pain-points-how-to-fix). How teams run reviews today.
