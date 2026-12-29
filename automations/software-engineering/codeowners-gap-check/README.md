# CODEOWNERS gap check

Each week, measures which files have no code owner, which CODEOWNERS lines GitHub silently skips and which teams are too small, then proposes one new owner as a pull request.

![Flow of CODEOWNERS gap check: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** github, codeowners, code-review, repository-upkeep

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/codeowners-gap-check/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin codeowners-gap-check` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A CODEOWNERS file looks complete on screen while parts of the repository have no owner. New directories are added without a line. A renamed team turns its line invalid, and GitHub skips it without failing anything. A later pattern with no owner removes ownership. Code then merges without the review everyone assumes it had.

**Who it helps:** Engineering managers, Platform and security engineers, Maintainers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Gaps are found after an unreviewed change causes trouble | Coverage is measured weekly with sensitive paths first |
| A typo in a team name silently drops ownership | GitHub's own error list is applied before matching |
| Nobody knows who should own a new directory | The main recent author is suggested and a person approves the pull request |

## How it works

**Trigger.** Mondays at 07:00.

1. **Read the repository** (fetch). Head commit, file tree, CODEOWNERS and GitHub's error list.
2. **Read what was agreed** (fetch). Exceptions and last week's gaps.
3. **Check the teams** (fetch). Member count of every team named in the file.
4. **Measure coverage** (logic). Matches every file against the rules GitHub actually applies.
5. **Report** (action). Posts coverage, gaps, skipped lines, dead patterns and thin teams.
6. **Choose a candidate** (decision). Reads recent commits of the most important gap.
7. **Approve** (human). Shows the new line and the commit share behind it.
8. **Open the pull request** (action). Creates a tree, commit, branch and pull request.
9. **Keep a record** (store). Snapshot of gaps, clean runs and declined proposals.

### Decision rules

- The last matching pattern wins. A slash anchors a pattern, a directory covers what is below it and dir/* covers direct files only.
- Lines in GitHub's error list, negations and bracket patterns give no ownership.
- A line with no owner is accepted as deliberate, except on sensitive paths.
- Exceptions excuse a path up to and including their date.
- A gap is high on a sensitive path, medium from 10 files and low below.
- A team with fewer than 2 members, or one that cannot be read, is reported.
- A truncated tree or an unreadable CODEOWNERS blocks the measurement.
- Only a sensitive or new gap, not the repository root, is proposed. The owner must have at least 3 commits and half of them in 180 days, and no earlier proposal may be open.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `files` | array of paths | Git tree of the default branch | yes |  |
| `codeowners` | text or null | CODEOWNERS file | yes |  |
| `errors` | array of {line, kind} | GitHub CODEOWNERS errors | yes |  |
| `teams` | array of {name, members} | GitHub teams | yes | members is a count or null |
| `exceptions` | array of {path, until} | Exceptions tab | no |  |
| `previous` | array of directories | Gaps tab | no |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | ok, gaps or blocked | Routing |  |
| `gaps` | array | Slack and Google Sheets | Grouped by the first two directories |
| `broken, deadRules and thinTeams` | arrays | Slack |  |
| `target` | object or null | Proposal |  |

### Example

recorded run: broken line, ownerless auth, thin team and a dead pattern.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-28T07:00:00.000Z",
  "settings": {
    "sensitive": [
      ".github/",
      "infra/",
      "src/auth/",
      "src/payments/",
      "*.tf"
    ],
    "minTeamMembers": 2,
    "bigGap": 10
  },
  "files": [
    "README.md",
    "docs/setup.md",
    "src/app.js",
    "src/auth/login.js",
    "infra/main.tf",
    "scripts/release.sh",
    "scripts/seed.sh",
    ".github/CODEOWNERS",
    "src/cart/total.js",
    "package.json"
  ],
  "truncated": false,
  "codeowners": "# Owners\n*.md @acme/docs\n/src/ @acme/web\n/src/auth/\n/infra/ @acme/platfrom\n/build/ @acme/web\n",
  "errors": [
    {
      "line": 5,
      "kind": "Unknown owner"
    }
  ],
  "teams": [
    {
      "name": "@acme/docs",
      "members": 1
    },
    {
      "name": "@acme/platfrom",
      "members": null
    },
    {
      "name": "@acme/web",
      "members": 6
    }
  ],
  "exceptions": [
    {
      "path": "package.json",
      "until": "2027-06-30"
    }
  ],
  "previous": [
    ".github/"
  ]
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "gaps",
  "coverage": 50,
  "unowned": 5,
  "gaps": [
    {
      "dir": ".github/",
      "files": 1,
      "sensitive": true,
      "example": ".github/CODEOWNERS",
      "severity": "high",
      "isNew": false
    },
    {
      "dir": "infra/",
      "files": 1,
      "sensitive": true,
      "example": "infra/main.tf",
      "severity": "high",
      "isNew": true
    },
    {
      "dir": "src/auth/",
      "files": 1,
      "sensitive": true,
      "example": "src/auth/login.js",
      "severity": "high",
      "isNew": true
    },
    {
      "dir": "scripts/",
      "files": 2,
      "sensitive": false,
      "example": "scripts/release.sh",
      "severity": "low",
      "isNew": true
    }
  ],
  "broken": [
    {
      "line": 5,
      "text": "/infra/ @acme/platfrom",
      "kind": "Unknown owner"
    }
  ],
  "deadRules": [
    {
      "line": 6,
      "pattern": "/build/"
    }
... 44 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Exceptions (path, until), Gaps (at, dir, files, severity) and Runs (at, status, coverage, detail).
2. Set the repository, the CODEOWNERS location and your sensitive paths in Settings.
3. Add GitHub, Slack and Google Sheets credentials.
4. Run once, add exceptions for generated folders, then enable the schedule.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Read head commit | httpRequest | yes |
| Read file tree | httpRequest | yes |
| Read CODEOWNERS | httpRequest | yes |
| Read broken lines | httpRequest | yes |
| Read exceptions | googleSheets | yes |
| Keep exceptions | code | no |
| Read last snapshot | googleSheets | yes |
| List the teams | code | no |
| Any teams named? | if | no |
| One item per team | splitOut | no |
| Fetch team members | httpRequest | yes |
| Build input | code | no |
| Measure coverage | code (logic.js) | no |
| Route by result | switch | no |
| Log clean run | googleSheets | yes |
| Warn check blocked | slack | yes |
| Post report | slack | yes |
| One item per gap | splitOut | no |
| Record snapshot | googleSheets | yes |
| List open pull requests | httpRequest | yes |
| Is there a new proposal to make? | code | no |
| Propose? | if | no |
| Read recent commits | httpRequest | yes |
| Suggest an owner | code | no |
| Clear owner? | if | no |
| Ask for a person to choose | slack | yes |
| Approve the new line | slack | yes |
| Approved? | if | no |
| Create tree | httpRequest | yes |
| Create commit | httpRequest | yes |
| Create branch | httpRequest | yes |
| Open pull request | httpRequest | yes |
| Log declined proposal | googleSheets | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BIG_GAP`, `BRANCH`, `CODEOWNERS_PATH`, `GITHUB_REPO`, `HISTORY_DAYS`, `MIN_COMMITS`, `MIN_SHARE`, `MIN_TEAM_MEMBERS`, `SENSITIVE_PATHS`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/software-engineering/codeowners-gap-check/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin codeowners-gap-check -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/codeowners-gap-check` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read the repository | GitHub | GitHub |
| Read what was agreed | Google Sheets | Google Sheets |
| Check the teams | GitHub | GitHub |
| Measure coverage | HTTP to serve.py | Webhooks to serve.py |
| Report | Slack | Slack |
| Choose a candidate | GitHub and Router | GitHub and Paths |
| Approve | Slack | Slack |
| Open the pull request | GitHub | GitHub |
| Keep a record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A very large repository | A truncated tree blocks the run rather than reporting false coverage |
| The suggested person has left or lacks write access | The approver declines. GitHub would report the line as an error next week |
| The branch from a closed pull request still exists on the same day | Creating it fails. Delete the branch |
| Nobody answers | No pull request is opened and the report still stands |

**Running it twice.** Only one proposal can be open at a time. A rerun posts the report again and adds a snapshot, without a second pull request.

**Security and privacy.** The token needs contents and pull requests write access to one repository, and read access to organisation members. The proposed change is a pull request, never a push to the default branch.

**Limits.** One proposal a run. Only the last 100 commits of the directory are counted. Email owners are not checked. It does not check that owners have write access beyond GitHub's error list.

## Measure it

- Coverage over time
- Days a sensitive gap stays open
- Proposals accepted

## Sources

- [GitHub: about code owners](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/about-code-owners). Pattern syntax, precedence and skipped lines.
- [GitHub REST: list CODEOWNERS errors](https://docs.github.com/en/rest/repos/repos#list-codeowners-errors). The lines GitHub rejects.
- [codeowners-validator](https://github.com/mszostok/codeowners-validator). Existing checks for missing files, owners and unowned paths.
- [GitHub REST: git trees](https://docs.github.com/en/rest/git/trees). Recursive listing and truncation.
