# Respond to a leaked secret before someone else uses it

Takes a GitHub secret scanning alert, grades it by validity and exposure, revokes or assigns rotation, then checks at the deadline that the credential is really dead.

![Flow of Respond to a leaked secret before someone else uses it: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** security, secrets, github, incident-response

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/leaked-secret-response/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin leaked-secret-response` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Secret scanning finds the leak in seconds, and then the alert sits. Nobody knows who owns the credential, whether it still works or how urgent it is. Deleting the line from the code does not help, because the value stays in history and keeps working until the provider revokes it.

**Who it helps:** Security engineers, Platform and DevOps teams, Engineering leads with a GitHub organisation.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| An alert arrives with no owner | A playbook tab names the owner and the rotation steps for each secret type |
| Every alert looks equally urgent | Validity, public exposure and provider criticality set a severity and a deadline |
| Revoking means copying the secret into another tool | A GitHub token can be revoked from one approval without anyone seeing it |
| The ticket is closed because the line was deleted | The alert is closed only when GitHub reports the credential inactive |

## How it works

**Trigger.** GitHub secret_scanning_alert webhook (created, reopened, publicly leaked or validated).

1. **Receive the alert** (trigger). Only alerts from your organisation are handled.
2. **Claim it** (store). A repeated delivery does nothing.
3. **Gather facts** (fetch). Alert, locations, repository visibility, first commit and the playbook tab.
4. **Grade the leak** (logic). Severity, route, deadline and owner.
5. **Tell the owner** (action). Posts the rotation steps to the owning team.
6. **Approve revocation** (human). Revoking breaks whatever still uses the token.
7. **Revoke** (action). Sends a GitHub token to the revocation endpoint.
8. **Wait and check** (decision). Reads the alert again at the deadline.
9. **Close or escalate** (action). Resolves the alert only when the credential is inactive; otherwise escalates.

### Decision rules

- Validity inactive: P4, close the alert.
- All locations in test, fixture, example or docs folders, not verified active and not public: P3, ask the owner to confirm.
- Active: P1 if public or the provider is critical, else P2.
- Validity unknown: public gives P1 if critical else P2; private gives P2 if critical else P3.
- Public means a public repository or GitHub's publicly_leaked flag.
- Deadlines: P1 60 minutes, P2 4 hours, P3 24 hours.
- The playbook row with the longest matching secret type wins. Only rows with revoker github are revoked automatically.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `alert` | {secretType, validity, publiclyLeaked, bypassedBy, state, createdAt} | GitHub API | yes | Read with the value hidden |
| `visibility and locations` | text and array of {type, path} | GitHub API | yes |  |
| `author and committedAt` | text | Commit API | no |  |
| `playbooks` | array of {secretType, provider, owner, channel, revoker, critical, steps} | Google Sheet | yes | secretType is a prefix; * is the fallback |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `severity` | P1 to P4 | Slack, Jira and database |  |
| `route` | revoke, rotate, review or close | Routing |  |
| `deadlineMinutes` | number | Wait step |  |
| `owner and message` | text | Owner channel |  |

### Example

recorded run: active token, critical provider, private repo.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "repo": "example-org/billing-service",
  "number": 42,
  "action": "created",
  "alert": {
    "secretType": "github_personal_access_token",
    "validity": "active",
    "publiclyLeaked": false,
    "bypassedBy": "dana-reyes",
    "state": "open",
    "createdAt": "2026-12-29T07:05:00Z",
    "url": "https://github.com/example-org/billing-service/security/secret-scanning/42"
  },
  "visibility": "private",
  "locations": [
    {
      "type": "commit",
      "path": "deploy/release.sh"
    }
  ],
  "author": "dana-reyes",
  "committedAt": "2026-12-28T06:30:00Z",
  "playbooks": [
    {
      "secretType": "github_",
      "provider": "GitHub",
      "owner": "platform-team",
      "channel": "#platform",
      "revoker": "github",
      "critical": "yes",
      "steps": "Create a new fine-grained token with the same scopes and update the deploy secret."
    },
    {
      "secretType": "*",
      "provider": "Unknown",
      "owner": "security-team",
      "channel": "#security",
      "revoker": "manual",
      "critical": "no",
      "steps": "Find the owner, rotate, then disable the old value."
    }
  ],
  "settings": {
    "securityChannel": "#security",
    "securityOwner": "security-team"
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "severity": "P1",
  "route": "revoke",
  "deadlineMinutes": 60,
  "owner": "platform-team",
  "ownerChannel": "#platform",
  "exposureHours": 26,
  "reasons": [
    "Validity reported by GitHub: active",
    "Repository is private",
    "GitHub keys are marked critical",
    "Push protection was bypassed by dana-reyes"
  ],
  "steps": "Create a new fine-grained token with the same scopes and update the deploy secret.",
  "summary": "P1 leaked github_personal_access_token in example-org/billing-service (alert #42)",
  "message": "P1 leaked github_personal_access_token in example-org/billing-service (alert #42). Exposed for 26 hour(s) by dana-reyes.\n- Validity reported by GitHub: active\n- Repository is private\n- GitHub keys are marked critical\n- Push protection was bypassed by dana-reyes\nOwner: platform-team\nDo now: Create a new fine-grained token with the same scopes and update the deploy secret.\nhttps://github.com/example-org/billing-service/security/secret-scanning/42"
}
```

</details>

## Set it up

1. Run schema.sql on a Postgres database.
2. Create a Google Sheet tab Playbooks with columns secretType, provider, owner, channel, revoker, critical (yes or no), steps. Add a * row.
3. Add an organisation webhook for Secret scanning alerts, and a GitHub token that can read and update those alerts and read contents.
4. Set organisation, channels and Jira IDs in Settings and connect GitHub, Google Sheets, Slack, Jira and Postgres.
5. Test with an already revoked token before relying on it.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Secret scanning webhook | webhook | yes |
| Settings | set | no |
| Check the event | code | no |
| Alert to handle? | if | no |
| Claim the alert | postgres | yes |
| First delivery? | if | no |
| Read the alert | httpRequest | yes |
| Read the locations | httpRequest | yes |
| Read the repository | httpRequest | yes |
| Read playbooks | googleSheets | yes |
| Wait for facts | merge | no |
| Find the commit | code | no |
| Commit known? | if | no |
| Read the commit | httpRequest | yes |
| Build input | code | no |
| Grade the leak | code (logic.js) | no |
| Tell the owner | slack | yes |
| Route the response | switch | no |
| Ask to revoke | slack | yes |
| Revoke approved? | if | no |
| Fetch the secret value | httpRequest | yes |
| Revoke at GitHub | httpRequest | yes |
| Open incident | jira | yes |
| Mark notified | postgres | yes |
| Wait for the deadline | wait | no |
| Check the alert again | httpRequest | yes |
| Contained? | if | no |
| Still open? | if | no |
| Resolve the alert | httpRequest | yes |
| Record contained | postgres | yes |
| Report containment | slack | yes |
| Escalate | slack | yes |
| Record escalation | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `GITHUB_ORG`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `SECURITY_CHANNEL`, `SECURITY_OWNER`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/security-it/leaked-secret-response/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin leaked-secret-response -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/leaked-secret-response` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the alert | Webhooks | Webhooks by Zapier |
| Claim it | Postgres | PostgreSQL |
| Gather facts | HTTP, Google Sheets | Webhooks, Google Sheets |
| Grade the leak | HTTP to serve.py | Webhooks to serve.py |
| Tell the owner | Slack | Slack |
| Approve revocation | Slack | Slack |
| Revoke | HTTP | Webhooks by Zapier |
| Wait and check | Sleep and Router | Delay and Paths |
| Close or escalate | HTTP, Slack | Webhooks, Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The secret type has no playbook row | It goes to the security channel and says so |
| GitHub cannot check validity for this type | It is graded as unknown, and the deadline check escalates unless a person resolves the alert |
| The revocation request fails | The run stops with an error. The owner already has the steps |
| n8n restarts during a long wait | n8n stores waiting executions; the Python and Rust versions lose the wait and must run under a supervisor |

**Running it twice.** A claim row per alert and action stops repeated deliveries. A run that died before notifying can be claimed again after 15 minutes.

**Security and privacy.** The secret is read only after approval, sent only to GitHub's revocation endpoint and never posted. Turn off saved execution data for this workflow, because n8n would otherwise keep that response. GitHub cannot be verified by the webhook node, so keep the path private; a forged event can only make the workflow reread a real alert.

**Limits.** A 202 from the revocation endpoint means queued, which is why the alert is checked again. Other providers are rotated by hand. Provider audit logs are not searched for misuse; the closing message asks a person to do it.

## Measure it

- Minutes from alert to owner notified
- Share contained before the deadline
- Open alerts older than a week

## Sources

- [GitHub REST API: secret scanning](https://docs.github.com/en/rest/secret-scanning/secret-scanning). Alert fields, locations and resolution.
- [GitHub REST API: revoke a list of credentials](https://docs.github.com/en/rest/credentials/revoke). Accepted token types, no authentication, 202.
- [freeCodeCamp: how to fix a leaked API key](https://www.freecodecamp.org/news/how-to-fix-a-leaked-api-key). The revoke, replace, check logs order.
