# Documentation drift check for pull requests

Finds documentation lines that still mention a setting, option, route or file a pull request removes, has Claude judge each one with a quoted proof, and sets a commit status.

![Flow of Documentation drift check for pull requests: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** documentation, github, pull-requests, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/docs-drift-detector/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin docs-drift-detector` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A pull request renames a script or drops an environment variable, the tests pass, and the README still tells people to use the old one. Reviewers look at the changed files, so lines in files nobody touched are never read. Asking a model to read all the docs on every change is slow and produces vague advice that people learn to ignore.

**Who it helps:** Maintainers, Platform teams with setup guides, Technical writers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Reviewers must remember which pages mention what | Names removed by the diff are searched for in every document |
| A new joiner finds the broken instruction | The author sees the file and line while the change is still open |
| Automated doc advice is vague | Every finding quotes words from one line, checked before it counts |

## How it works

**Trigger.** GitHub pull_request events (opened, synchronize, reopened, ready_for_review, labeled, unlabeled).

1. **Receive the event** (trigger). Ignores drafts, closed pull requests and commits already judged.
2. **Find removed names** (logic). Takes settings, command options, routes and file paths that the diff removes and does not add back.
3. **Search the documentation** (fetch). Reads up to 40 documents at the head commit and keeps the lines that mention a removed name.
4. **Judge each mention** (ai). Claude says whether each line is now wrong and quotes it.
5. **Check the answer** (decision). Accepts a finding only if the line number and quote are real.
6. **Report** (action). Sets a commit status and creates or updates one comment.
7. **Ask a person** (human). Unclear results go to the documentation channel.
8. **Log** (store). Records the verdict for each commit.

### Decision rules

- The docs-not-needed label passes the check.
- A removed line supplies a name only if no added line has the same name. CHANGELOG, docs/adr/ and docs/upgrading/ are not searched.
- No matching line, or every line judged still correct, is a success.
- A line judged stale with a quote found on that line fails the check, even if other lines are unclear.
- No usable model answer, a line not judged or judged twice, or a quote that is empty or not on the line gives pending.
- More than 20 matching lines, more than 40 documents, 100 changed files or a truncated tree can never give success.
- One comment per pull request is updated, and marked resolved when the problem is fixed.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `pr` | {repo, number, sha, title} | Webhook | yes |  |
| `candidates` | array of {id, path, line, text, name, kind} | Documentation at the head commit | yes | Lines that mention a removed name |
| `answer` | {findings} or {error} or null | Claude | no |  |
| `skip` | boolean | Pull request label | yes |  |
| `truncated` | boolean | Collect stage | yes |  |
| `overflow` | number | Collect stage | yes | Matching lines beyond the limit of 20 |
| `commentId` | number or null | Earlier comment | no |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `state` | success, failure or pending | Commit status |  |
| `stale` | array | Pull request comment |  |
| `unsure` | array | Comment and Slack |  |
| `commentAction` | create, update or none | Routing |  |

### Example

recorded run: two stale lines fail the check.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "pr": {
    "repo": "acme/shop",
    "number": 57,
    "sha": "abc1234",
    "title": "Drop the legacy token"
  },
  "skip": false,
  "truncated": false,
  "overflow": 0,
  "candidates": [
    {
      "id": 1,
      "path": "README.md",
      "line": 3,
      "text": "Set LEGACY_TOKEN before starting the server.",
      "name": "LEGACY_TOKEN",
      "kind": "setting"
    },
    {
      "id": 2,
      "path": "docs/config.md",
      "line": 2,
      "text": "Run scripts/migrate.sh after each deploy.",
      "name": "scripts/migrate.sh",
      "kind": "file"
    },
    {
      "id": 3,
      "path": "docs/config.md",
      "line": 3,
      "text": "LEGACY_TOKEN was removed in 2.0; use APP_TOKEN.",
      "name": "LEGACY_TOKEN",
      "kind": "setting"
    }
  ],
  "answer": {
    "findings": [
      {
        "id": 1,
        "stale": true,
        "quote": "Set LEGACY_TOKEN",
        "replacement": "Set APP_TOKEN before starting the server.",
        "reason": "The server no longer reads this setting."
      },
      {
        "id": 2,
        "stale": true,
        "quote": "scripts/migrate.sh",
        "replacement": "Run scripts/db-migrate.sh after each deploy.",
        "reason": "The script was renamed."
      },
      {
        "id": 3,
        "stale": false,
        "quote": "",
        "replacement": "",
        "reason": "It describes the removal."
      }
    ]
  },
  "commentId": null
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "repo": "acme/shop",
  "number": 57,
  "sha": "abc1234",
  "state": "failure",
  "description": "2 documentation line(s) are now out of date.",
  "stale": [
    {
      "path": "README.md",
      "line": 3,
      "name": "LEGACY_TOKEN",
      "quote": "Set LEGACY_TOKEN",
      "replacement": "Set APP_TOKEN before starting the server.",
      "reason": "The server no longer reads this setting."
    },
    {
      "path": "docs/config.md",
      "line": 2,
      "name": "scripts/migrate.sh",
      "quote": "scripts/migrate.sh",
      "replacement": "Run scripts/db-migrate.sh after each deploy.",
      "reason": "The script was renamed."
    }
  ],
  "unsure": [],
  "comment": "<!-- docs-drift -->\n**Documentation check:** 2 documentation line(s) are now out of date.\n\n- `README.md` line 3 still says \"Set LEGACY_TOKEN\" (`LEGACY_TOKEN` was removed). The server no longer reads this setting.\n  Suggested line: Set APP_TOKEN before starting the server.\n- `docs/config.md` line 2 still says \"scripts/migrate.sh\" (`scripts/migrate.sh` was removed). The script was renamed.\n  Suggested line: Run scripts/db-migrate.sh after each deploy.\n\nFix the lines and push, or add the label docs-not-needed.",
  "commentAction": "create",
  "commentId": null,
  "needsPerson": false
}
```

</details>

## The AI step

Claude reads the changed lines and each matching documentation line, and says whether that line is now wrong, with a replacement.

**Guardrail:** A finding counts only if its id is a real candidate and its quote appears on that line. A refusal, a missing or duplicate judgement, or an invented quote sends the line to a person. Claude cannot edit files.

## Set it up

1. Add a webhook for pull_request events pointing at the n8n webhook URL.
2. Create a Google Sheet with a Checks tab: at, pr, sha, state, stale, unsure.
3. Add GitHub, Anthropic, Slack and Google Sheets credentials, and set the channel in Settings.
4. Watch the results for two weeks before making docs-drift a required status.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Pull request webhook | webhook | yes |
| Settings | set | no |
| Read the event | code | no |
| Needs a check? | if | no |
| Read commit statuses | httpRequest | yes |
| Has this commit been judged? | code | no |
| New work? | if | no |
| Read file tree | httpRequest | yes |
| Find earlier comment | httpRequest | yes |
| Pick earlier comment | code | no |
| List changed files | httpRequest | yes |
| Find removed names | code | no |
| Anything to search for? | if | no |
| One item per document | splitOut | no |
| Fetch document | httpRequest | yes |
| Find stale lines | code | no |
| Any mentions? | if | no |
| Judge each mention request | httpRequest | yes |
| Judge each mention | code | no |
| Gather evidence | code | no |
| Judge drift | code (logic.js) | no |
| Set commit status | httpRequest | yes |
| Comment how? | switch | no |
| Post comment | httpRequest | yes |
| Update comment | httpRequest | yes |
| Needs a person? | if | no |
| Ask the docs team | slack | yes |
| Log result | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `GITHUB_API`, `IGNORE_PATHS`, `MAX_CANDIDATES`, `MAX_DOCS`, `SHEET_ID`, `SKIP_LABEL`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/docs-drift-detector/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin docs-drift-detector -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/docs-drift-detector` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the event | GitHub webhook | GitHub trigger |
| Find removed names | HTTP to serve.py | Webhooks to serve.py |
| Search the documentation | GitHub | GitHub |
| Judge each mention | Anthropic Claude | Anthropic |
| Check the answer | HTTP to serve.py | Webhooks to serve.py |
| Report | GitHub | GitHub |
| Ask a person | Slack | Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The documentation describes behaviour without naming anything | It is not found. This check only follows names |
| A common word is also a removed name | Claude judges it not stale. Add the label if it still blocks |
| Model refusal or outage | The status is pending and a person is asked |
| GitHub is unavailable | The run fails. Redeliver the webhook |

**Running it twice.** A commit that already has a docs-drift status is skipped unless a label changed. The comment is found by a hidden marker and updated, not repeated.

**Security and privacy.** Code lines and documentation lines are sent to the Claude API, so check your policy first. Use a token limited to the repository. n8n does not verify GitHub's webhook signature here: put a gateway that checks X-Hub-Signature-256 in front.

**Limits.** It reads the first 100 changed files and comments. It sees removed names only, not changed defaults or new settings that lack documentation. Patches that GitHub omits for large files are not read.

## Measure it

- Stale lines fixed before merge
- Checks overridden with the label
- Share of commits that end pending

## Sources

- [Drift review: the check code review doesn't do](https://dev.to/citakilkay/drift-review-the-check-code-review-doesnt-do-14bf). The approach of picking lines by shared names first and asking a model about one line at a time, and its blind spot.
- [GitHub REST: pull request files](https://docs.github.com/en/rest/pulls/pulls). Patch, status and previous file name.
- [GitHub REST: git trees](https://docs.github.com/en/rest/git/trees). Recursive listing and the truncated flag.
- [GitHub REST: commit statuses](https://docs.github.com/en/rest/commits/statuses). Status states and context.
