# Stale pull request reminders that find who has the next move

Each weekday, works out whether a quiet pull request waits on the reviewer, the author or a merge, reminds only that person, escalates when reminders fail, and closes abandoned work only after a lead agrees.

![Flow of Stale pull request reminders that find who has the next move: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** github, graphql, code-review, engineering

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/stale-pr-nudger/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin stale-pr-nudger` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Stale bots count days since the last update and label the pull request. They do not say whose move it is, so the author is told off for a review nobody did. Comments reset the clock, labels pile up and people mute the bot. Automatic closing then throws away work that was only waiting for a reviewer.

**Who it helps:** Engineering teams, Open-source maintainers, Delivery leads.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A label says the pull request is stale but not who should act | One direct message goes to the person with the next move and lists all their pull requests |
| The same reminder arrives every day until it is ignored | Reminders are spaced, counted from the last real move, and go to a lead after three |
| A bot closes work on a timer | A lead sees the list and approves before anything is closed |

## How it works

**Trigger.** Weekdays at 09:00. Only working days count towards any threshold.

1. **Weekday schedule** (trigger). Runs on working days only.
2. **Read open pull requests** (fetch). One GraphQL query returns reviews, requests, comments and checks.
3. **Read reminder history** (fetch). Past reminders and the team list.
4. **Find the next move** (logic). Conflicts and failing checks put it on the author, approval on merge, open requests on reviewers.
5. **Remind one person** (action). Groups everything a person owes into one message.
6. **Escalate** (decision). After three reminders, or with no reviewer, the lead is told once.
7. **Approve closing** (human). Abandoned work is listed and a lead says yes or no.
8. **Log** (store). Reminders, escalations and the lead's answer are kept.

### Decision rules

- Order of checks: merge conflict or failing checks (author), approved (author to merge), open review request (reviewer), newer review than the author's last push or comment (author), otherwise reviewers look again.
- A reviewer is reminded after 1 working day, the limit Google's review guide gives for a first response. An author after 2, an approved merge after 1.
- Reminders repeat at most every 2 working days. After 3 with no movement the lead is told and reminders stop.
- A push or reply moves the ball and resets the count.
- Waiting on the author for 10 working days proposes closing. A no is remembered until the author moves again.
- Drafts and pull requests labelled on-hold or blocked are left alone.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `prs` | array of open pull requests with reviews, requests, comments, last commit and check state | GitHub GraphQL | yes | The 50 least recently updated |
| `log` | array of {loggedAt, prNumber, kind} | Google Sheet | no |  |
| `team` | map of login to Slack ID | Google Sheet | yes |  |
| `settings` | object | Settings | yes | Reviewer 1 day, author 2, merge 1, repeat 2, close 10 |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `nudges` | array of {login, to, text} | Slack direct message |  |
| `escalations` | array of lines | Lead channel |  |
| `closes` | array | Approval, then GitHub |  |
| `rows` | array | Google Sheet |  |

### Example

Each pull request goes to whoever has the next move.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T09:00:00.000Z",
  "repo": "example-org/shop",
  "prs": [
    {
      "number": 11,
      "title": "Change 11",
      "url": "https://github.com/example-org/shop/pull/11",
      "draft": false,
      "createdAt": "2026-01-05T09:00:00Z",
      "author": "amara",
      "mergeable": "MERGEABLE",
      "decision": "REVIEW_REQUIRED",
      "labels": [],
      "requested": [
        "bo"
      ],
      "reviews": [],
      "comments": [],
      "lastCommitAt": "2026-01-06T09:00:00Z",
      "checks": "SUCCESS"
    },
    {
      "number": 12,
      "title": "Change 12",
      "url": "https://github.com/example-org/shop/pull/12",
      "draft": false,
      "createdAt": "2026-01-02T09:00:00Z",
      "author": "chen",
      "mergeable": "MERGEABLE",
      "decision": "CHANGES_REQUESTED",
      "labels": [],
      "requested": [],
      "reviews": [
        {
          "author": "bo",
          "state": "CHANGES_REQUESTED",
          "at": "2026-01-05T10:00:00Z"
        }
      ],
      "comments": [],
      "lastCommitAt": "2026-01-02T09:00:00Z",
      "checks": "SUCCESS"
    },
    {
      "number": 13,
      "title": "Change 13",
      "url": "https://github.com/example-org/shop/pull/13",
      "draft": false,
      "createdAt": "2025-12-15T09:00:00Z",
      "author": "dana",
      "mergeable": "MERGEABLE",
      "decision": "REVIEW_REQUIRED",
      "labels": [],
      "requested": [],
      "reviews": [],
      "comments": [],
      "lastCommitAt": "2025-12-18T09:00:00Z",
      "checks": "FAILURE"
    },
    {
      "number": 14,
      "title": "Change 14",
      "url": "https://github.com/example-org/shop/pull/14",
      "draft": true,
      "createdAt": "2026-01-06T09:00:00Z",
      "author": "eli",
      "mergeable": "MERGEABLE",
      "decision": "REVIEW_REQUIRED",
      "labels": [],
... 65 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "nudges": [
    {
      "login": "bo",
      "to": "U02",
      "text": "These are waiting on you in example-org/shop:\n- <https://github.com/example-org/shop/pull/11|#11 Change 11> is waiting for your review (2 working days)"
    },
    {
      "login": "chen",
      "to": "U03",
      "text": "These are waiting on you in example-org/shop:\n- <https://github.com/example-org/shop/pull/12|#12 Change 12> has review feedback to answer (3 working days)"
    }
  ],
  "rows": [
    {
      "loggedAt": "2026-01-08T09:00:00.000Z",
      "prNumber": 11,
      "kind": "reviewer",
      "to": "bo",
      "detail": "is waiting for your review"
    },
    {
      "loggedAt": "2026-01-08T09:00:00.000Z",
      "prNumber": 12,
      "kind": "author",
      "to": "chen",
      "detail": "has review feedback to answer"
    },
    {
      "loggedAt": "2026-01-08T09:00:00.000Z",
      "prNumber": 15,
      "kind": "escalate",
      "to": "lead",
      "detail": "is waiting for your review"
    }
  ],
  "closes": [
    {
      "number": 13,
      "line": "<https://github.com/example-org/shop/pull/13|#13 Change 13> has failing checks (15 working days)",
      "author": "dana",
      "days": 15
    }
  ],
  "escalations": [
    "<https://github.com/example-org/shop/pull/15|#15 Change 15> is waiting for your review (8 working days). 3 reminders to bo had no effect"
  ],
  "counts": {
    "open": 5,
    "skipped": 1,
... 8 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs Reminders (loggedAt, prNumber, kind, to, detail) and Team (login, slackId).
2. Connect GitHub, Slack and Google Sheets, then set the repository, sheet ID and channels in Settings.
3. Run once with a test channel and read the digest before pointing it at the team.

### n8n

The workflow has 30 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Weekday mornings | scheduleTrigger | no |
| Settings | set | no |
| Write the query | code | no |
| Fetch open pull requests | httpRequest | yes |
| Shape pull requests | code | no |
| Read reminder log | googleSheets | yes |
| Shape the log | code | no |
| Read team | googleSheets | yes |
| Build input | code | no |
| Find the next move | code (logic.js) | no |
| Anyone to remind? | if | no |
| One per person | splitOut | no |
| Remind the person | slack | yes |
| Anything to record? | if | no |
| One row per pull request | splitOut | no |
| Log reminders | googleSheets | yes |
| Anything stuck? | if | no |
| Escalate to lead | slack | yes |
| Anything abandoned? | if | no |
| Ask lead to close | slack | yes |
| Close approved? | if | no |
| One per close | code | no |
| Explain the close | httpRequest | yes |
| Restore the close list | code | no |
| Close the pull request | httpRequest | yes |
| Rows for closed | code | no |
| Log closed | googleSheets | yes |
| Rows for kept | code | no |
| Log kept open | googleSheets | yes |
| Post the digest | slack | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `AUTHOR_DAYS`, `CLOSE_DAYS`, `HOLD_LABELS`, `IGNORE_USERS`, `LEAD_CHANNEL`, `MAX_NUDGES`, `MERGE_DAYS`, `REPEAT_DAYS`, `REPO_NAME`, `REPO_OWNER`, `REVIEWER_DAYS`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/software-engineering/stale-pr-nudger/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin stale-pr-nudger -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/stale-pr-nudger` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekday schedule | Scheduler | Schedule by Zapier |
| Read open pull requests | GitHub GraphQL call | Webhooks by Zapier |
| Read reminder history | Google Sheets | Google Sheets |
| Find the next move | HTTP to serve.py | Webhooks to serve.py |
| Remind one person | Slack | Slack |
| Escalate | Router | Paths |
| Approve closing | Slack | Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| GitHub returns a GraphQL error | The run stops before any message is sent |
| A login has no Slack ID | The reminder goes to the team channel with the login named |
| Nobody answers the close question | No answer counts as no and nothing is closed |
| A commit keeps an old date after a rebase or late push | The author may look idle. Comment on the pull request to reset the clock |

**Running it twice.** Every reminder is logged with its time. A second run the same day finds the log entry and stays quiet.

**Security and privacy.** Needs pull requests read and, for closing, pull requests write. Titles are sent to Slack, so use a private channel for private repositories.

**Limits.** Public holidays are not known. Only one repository and 50 pull requests per run. A requested team is reminded as one entry in the team tab.

## Measure it

- Median working days to first review
- Pull requests older than 10 working days
- Reminders per merged pull request

## Sources

- [actions/stale](https://github.com/actions/stale). The common day-counting approach and its exemption labels.
- [Google engineering practices: Speed of code reviews](https://google.github.io/eng-practices/review/reviewer/speed.html). One business day as the longest wait for a review response.
- [GitHub GraphQL API: Pull requests](https://docs.github.com/en/graphql/reference/pulls). Fields for review requests, reviews and mergeability.
