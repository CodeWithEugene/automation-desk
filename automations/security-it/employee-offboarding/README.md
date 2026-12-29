# Offboard a leaver and prove the accounts are closed

Takes a leaver from HR, lists what they hold, gets the plan approved, acts at the leaving time, then re-reads every system to confirm the access is gone.

![Flow of Offboard a leaver and prove the accounts are closed: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** security, identity, offboarding, okta, google-workspace

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/employee-offboarding/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin employee-offboarding` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Offboarding is a checklist run by hand across the identity provider, mail, files, code hosting and hardware. A step gets skipped, app tokens keep working after the account is suspended, files vanish with the mailbox, and nobody can show an auditor when access ended. A resignation that was withdrawn can still be processed by a ticket raised weeks earlier.

**Who it helps:** IT operations, Security teams, People operations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| IT finds out what the person had by asking around | Accounts, apps, roles, owned keys and hardware are collected into one plan |
| Accounts are closed days early or days late | The run waits for the leaving time; involuntary leavers are closed at once |
| Suspension leaves sessions and tokens alive | Sessions and OAuth tokens are revoked and both systems are read again |
| Shared keys and documents have no owner afterwards | Each owned item gets a named successor, and secrets are flagged for rotation |

## How it works

**Trigger.** HR system posts {email, type: voluntary or involuntary, effectiveAt}.

1. **Take the request** (trigger). Checks the address domain and time format.
2. **Cross-check HR** (decision). The request must match a confirmed row in the leaver list.
3. **Inventory access** (fetch). Okta account, apps and admin roles, Google account, owned items and hardware.
4. **Plan** (logic). Chooses actions, a successor and manual tasks.
5. **Approve** (human). Privileged accounts go to a security approver.
6. **Wait and re-check** (decision). At the leaving time the HR row is read again.
7. **Close accounts** (action). Suspend, revoke, sign out, transfer Drive and remove from GitHub.
8. **Verify** (decision). Reads Okta and Google again and reports what is still open.
9. **Hand over and record** (store). A ticket for manual work and an audit row for every outcome.

### Decision rules

- No HR row, a status other than confirmed, or a different date or type than HR holds: block.
- Any failed read of Okta or Google blocks. An unread account is not an absent one.
- Involuntary runs at once; voluntary runs at effectiveAt.
- An Okta admin role or Google admin flag sends approval to security.
- Okta ACTIVE is suspended; any other live status is deactivated; SUSPENDED and DEPROVISIONED are left. Sessions are cleared unless deprovisioned.
- Google is suspended if not already, signed out, and Drive moved to the manager. A suspended, missing or self-named manager is replaced by the fallback account.
- Apps on the manual list, owned items and hardware become manual tasks. Keys, tokens and service accounts are flagged for rotation.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `request` | {email, type, effectiveAt} | HR webhook | yes |  |
| `hr` | leaver row or null | Leavers tab | yes | email, status, type, effectiveAt, managerEmail, githubLogin |
| `okta, roles, apps` | objects and arrays | Okta API | yes |  |
| `google, manager` | objects | Google Admin SDK | yes |  |
| `owned, assets` | arrays | Owned and Assets tabs | no |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | ready or blocked | Routing |  |
| `actions` | object | Okta, Google and GitHub |  |
| `manual` | array | Jira ticket |  |
| `successor` | text | Drive transfer |  |
| `message` | text | Approver and audit tab |  |

### Example

recorded run: ordinary resignation.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "request": {
    "email": "sam.okoro@example.com",
    "type": "voluntary",
    "effectiveAt": "2026-12-31T17:00:00Z"
  },
  "hr": {
    "status": "confirmed",
    "type": "voluntary",
    "effectiveAt": "2026-12-31T17:00:00Z",
    "managerEmail": "ines.marin@example.com",
    "githubLogin": "sam-okoro-ex"
  },
  "okta": {
    "id": "00uEXAMPLE1",
    "status": "ACTIVE"
  },
  "roles": [],
  "apps": [
    "Google Workspace",
    "Figma"
  ],
  "google": {
    "exists": true,
    "id": "111",
    "suspended": false,
    "isAdmin": false
  },
  "manager": {
    "id": "222",
    "suspended": false
  },
  "owned": [
    {
      "item": "deploy bot key",
      "kind": "API key",
      "successor": null
    }
  ],
  "assets": [
    {
      "asset": "MacBook Pro",
      "tag": "LT-204"
    }
  ],
  "readErrors": [],
  "settings": {
    "manualApps": [
      "Figma",
      "Notion",
      "Zoom"
    ],
    "fallbackOwner": "it-archive@example.com",
    "fallbackOwnerId": "100000000000000000000"
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "ready",
  "urgent": false,
  "privileged": false,
  "runAt": "2026-12-31T17:00:00Z",
  "successor": "ines.marin@example.com",
  "successorId": "222",
  "actions": {
    "okta": "suspend",
    "clearSessions": true,
    "suspendGoogle": true,
    "signOutGoogle": true,
    "transferDrive": true,
    "removeGithub": true
  },
  "manual": [
    "Remove the local account in Figma; single sign-on does not delete it",
    "Hand API key \"deploy bot key\" to ines.marin@example.com and rotate it",
    "Collect MacBook Pro (LT-204)"
  ],
  "warnings": [],
  "blockers": [],
  "message": "Offboard sam.okoro@example.com (voluntary) at 2026-12-31T17:00:00Z.\nAutomatic: suspend Okta; clear sessions and tokens; suspend Google; sign out Google; move Drive to ines.marin@example.com; remove sam-okoro-ex from GitHub\nBy hand: Remove the local account in Figma; single sign-on does not delete it\nBy hand: Hand API key \"deploy bot key\" to ines.marin@example.com and rotate it\nBy hand: Collect MacBook Pro (LT-204)"
}
```

</details>

## Set it up

1. Create a Google Sheet with tabs Leavers, Owned (owner, item, kind, successor), Assets (email, asset, tag) and Audit (email, outcome, detail, loggedAt).
2. Create an Okta API token (value for the header: SSWS followed by the token), a Google service account with directory, security and data transfer scopes, and a GitHub org token.
3. Set domain, Okta URL, organisation, channels, manual app list and fallback account in Settings.
4. Call the Data Transfer applications list once and check that the Drive application is named Drive and Docs. Google's docs do not confirm that name, and the run stops at the transfer if it differs.
5. Have HR's system post to the webhook and keep the Leavers tab current.
6. Run it on a test account first and check each system by hand.

### n8n

The workflow has 50 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| HR leaver webhook | webhook | yes |
| Settings | set | no |
| Check the request | code | no |
| Usable request? | if | no |
| Reject the request | slack | yes |
| Read HR record | googleSheets | yes |
| Find the leaver | code | no |
| Okta account | httpRequest | yes |
| Okta applications | httpRequest | yes |
| Okta admin roles | httpRequest | yes |
| Google account | httpRequest | yes |
| Manager account | httpRequest | yes |
| Read owned items | googleSheets | yes |
| Read hardware | googleSheets | yes |
| Wait for the inventory | merge | no |
| Build input | code | no |
| Plan the offboarding | code (logic.js) | no |
| Plan is safe? | if | no |
| Report the block | slack | yes |
| Log blocked | googleSheets | yes |
| Approve the plan | slack | yes |
| Approved? | if | no |
| Report refusal | slack | yes |
| Log refusal | googleSheets | yes |
| Wait for the leaving time | wait | no |
| Read HR record again | googleSheets | yes |
| Still leaving? | code | no |
| Unchanged? | if | no |
| Report withdrawal | slack | yes |
| Log withdrawal | googleSheets | yes |
| Suspend Okta? | if | no |
| Suspend Okta | httpRequest | yes |
| Deactivate Okta? | if | no |
| Deactivate Okta | httpRequest | yes |
| Sessions to clear? | if | no |
| Clear Okta sessions | httpRequest | yes |
| Suspend Google? | if | no |
| Suspend Google | httpRequest | yes |
| Google account? | if | no |
| Sign out Google | httpRequest | yes |
| Find Drive application | httpRequest | yes |
| Transfer Drive | httpRequest | yes |
| GitHub account? | if | no |
| Remove from GitHub | httpRequest | yes |
| Check Okta after | httpRequest | yes |
| Check Google after | httpRequest | yes |
| Verify | code | no |
| Open follow-up ticket | jira | yes |
| Report result | slack | yes |
| Log result | googleSheets | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `GOOGLE_ADMIN_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `OKTA_AUTH_HEADER`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `COMPANY_DOMAIN`, `FALLBACK_OWNER`, `FALLBACK_OWNER_ID`, `GITHUB_ORG`, `IT_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MANUAL_APPS`, `OKTA_URL`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/security-it/employee-offboarding/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin employee-offboarding -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/employee-offboarding` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Take the request | Webhooks | Webhooks by Zapier |
| Cross-check HR | Google Sheets and Router | Google Sheets and Filter |
| Inventory access | HTTP, Google Workspace | Webhooks, Google Workspace |
| Plan | HTTP to serve.py | Webhooks to serve.py |
| Approve | Slack | Slack |
| Wait and re-check | Sleep and Filter | Delay and Filter |
| Close accounts | HTTP, GitHub | Webhooks, GitHub |
| Verify | HTTP and Router | Webhooks and Paths |
| Hand over and record | Jira, Google Sheets | Jira, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The resignation is withdrawn while the run waits | The HR row is read again and nothing is changed |
| An account call fails halfway | The run stops with an error. Rerunning is safe because closed accounts are detected and skipped |
| A system still shows the account active | The report and ticket say NOT complete and the audit row says incomplete |
| Apps without single sign-on or on the manual list | They are only covered if listed; review the list against your app inventory |

**Running it twice.** Actions depend on the current state, so a second run skips suspended accounts. The Drive transfer and the follow-up ticket are repeated if the run is repeated.

**Security and privacy.** Nothing changes without approval. The HR webhook needs a header secret and every request is matched with the HR list. Okta and Google admin tokens are powerful, so give the workflow its own service accounts.

**Limits.** Covers Okta, Google Workspace and GitHub. It does not forward mail, remove Slack accounts or delete anything. The Drive transfer is asynchronous and its completion is not checked. A long wait depends on the runtime staying up; the Python and Rust versions lose it on restart. Okta says revoking sessions does not end sessions already created inside web or native apps.

## Measure it

- Hours from leaving time to verified closure
- Share of offboardings reported incomplete
- Manual items still open after a week

## Sources

- [Okta API: revoke all user sessions](https://developer.okta.com/docs/api/openapi/okta-management/management/tags/usersessions/other/revokeusersessions). The oauthTokens flag is off by default.
- [Okta API: suspend a user](https://developer.okta.com/docs/api/openapi/okta-management/management/tags/userlifecycle/other/suspenduser). Only active users can be suspended.
- [Google Admin SDK: users.signOut](https://developers.google.com/workspace/admin/directory/reference/rest/v1/users/signOut). Ends web and device sessions.
- [Google Data Transfer API: transfers](https://developers.google.com/workspace/admin/data-transfer/reference/rest/v1/transfers). Ownership transfer fields.
- [GitHub REST API: organisation members](https://docs.github.com/en/rest/orgs/members). Removing a membership.
