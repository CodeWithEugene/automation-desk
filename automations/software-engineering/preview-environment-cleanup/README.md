# Preview environment cleanup

Each morning, finds preview environments whose pull request is finished or idle, warns the author, scales idle ones to zero and deletes finished ones, with their database branches, after a person approves.

![Flow of Preview environment cleanup: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** kubernetes, preview-environments, github, neon, cloud-cost

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/preview-environment-cleanup/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin preview-environment-cleanup` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Preview environments are created by a pipeline and removed by another pipeline that only runs when a pull request closes. When that job fails, or is never triggered, the namespace and its database branch stay and keep costing money. A blunt sweep is risky too. It can delete the demo somebody needs on Friday, or delete everything when a token stops working and every pull request looks missing.

**Who it helps:** Platform engineers, Engineering leads watching cloud cost, Developers who share preview links.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Orphaned namespaces are found when the cluster runs out of room | A daily sweep compares every preview with the pull request it belongs to |
| Database branches outlive their application | The matching branch is removed in the same approved step |
| Cleanup scripts delete without warning | Idle previews are warned on the pull request first, then scaled to zero, which can be undone |

## How it works

**Trigger.** Daily at 06:00.

1. **Take inventory** (fetch). Lists namespaces and deployments labelled preview=true, the database branches and the event log.
2. **Check each pull request** (fetch). Reads the pull request behind every namespace. A failed read is kept as unknown.
3. **Judge each preview** (logic). Gives one verdict per namespace: keep, warn, sleep, delete or ask a person.
4. **Warn and sleep** (action). Comments on idle pull requests and, after the notice period, scales their deployments to zero.
5. **Approve deletion** (human). Lists every namespace and branch to be removed, with the reason.
6. **Check again** (decision). A pull request reopened while the question was waiting is left alone.
7. **Delete and confirm** (action). Deletes the namespace and branch, comments on the pull request and records it.

### Decision rules

- Only namespaces that start with the prefix and are not labelled preview/protected=true can be changed.
- A pull request that cannot be read, a namespace without a number, one stuck in Terminating or an unreadable keep-until date goes to a person.
- preview/keep-until=YYYY-MM-DD holds a preview up to and including that day.
- A closed pull request is deleted after 4 hours of grace, so a quick reopen costs nothing.
- An open one with no deployment for 5 days is warned. If it is still not deployed 24 hours after the warning, it is scaled to zero. A newer deployment cancels the warning.
- Database branches are only touched when their name matches a namespace being deleted and they are neither default nor protected. A branch with no namespace is reported.
- At most 20 namespaces are deleted in one run, oldest closure first.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `environments` | array of {namespace, phase, prNumber, protected, keepUntil, deployedAt, pr, warnedAt, deployments} | Kubernetes, GitHub and the event log | yes | pr is null when the pull request could not be read |
| `branches` | array of {id, name, default, protected} | Neon | yes |  |
| `settings` | object | Settings | yes | Grace 4 hours, idle 5 days, notice 24 hours, at most 20 deletions a run |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `deletions` | array | Approval, then Kubernetes and Neon |  |
| `warnings` | array | Pull request comment |  |
| `sleeps` | array | Kubernetes scale request |  |
| `review` | array | Slack | Cases the rules will not decide |
| `summary` | text | Event log |  |

### Example

recorded run: one delete, one warning, one scale down.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T06:00:00.000Z",
  "settings": {
    "graceHours": 4,
    "idleDays": 5,
    "noticeHours": 24,
    "maxDeletes": 20,
    "namespacePrefix": "preview-pr-",
    "branchPrefix": "preview/pr-"
  },
  "environments": [
    {
      "namespace": "preview-pr-101",
      "phase": "Active",
      "prNumber": 101,
      "protected": false,
      "keepUntil": null,
      "deployedAt": "2026-12-26T10:00:00Z",
      "pr": {
        "state": "closed",
        "merged": true,
        "closedAt": "2026-12-28T00:00:00Z"
      },
      "warnedAt": null,
      "deployments": [
        {
          "name": "web",
          "replicas": 2
        }
      ]
    },
    {
      "namespace": "preview-pr-102",
      "phase": "Active",
      "prNumber": 102,
      "protected": false,
      "keepUntil": null,
      "deployedAt": "2026-12-21T06:00:00Z",
      "pr": {
        "state": "open",
        "merged": false,
        "closedAt": null
      },
      "warnedAt": null,
      "deployments": [
        {
          "name": "web",
          "replicas": 1
        }
      ]
    },
    {
      "namespace": "preview-pr-103",
      "phase": "Active",
      "prNumber": 103,
      "protected": false,
      "keepUntil": null,
      "deployedAt": "2026-12-19T12:00:00Z",
      "pr": {
        "state": "open",
        "merged": false,
        "closedAt": null
      },
      "warnedAt": "2026-12-28T00:00:00.000Z",
      "deployments": [
        {
          "name": "web",
          "replicas": 2
        },
        {
... 59 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "deletions": [
    {
      "namespace": "preview-pr-101",
      "prNumber": 101,
      "reason": "#101 merged 30 hours ago",
      "closedAt": "2026-12-28T00:00:00Z",
      "branchId": "br-101",
      "branchName": "preview/pr-101"
    }
  ],
  "deferred": 0,
  "warnings": [
    {
      "namespace": "preview-pr-102",
      "prNumber": 102,
      "idleDays": 8,
      "comment": "The preview environment `preview-pr-102` has not been deployed for 8 days. It will be scaled to zero in 24 hours. Push a commit, or set the namespace annotation preview/keep-until to a date, to keep it running."
    }
  ],
  "sleeps": [
    {
      "namespace": "preview-pr-103",
      "prNumber": 103,
      "deployment": "web",
      "replicas": 2,
      "idleDays": 9
    }
  ],
  "review": [
    {
      "name": "preview-pr-104",
      "reason": "pull request #104 could not be read"
    },
    {
      "name": "preview/pr-90",
      "reason": "database branch has no namespace"
    }
  ],
  "kept": 1,
  "approvalMessage": "Delete 1 preview environment(s)? This cannot be undone.\n- preview-pr-101: #101 merged 30 hours ago, with database branch preview/pr-101",
  "reviewMessage": "Preview environments that need a person:\n- preview-pr-104: pull request #104 could not be read\n- preview/pr-90: database branch has no namespace",
  "summary": "5 preview(s): 1 to delete, 1 to warn, 1 deployment(s) to scale down, 2 to check, 1 kept, 0 deferred."
}
```

</details>

## Set it up

1. Label preview namespaces and deployments preview=true, name them preview-pr-<number>, and have the deploy job set the preview/last-deployed annotation.
2. Name database branches preview/pr-<number>, or change the branch prefix.
3. Create a Google Sheet with an Events tab: at, kind, namespace, prNumber, detail.
4. Add header credentials for the cluster, GitHub and Neon, and connect Slack and Google Sheets.
5. Run once and read the report before approving any deletion.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| List preview namespaces | httpRequest | yes |
| List preview deployments | httpRequest | yes |
| List database branches | httpRequest | yes |
| Read event log | googleSheets | yes |
| One item per preview | code | no |
| Fetch pull request | httpRequest | yes |
| Build input | code | no |
| Judge each preview | code (logic.js) | no |
| Log run | googleSheets | yes |
| Anything to check? | if | no |
| Report for a person | slack | yes |
| One item per warning | splitOut | no |
| Warn on the pull request | httpRequest | yes |
| Record warning | googleSheets | yes |
| One item per idle deployment | splitOut | no |
| Scale to zero | httpRequest | yes |
| Record scale down | googleSheets | yes |
| Anything to delete? | if | no |
| Approve deletion | slack | yes |
| Approved? | if | no |
| Log declined deletion | googleSheets | yes |
| One item per deletion | code | no |
| Recheck pull request | httpRequest | yes |
| Keep only still closed | code | no |
| Delete namespace | httpRequest | yes |
| With a database branch | code | no |
| Delete database branch | httpRequest | yes |
| Tell the pull request | httpRequest | yes |
| Log deletion | googleSheets | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `KUBE_TOKEN`, `NEON_API_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BRANCH_PREFIX`, `CLUSTER_URL`, `GITHUB_REPO`, `GRACE_HOURS`, `IDLE_DAYS`, `MAX_DELETES`, `NAMESPACE_PREFIX`, `NEON_PROJECT_ID`, `NOTICE_HOURS`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/software-engineering/preview-environment-cleanup/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin preview-environment-cleanup -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/preview-environment-cleanup` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Take inventory | HTTP and Google Sheets | Webhooks and Google Sheets |
| Check each pull request | GitHub | GitHub |
| Judge each preview | HTTP to serve.py | Webhooks to serve.py |
| Warn and sleep | GitHub and HTTP | GitHub and Webhooks |
| Approve deletion | Slack | Slack |
| Check again | GitHub and Filter | GitHub and Filter |
| Delete and confirm | HTTP, GitHub, Google Sheets | Webhooks, GitHub, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| GitHub token expired or repository renamed | Every lookup fails and every preview goes to the report. Nothing is deleted |
| Pull request reopened while the approval waits | The second read drops it from the list |
| Namespace deleted but the branch request fails | The next run reports the branch as having no namespace |
| More than one page of namespaces or branches | The flow reads the first page only. Raise the limit or add paging for large clusters |
| Nobody answers the approval | Nothing is deleted. Warnings and scale downs have already happened, because the approval is asked last |

**Running it twice.** Warnings are written to the event log, so a second run waits instead of warning again. Scaled-down and deleted items no longer match. A rerun on the same day changes nothing new.

**Security and privacy.** Give the cluster token a role that can list namespaces and deployments and can patch scale and delete only preview namespaces (use an admission policy, because RBAC cannot filter by name prefix). The Neon and GitHub tokens should be limited to one project and one repository.

**Limits.** Idleness is measured from the last deployment annotation or the creation time, not from traffic. Your deploy job must set preview/last-deployed. Volumes with a Retain policy and cloud resources created outside the namespace are not removed.

## Measure it

- Preview namespaces older than their pull request
- Deployments scaled to zero per week
- Deletions declined at approval
- Cases sent to a person

## Sources

- [Neon: preview branch cleanup with Vercel](https://neon.com/docs/guides/vercel-branch-cleanup). How database branches get orphaned, and the delete call.
- [Neon API: list project branches](https://neon.com/docs/reference/api/branches/list-project-branches). Branch fields including default and protected.
- [Qovery: clean up preview environments](https://www.qovery.com/docs/configuration/organization/policy-examples/clean-up-preview-environments). A common policy of deleting on close or after inactivity, with protected environments.
- [Kubernetes API: Namespace](https://kubernetes.io/docs/reference/kubernetes-api/cluster-resources/namespace-v1/). Listing by label and deleting namespaces.
- [GitHub REST: pull requests](https://docs.github.com/en/rest/pulls/pulls). State and close time.
