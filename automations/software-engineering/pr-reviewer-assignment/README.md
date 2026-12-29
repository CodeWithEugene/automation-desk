# Pull request reviewer assignment by ownership and load

Picks reviewers for a new pull request from CODEOWNERS, open review load, holidays and risk, explains the choice, and tells a lead when nobody suitable is free.

![Flow of Pull request reviewer assignment by ownership and load: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** github, code-review, codeowners, engineering

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/pr-reviewer-assignment/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin pr-reviewer-assignment` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Pull requests wait because nobody knows who should look. CODEOWNERS requests a whole team, so each member assumes another will answer. The usual fix is to tag the same two people, who become the queue. Round robin alone ignores who owns the code, who is on leave and who already has five reviews open.

**Who it helps:** Engineering teams on GitHub, Tech leads, Open-source maintainers with a fixed reviewer group.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A whole team is requested and everyone waits for someone else | Named people are requested with the reason written on the pull request |
| The most helpful engineer collects every review | People at their open-request limit are skipped and ties go to whoever waited longest |
| A migration is approved by whoever was free | Risk paths need two reviewers and one of them must be senior |

## How it works

**Trigger.** GitHub pull_request events. Only opened, reopened and ready_for_review on non-draft pull requests are handled.

1. **Pull request opened** (trigger). Drafts and other actions are logged and ignored.
2. **Read ownership** (fetch). Changed files and CODEOWNERS from the base branch.
3. **Read load and availability** (fetch). Open review requests, reviews already given, the roster and past assignments.
4. **Choose reviewers** (logic). Ranks free people by files owned, then load, then time since last asked.
5. **Request the review** (action). Requests the reviewers, comments the reasons and pings them.
6. **Escalate** (decision). No eligible person, no senior for a risky path, or a refusal from GitHub goes to the lead.
7. **Keep the record** (store). Every outcome is appended to the assignment log.

### Decision rules

- One reviewer is needed. Two when more than 400 lines change or a file is under a risk path.
- For each file the last matching CODEOWNERS line wins, as on GitHub. Team owners are expanded from the roster.
- Never the author, never someone away today or at their open-request limit (default 4).
- Rank by files owned, then fewest open requests, then longest since last assigned.
- A risky change needs a senior among the reviewers. If none is free, a lead decides.
- Reviewers already requested or who approved or asked for changes count toward the number needed.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `pr` | {repo, number, title, url, author, additions, deletions} | GitHub webhook | yes |  |
| `files` | array of paths | GitHub files API | yes | Renamed files count under both names |
| `codeowners` | text or null | .github/CODEOWNERS on the base branch | no |  |
| `openPrs` | array of {number, requested} | GitHub pulls API | yes | Open review load |
| `reviews and requested` | arrays | GitHub | yes |  |
| `roster` | array of {login, slackId, teams, senior, maxOpen, awayUntil} | Google Sheet | yes |  |
| `history` | array of {reviewers, assignedAt} | Google Sheet | no |  |
| `settings` | object | Settings | yes | Large change at 400 lines, 4 open requests, risk path prefixes |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | assign, no_reviewer or covered | Routing |  |
| `reviewers` | array of logins | GitHub review request |  |
| `comment and message` | text | Pull request and Slack | The reason for each pick and who was skipped |
| `excluded` | array of {login, why} | Comment |  |

### Example

A migration needs two: the payments owner and the senior who owns it.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T09:00:00.000Z",
  "pr": {
    "repo": "example-org/shop",
    "number": 42,
    "title": "Add refund retries",
    "url": "https://github.com/example-org/shop/pull/42",
    "author": "amara",
    "additions": 120,
    "deletions": 30
  },
  "files": [
    "src/payments/refund.ts",
    "src/payments/retry.ts",
    "db/migrations/007_retry.sql"
  ],
  "codeowners": "# owners\n*                 @example-org/platform\n/src/payments/    @example-org/payments\n/db/migrations/   @dana\n*.md              docs@example.com\n",
  "openPrs": [
    {
      "number": 42,
      "requested": []
    },
    {
      "number": 40,
      "requested": [
        "bo"
      ]
    },
    {
      "number": 39,
      "requested": [
        "bo",
        "eli"
      ]
    }
  ],
  "reviews": [],
  "requested": [],
  "roster": [
    {
      "login": "amara",
      "slackId": "U01",
      "teams": [
        "payments"
      ],
      "senior": false,
      "maxOpen": null,
      "awayUntil": ""
    },
    {
      "login": "bo",
      "slackId": "U02",
      "teams": [
        "payments"
      ],
      "senior": false,
      "maxOpen": null,
      "awayUntil": ""
    },
    {
      "login": "chen",
      "slackId": "U03",
      "teams": [
        "payments"
      ],
      "senior": false,
      "maxOpen": null,
      "awayUntil": "2026-01-09"
    },
    {
... 38 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "prNumber": 42,
  "needed": 2,
  "risky": true,
  "unownedFiles": 0,
  "excluded": [
    {
      "login": "chen",
      "why": "away until 2026-01-09"
    }
  ],
  "status": "assign",
  "reviewers": [
    "bo",
    "dana"
  ],
  "comment": "Review requested automatically (2 needed).\n- @bo: owns 2 of 3 changed files, 2 open review requests\n- @dana: owns 1 of 3 changed files, 0 open review requests, senior for a risky path Skipped: chen away until 2026-01-09.",
  "message": "<@U02> <@U04> please review example-org/shop#42 \"Add refund retries\" by amara (150 changed lines) https://github.com/example-org/shop/pull/42\n- @bo: owns 2 of 3 changed files, 2 open review requests\n- @dana: owns 1 of 3 changed files, 0 open review requests, senior for a risky path",
  "detail": "bo: owns 2 of 3 changed files, 2 open review requests; dana: owns 1 of 3 changed files, 0 open review requests, senior for a risky path"
}
```

</details>

## Set it up

1. Create a Google Sheet. Tab Team: login, slackId, teams, senior (yes or empty), maxOpen, awayUntil (YYYY-MM-DD). Tab Assignments: loggedAt, repo, prNumber, outcome, reviewers, detail.
2. Add a repository webhook for pull request events pointing at the webhook URL, with the secret header.
3. Connect GitHub, Slack and Google Sheets, then set the sheet ID, channels and risk paths in Settings.
4. Turn off automatic team review assignment in GitHub if it is on, so people are not asked twice.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| PR opened or updated | webhook | yes |
| Settings | set | no |
| Read event | code | no |
| Ready for review? | if | no |
| Log ignored event | googleSheets | yes |
| Fetch changed files | httpRequest | yes |
| One item after files | code | no |
| Fetch CODEOWNERS | httpRequest | yes |
| Fetch open PRs | httpRequest | yes |
| One item after PRs | code | no |
| Fetch reviews | httpRequest | yes |
| One item after reviews | code | no |
| Read team roster | googleSheets | yes |
| One item after roster | code | no |
| Read assignment log | googleSheets | yes |
| Build input | code | no |
| Choose reviewers | code (logic.js) | no |
| Route by result | switch | no |
| Request reviewers | httpRequest | yes |
| Request accepted? | if | no |
| Explain on the PR | httpRequest | yes |
| Notify reviewers | slack | yes |
| Risky paths? | if | no |
| Flag risky change | slack | yes |
| Log assignment | googleSheets | yes |
| Report refused request | slack | yes |
| Log refused request | googleSheets | yes |
| Label needs-reviewer | httpRequest | yes |
| Tell the lead | slack | yes |
| Log no reviewer | googleSheets | yes |
| Log already covered | googleSheets | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `LARGE_LINES`, `LEAD_CHANNEL`, `MAX_OPEN_DEFAULT`, `RISK_PATHS`, `SHEET_ID`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/pr-reviewer-assignment/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin pr-reviewer-assignment -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/pr-reviewer-assignment` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Pull request opened | GitHub webhook | GitHub trigger |
| Read ownership | GitHub API call | Webhooks by Zapier |
| Read load and availability | GitHub and Google Sheets | Webhooks and Google Sheets |
| Choose reviewers | HTTP to serve.py | Webhooks to serve.py |
| Request the review | GitHub and Slack | GitHub and Slack |
| Escalate | Router | Paths |
| Keep the record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A roster login cannot be requested on the repository | GitHub answers 422; the lead is told and the outcome is logged as refused |
| No CODEOWNERS file | Everyone free is ranked by load and the comment says no owner was found |
| More than 100 changed files or open pull requests | Only the first 100 are read. Add pagination for larger repositories |
| Two pull requests arrive together | Both may pick the same person before either request shows in the load |

**Running it twice.** Only opened, reopened and ready_for_review events act, and existing requests count, so a redelivered event finds the pull request covered and asks no one new.

**Security and privacy.** Verify the webhook with a shared header. Use a fine-grained token with pull requests write on the chosen repositories only. CODEOWNERS is read from the base branch, so a pull request cannot change who reviews it.

**Limits.** It reads CODEOWNERS only from .github/, not the root or docs/ folder, and does not support escaped spaces in paths. Branch protection still decides what may merge. Holidays come from the roster sheet, not a calendar.

## Measure it

- Hours from opened to first review
- Open review requests per person
- Share of pull requests sent to a lead

## Sources

- [GitHub Docs: About code owners](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/about-code-owners). Pattern rules and file locations.
- [GitHub Docs: Code review settings for your team](https://docs.github.com/en/organizations/organizing-members-into-teams/managing-code-review-settings-for-your-team). The built-in round robin and load balance options that this extends.
- [GitHub REST API: Review requests](https://docs.github.com/en/rest/pulls/review-requests). Request body and the 422 answer for non-collaborators.
