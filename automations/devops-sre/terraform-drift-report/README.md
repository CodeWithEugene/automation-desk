# Terraform drift report with secrets removed

Takes each workspace's plan from CI, removes sensitive values, sorts real drift from noise and unapplied code, keeps one GitHub issue per workspace and offers a revert only when applying is safe.

![Flow of Terraform drift report with secrets removed: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** terraform, drift, infrastructure-as-code, github, security

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/terraform-drift-report/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin terraform-drift-report` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A nightly plan that says "changes present" is soon ignored. It mixes someone's manual firewall change with timestamp noise, accepted autoscaling values and code that was merged but never applied. The raw plan JSON also holds passwords in plain text, so pasting it into a ticket or a chat is a leak of its own, and "just apply it" can destroy things.

**Who it helps:** Platform engineers, Cloud security teams, Teams running Terraform in CI.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every plan difference looks the same | Drift is ranked by severity and separated from unapplied code |
| Known and accepted differences alert every night | Exceptions with an expiry date are left out, and reported when they lapse |
| A new ticket or message for the same drift every run | One issue per workspace, commented on change, reminded weekly, closed when clean |
| Reverting means checking the whole plan by hand | A revert is offered only when the plan can do nothing but undo the risky drift |

## How it works

**Trigger.** A scheduled CI job runs terraform plan for each workspace and posts {workspace, exitCode, plan} where plan is terraform show -json.

1. **Receive the plan** (trigger). Checks the token, the workspace name and the plan format version.
2. **Mask and extract** (logic). Removes sensitive values and lists changed attributes and exposures.
3. **Explain risk** (ai). Claude describes what risky changes could do.
4. **Judge** (logic). Applies exceptions and noise, grades severity and decides the issue action.
5. **Keep one issue** (action). Opens, comments on or closes the workspace's GitHub issue and records it.
6. **Tell people** (action). Slack for drift; security channel and PagerDuty for exposures.
7. **Offer a revert** (human). Asks in Slack; a yes starts the apply workflow. No answer in 4 hours counts as no.

### Decision rules

- Critical: ingress newly open to 0.0.0.0/0 or ::/0, an S3 public access block switched off, or a data store deleted outside Terraform.
- High: other IAM, security group, KMS or bucket policy changes, and any delete or replace. Medium: other drift. Low: unapplied code.
- An unexpired exception must cover every changed attribute. It never hides a critical finding.
- Changes only to tags_all, last_modified, etag or updated_at are noise.
- A failed plan changes nothing and closes nothing.
- One issue per workspace: a comment when the findings change or every 7 days, closed when none remain. Page only when critical findings are new.
- Offer a revert only for high or critical drift when nothing would be deleted, no code is unapplied and no accepted change would be undone.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `items` | array of {address, type, kind, actions, attributes, opened} | The plan | yes | kind is drift or pending. Sensitive values are already masked |
| `exceptions` | array of {workspace, address, attribute, expires} | Exceptions tab | no | An address may end in * |
| `state` | {status, fingerprint, issueNumber, openedAt, remindedAt} or null | Drift tab | no | The open issue |
| `analysis` | {summary, risks} or null | Claude | no | Only for security-relevant or destructive changes |
| `destructive` | boolean | The plan | yes | Whether applying would delete or replace anything |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action, title and body` | text | GitHub issues |  |
| `message and page` | text | Slack and PagerDuty |  |
| `offerRevert` | boolean | Slack approval and GitHub Actions |  |

### Example

SSH opened to the world and a changed database: page, one issue, and a revert is not offered because it would undo an accepted change.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-05T08:00:00.000Z",
  "workspace": "prod-network",
  "errored": false,
  "items": [
    {
      "address": "aws_security_group.web",
      "type": "aws_security_group",
      "kind": "drift",
      "actions": [
        "update"
      ],
      "attributes": [
        {
          "name": "ingress",
          "before": "[{\"cidr_blocks\":[\"10.0.0.0/8\"],\"from_port\":443,\"protocol\":\"tcp\",\"to_port\":443}]",
          "after": "[{\"cidr_blocks\":[\"10.0.0.0/8\"],\"from_port\":443,\"protocol\":\"tcp\",\"to_port\":443},{\"cidr_blocks\":[\"0.0.0.0/0\"],\"from_port\":22,\"protocol\":\"tcp\",\"to_port\":22}]"
        }
      ],
      "opened": true
    },
    {
      "address": "aws_db_instance.main",
      "type": "aws_db_instance",
      "kind": "drift",
      "actions": [
        "update"
      ],
      "attributes": [
        {
          "name": "backup_retention_period",
          "before": "7",
          "after": "0"
        },
        {
          "name": "etag",
          "before": "\"a\"",
          "after": "\"b\""
        },
        {
          "name": "password",
          "before": "(sensitive)",
          "after": "(sensitive)"
        }
      ],
      "opened": false
    },
    {
      "address": "aws_autoscaling_group.app",
      "type": "aws_autoscaling_group",
      "kind": "drift",
      "actions": [
        "update"
      ],
      "attributes": [
        {
          "name": "desired_capacity",
          "before": "2",
          "after": "6"
        }
      ],
      "opened": false
    }
  ],
  "destructive": false,
  "exceptions": [
    {
      "workspace": "prod-network",
      "address": "aws_autoscaling_group.*",
      "attribute": "desired_capacity",
... 35 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "drift",
  "action": "create",
  "page": true,
  "offerRevert": false,
  "findings": [
    {
      "address": "aws_security_group.web",
      "severity": "critical",
      "kind": "drift",
      "actions": [
        "update"
      ],
      "attributes": [
        {
          "name": "ingress",
          "before": "[{\"cidr_blocks\":[\"10.0.0.0/8\"],\"from_port\":443,\"protocol\":\"tcp\",\"to_port\":443}]",
          "after": "[{\"cidr_blocks\":[\"10.0.0.0/8\"],\"from_port\":443,\"protocol\":\"tcp\",\"to_port\":443},{\"cidr_blocks\":[\"0.0.0.0/0\"],\"from_port\":22,\"protocol\":\"tcp\",\"to_port\":22}]"
        }
      ],
      "note": ""
    },
    {
      "address": "aws_db_instance.main",
      "severity": "medium",
      "kind": "drift",
      "actions": [
        "update"
      ],
      "attributes": [
        {
          "name": "backup_retention_period",
          "before": "7",
          "after": "0"
        },
        {
          "name": "etag",
          "before": "\"a\"",
          "after": "\"b\""
        },
        {
          "name": "password",
          "before": "(sensitive)",
          "after": "(sensitive)"
        }
      ],
      "note": ""
    }
  ],
  "accepted": [
... 8 more lines in cases.json
```

</details>

## The AI step

Says what each risky change could expose or break.

**Guardrail:** It sees masked values only. Its notes are dropped if they name a resource that is not in the findings. Severity, paging and reverting are decided by rules.

## Set it up

1. Create a sheet with tabs Exceptions (workspace, address, attribute, expires, reason, approver), Drift (workspace, status, fingerprint, issueNumber, openedAt, remindedAt, at) and Decisions (workspace, decision, fingerprint, at).
2. In CI, nightly: terraform plan -out=tfplan -detailed-exitcode, then terraform show -json tfplan, and post it with the exit code.
3. Add terraform-apply.yml with a workflow_dispatch input workspace that plans again and refuses deletes.
4. Set the repository and channels in Settings and connect GitHub, Slack, PagerDuty, Anthropic and Google Sheets.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Plan received | webhook | yes |
| Settings | set | no |
| Check plan | code | no |
| Readable plan? | if | no |
| Reject plan | respondToWebhook | no |
| Read accepted exceptions | googleSheets | yes |
| Read drift state | googleSheets | yes |
| Extract changes | code | no |
| Anything risky? | if | no |
| Explain risk request | httpRequest | yes |
| Explain risk | code | no |
| Build input | code | no |
| Judge drift | code (logic.js) | no |
| Answer the pipeline | respondToWebhook | no |
| Route issue action | switch | no |
| Open issue | httpRequest | yes |
| Record new issue | googleSheets | yes |
| Comment on issue | httpRequest | yes |
| Record update | googleSheets | yes |
| Close issue | httpRequest | yes |
| Record closed | googleSheets | yes |
| Worth telling? | if | no |
| Post to infra | slack | yes |
| Critical exposure? | if | no |
| Tell security | slack | yes |
| Page on-call | httpRequest | yes |
| Offer a revert? | if | no |
| Ask to revert | slack | yes |
| Approved? | if | no |
| Start apply workflow | httpRequest | yes |
| Log revert decision | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `APPLY_WORKFLOW`, `BRANCH`, `GITHUB_REPOSITORY`, `NOISE`, `REMIND_DAYS`, `SECURITY_CHANNEL`, `SHEET_ID`, `SLACK_CHANNEL`, `STATEFUL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/terraform-drift-report/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin terraform-drift-report -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/terraform-drift-report` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the plan | Webhooks | Webhooks by Zapier |
| Mask and extract | Code | Code by Zapier |
| Explain risk | Anthropic Claude | Anthropic Claude |
| Judge | HTTP to serve.py | Webhooks to serve.py |
| Keep one issue | GitHub, Google Sheets | GitHub, Google Sheets |
| Tell people | Slack, PagerDuty | Slack, PagerDuty |
| Offer a revert | Slack and GitHub | Slack and GitHub |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The plan fails | Slack is told drift is unknown. The open issue stays as it is |
| A workspace stops sending plans | This flow does not notice. Watch the CI job with a heartbeat monitor |
| A secret is not marked sensitive by its provider | It would appear in the issue. Mark such variables and outputs sensitive in your code |
| The code changed between the question and the apply | The apply workflow must plan again and stop on any delete or unexpected change |
| Claude fails or names unknown resources | The issue says there is no checked summary and lists the raw changes |

**Running it twice.** A fingerprint of the findings is stored with the issue number. The same plan twice sends one issue and no second message.

**Security and privacy.** The plan JSON contains secrets. Send it only over HTTPS with a token, turn off saved execution data in n8n for this workflow, and use a GitHub token limited to issues and actions on one repository.

**Limits.** Severity rules cover AWS resource types. Only resources Terraform already manages can drift, so things created by hand are invisible. Only top-level attributes are listed.

## Measure it

- Days from a manual change to a decision
- Share of drift issues that were real
- Exceptions that expired unreviewed

## Sources

- [Terraform JSON output format](https://developer.hashicorp.com/terraform/internals/json-format). resource_drift, resource_changes and the sensitive value markers.
- [Terraform tutorial: manage resource drift](https://developer.hashicorp.com/terraform/tutorials/state/resource-drift). How drift is found and reconciled by hand.
- [GitHub REST API: create a workflow dispatch event](https://docs.github.com/en/rest/actions/workflows#create-a-workflow-dispatch-event). Starting the apply workflow.
