# Risk gate for dependency update pull requests

Grades each update from Renovate or Dependabot using version change, release age, publisher, install scripts, known vulnerabilities and checks, then approves the safe ones, asks about the doubtful and blocks the dangerous.

![Flow of Risk gate for dependency update pull requests: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** dependencies, supply-chain, security, github, npm

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/dependency-update-risk-gate/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin dependency-update-risk-gate` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Update bots open more pull requests than anyone reads. Teams either merge them blind, which lets a bad release straight in, or let them pile up until a vulnerability forces a large upgrade. Green tests say the code still runs. They do not say that the package was published an hour ago, by a new account, with a new install script.

**Who it helps:** Engineering teams using Renovate or Dependabot, Security engineers, Maintainers of Node.js services.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every update gets the same quick glance | Low risk updates are approved and attention goes to the few that differ |
| A fresh malicious release is merged the same day | A release younger than three days waits for a person unless it fixes a vulnerability |
| The reason for a merge is lost | The verdict and evidence are written on the pull request and logged per commit |

## How it works

**Trigger.** GitHub pull_request events (opened, synchronize) from the configured bots.

1. **Bot pull request** (trigger). Pull requests from people are ignored.
2. **Read the diff** (fetch). Version lines in package.json, split into runtime and dev.
3. **Gather evidence** (fetch). Registry record, OSV for both versions, check runs and the policy sheet.
4. **Grade each package** (logic). Worst package decides the whole pull request.
5. **Set the status** (action). Commit status, label and comment.
6. **Approve or ask** (human). Low risk is approved, doubtful goes to a maintainer in Slack.
7. **Block** (decision). Vulnerable targets alert the security channel.
8. **Log the commit** (store). A commit is judged once unless checks were still running.

### Decision rules

- Block: the target has an OSV entry, is deprecated, adds an install script, is on the hold list, or a check failed.
- Review: major (including a minor below 1.0.0), downgrade, new dependency, pre-release, unreadable version or missing registry record.
- Review: a minor change to a runtime dependency, unless the package is marked trusted. Minor dev changes and patches may pass.
- Review: published under 3 days ago (not for a security fix), a different npm publisher, or lost build provenance.
- Wait: any check still running, or none reported.
- Approval is a review only. Merging stays with branch protection and your auto-merge settings.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `packages` | array of {name, dev, fromSpec, toSpec, old, new, vulnsFrom, vulnsTo} | package.json diff, npm registry and OSV | yes |  |
| `checks` | array of {name, status, conclusion} | GitHub check runs | yes |  |
| `policy` | map of package to hold or trusted | Google Sheet | no |  |
| `settings` | {minAgeDays} | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `decision` | approve, review, block or wait | Routing and commit status |  |
| `packages` | array with bump, grade and reasons | Pull request comment |  |
| `security` | boolean | Comment |  |

### Example

A minor runtime update needs a person, even beside a safe dev patch.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T10:00:00.000Z",
  "pr": {
    "repo": "example-org/shop",
    "number": 57,
    "sha": "abc123",
    "url": "https://github.com/example-org/shop/pull/57"
  },
  "packages": [
    {
      "name": "date-lib",
      "dev": false,
      "fromSpec": "^2.3.0",
      "toSpec": "^2.4.0",
      "old": {
        "installScript": false,
        "publisher": "mira",
        "provenance": false
      },
      "new": {
        "installScript": false,
        "publisher": "mira",
        "provenance": false,
        "publishedAt": "2025-12-20T10:00:00.000Z",
        "deprecated": false
      },
      "vulnsFrom": [],
      "vulnsTo": []
    },
    {
      "name": "lint-tool",
      "dev": true,
      "fromSpec": "8.1.0",
      "toSpec": "8.1.1",
      "old": {
        "installScript": false,
        "publisher": "sol",
        "provenance": false
      },
      "new": {
        "installScript": false,
        "publisher": "sol",
        "provenance": false,
        "publishedAt": "2025-12-30T10:00:00.000Z",
        "deprecated": false
      },
      "vulnsFrom": [],
      "vulnsTo": []
    }
  ],
  "checks": [
    {
      "name": "test",
      "status": "completed",
      "conclusion": "success"
    }
  ],
  "policy": {
    "left-pad-ng": "hold"
  },
  "settings": {
    "minAgeDays": 3
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "decision": "review",
  "security": false,
  "packages": [
    {
      "name": "date-lib",
      "from": "^2.3.0",
      "to": "^2.4.0",
      "dev": false,
      "bump": "minor",
      "fixes": [],
      "grade": "review",
      "reasons": [
        "is a minor change to a runtime dependency"
      ]
    },
    {
      "name": "lint-tool",
      "from": "8.1.0",
      "to": "8.1.1",
      "dev": true,
      "bump": "patch",
      "fixes": [],
      "grade": "approve",
      "reasons": []
    }
  ],
  "vulnerable": false,
  "state": "pending",
  "description": "needs a person: date-lib",
  "label": "deps:review",
  "comment": "Dependency risk gate: needs a person: date-lib.\n- date-lib ^2.3.0 -> ^2.4.0 (minor): is a minor change to a runtime dependency\n- lint-tool 8.1.0 -> 8.1.1 (patch, dev): low risk",
  "message": "Dependency risk gate: needs a person: date-lib.\nhttps://github.com/example-org/shop/pull/57\n- date-lib ^2.3.0 -> ^2.4.0 (minor): is a minor change to a runtime dependency\n- lint-tool 8.1.0 -> 8.1.1 (patch, dev): low risk"
}
```

</details>

## Set it up

1. Create a Google Sheet with tabs Decisions (loggedAt, repo, prNumber, sha, outcome, detail) and Policy (package, rule).
2. Add a webhook for pull request events with the secret header, and connect GitHub, Slack and Google Sheets.
3. Make dependency-risk-gate a required status check before turning on auto-merge.

### n8n

The workflow has 37 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Dependency PR event | webhook | yes |
| Settings | set | no |
| Read event | code | no |
| From a dependency bot? | if | no |
| Log other author | googleSheets | yes |
| Read past decisions | googleSheets | yes |
| Already judged? | code | no |
| New commit? | if | no |
| Fetch changed files | httpRequest | yes |
| One item after files | code | no |
| Fetch package.json | httpRequest | yes |
| List changed packages | code | no |
| Readable change? | if | no |
| One per package | splitOut | no |
| Fetch registry record | httpRequest | yes |
| Extract release facts | code | no |
| Query OSV | httpRequest | yes |
| Fetch check runs | httpRequest | yes |
| Read package policy | googleSheets | yes |
| Build input | code | no |
| Grade the update | code (logic.js) | no |
| Set commit status | httpRequest | yes |
| Label the risk | httpRequest | yes |
| Explain the verdict | httpRequest | yes |
| Route by verdict | switch | no |
| Approve low risk | httpRequest | yes |
| Ask a maintainer | slack | yes |
| Maintainer agreed? | if | no |
| Approve after review | httpRequest | yes |
| Mark approved | httpRequest | yes |
| Request changes | httpRequest | yes |
| Mark rejected | httpRequest | yes |
| Alert on block | slack | yes |
| Outcome | code | no |
| Log decision | googleSheets | yes |
| Ask for a human look | httpRequest | yes |
| Log unreadable change | googleSheets | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BOTS`, `MIN_AGE_DAYS`, `SECURITY_CHANNEL`, `SHEET_ID`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/dependency-update-risk-gate/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin dependency-update-risk-gate -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/dependency-update-risk-gate` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Bot pull request | GitHub webhook | GitHub trigger |
| Read the diff | GitHub API | Webhooks by Zapier |
| Gather evidence | HTTP | Webhooks by Zapier |
| Grade each package | HTTP to serve.py | Webhooks to serve.py |
| Set the status | GitHub | GitHub |
| Approve or ask | Slack | Slack |
| Block | Router | Paths |
| Log the commit | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Lockfile-only or workspace change | It is labelled deps:review and logged; nothing is approved |
| The registry or OSV is unreachable | The run fails before any verdict and no status is set, so a required check stays pending |
| Checks finish after the event | The verdict is wait. Redeliver the webhook, or also send synchronize or check_suite events |
| A new commit after approval | A new SHA is judged again. Turn on dismiss stale approvals in branch protection |

**Running it twice.** The log is keyed by commit SHA. A judged commit is skipped, except when the earlier verdict was wait.

**Security and privacy.** Version strings and package names come from the pull request and are only URL-encoded into registry calls. Use a token limited to one repository with pull requests and statuses write.

**Limits.** npm only, root package.json only. It reads declared ranges, not the resolved lockfile, so transitive changes are not checked. A compromised release that keeps its publisher and has no advisory yet can pass after the waiting period.

## Measure it

- Days a security update stays open
- Share of updates approved without a person
- Updates later reverted

## Sources

- [Renovate: Minimum release age](https://docs.renovatebot.com/key-concepts/minimum-release-age/). The waiting period practice.
- [OSV API: query batch](https://google.github.io/osv.dev/post-v1-querybatch/). Vulnerability lookup for many versions at once.
- [npm registry API](https://github.com/npm/registry/blob/main/docs/REGISTRY-API.md). Package record with versions and publish times.
- [GitHub REST API: Commit statuses](https://docs.github.com/en/rest/commits/statuses). The status used as a gate.
