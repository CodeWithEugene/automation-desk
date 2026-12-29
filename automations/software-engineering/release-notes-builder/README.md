# Release notes from merged pull requests, checked and approved

When a version tag is pushed, collects the pull requests in that range, has Claude write user-facing sentences, checks them, saves a draft release and publishes it after a yes.

![Flow of Release notes from merged pull requests, checked and approved: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** releases, changelog, github, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/release-notes-builder/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin release-notes-builder` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Release notes are written from memory on release day, or generated as a dump of commit titles that means nothing to users. Reverted work is announced, breaking changes hide between chores, and a direct commit to the branch is missed altogether.

**Who it helps:** Maintainers, Product engineering teams, Developer relations.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody reads the commit log and rewrites it by hand | A draft is ready minutes after the tag |
| A feature that was reverted is still announced | The change and its revert cancel out |
| A breaking change ships in a minor version unnoticed | The draft warns before anything is public |

## How it works

**Trigger.** GitHub push event for a tag like v1.4.0.

1. **Tag pushed** (trigger). Other refs are logged and ignored.
2. **Find the range** (fetch). Previous published version, commits and merged pull requests.
3. **Write sentences** (ai). One sentence per pull request from its title and description.
4. **Check and assemble** (logic). Categories, reverts, rejected text and warnings.
5. **Save a draft** (action). Nothing is public yet.
6. **Approve** (human). A maintainer reads the warnings and publishes or leaves the draft.
7. **Publish and tell** (action). The release goes public and the channel is told.
8. **Log** (store). Published, kept as draft, empty or ignored.

### Decision rules

- Sections in order of precedence: breaking (a ! mark, label or BREAKING CHANGE), security, reverted, added, fixed, changed.
- refactor, chore, ci, test, docs and build are counted but not listed. skip-changelog is left out.
- A revert of a pull request from the same range removes both.
- A summary must be at most 200 characters, the highlight 400, with no link, @ or line break.
- Breaking changes need a major version, or a minor one below 1.0.0, else a warning.
- Mainline commits with no matched pull request, and unread commits, are warnings.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `commits` | array of {sha, message, parent} | GitHub compare API | yes |  |
| `pulls` | merged pull requests whose merge commit is in the range | GitHub pulls API | yes |  |
| `ai` | {entries, highlight} or {error} | Claude | yes |  |
| `tag and previousTag` | text | Event and releases API | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `body` | markdown | GitHub release |  |
| `warnings` | array | Approval message and log |  |
| `status` | draft or empty | Routing |  |

### Example

Two user-facing changes, one internal, one direct commit.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T09:00:00.000Z",
  "repo": "example-org/shop",
  "tag": "v1.4.0",
  "previousTag": "v1.3.0",
  "commits": [
    {
      "sha": "a1a1a1a1",
      "message": "feat: export invoices as CSV (#31)",
      "parent": "base0000"
    },
    {
      "sha": "b2b2b2b2",
      "message": "wip on branch",
      "parent": "a1a1a1a1"
    },
    {
      "sha": "c3c3c3c3",
      "message": "Merge pull request #32",
      "parent": "a1a1a1a1"
    },
    {
      "sha": "d4d4d4d4",
      "message": "chore: bump lint tool (#33)",
      "parent": "c3c3c3c3"
    },
    {
      "sha": "e5e5e5e5",
      "message": "hotfix typo",
      "parent": "d4d4d4d4"
    }
  ],
  "totalCommits": 5,
  "pulls": [
    {
      "number": 31,
      "title": "feat: export invoices as CSV",
      "body": "Adds a CSV button to the invoice list.",
      "labels": [],
      "author": "mira",
      "isBot": false,
      "association": "FIRST_TIME_CONTRIBUTOR",
      "mergeSha": "a1a1a1a1"
    },
    {
      "number": 32,
      "title": "fix(auth): keep users signed in after a password change",
      "body": "",
      "labels": [],
      "author": "sol",
      "isBot": false,
      "association": "CONTRIBUTOR",
      "mergeSha": "c3c3c3c3"
    },
    {
      "number": 33,
      "title": "chore: bump lint tool",
      "body": "",
      "labels": [],
      "author": "renovate[bot]",
      "isBot": true,
      "association": "CONTRIBUTOR",
      "mergeSha": "d4d4d4d4"
    }
  ],
  "ai": {
    "entries": [
      {
        "number": 31,
        "summary": "You can now export the invoice list as a CSV file."
... 9 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "draft",
  "tag": "v1.4.0",
  "body": "CSV export for invoices.\n\n## Added\n- You can now export the invoice list as a CSV file. (#31) by @mira\n\n## Fixed\n- Changing your password no longer signs you out. (#32) by @sol\n\n## New contributors\n- @mira\n\n**Full changes:** https://github.com/example-org/shop/compare/v1.3.0...v1.4.0",
  "warnings": [
    "1 commit(s) reached the branch without a matched pull request: e5e5e5e hotfix typo"
  ],
  "counts": {
    "listed": 2,
    "internal": 1,
    "skipped": 0,
    "cancelled": 0
  },
  "approvalText": "Release notes for example-org/shop v1.4.0 are saved as a draft (2 changes, 1 internal left out).\nCheck first:\n- 1 commit(s) reached the branch without a matched pull request: e5e5e5e hotfix typo\nPublish the release?",
  "message": "example-org/shop v1.4.0 is released: 2 changes since v1.3.0."
}
```

</details>

## The AI step

Writes one user-facing sentence per pull request and a short highlight.

**Guardrail:** Only numbers that were sent are used. Text over its limit or with links, mentions or line breaks is replaced by the title. A person approves before publishing.

## Set it up

1. Create a Google Sheet tab Releases (loggedAt, repo, tag, outcome, detail).
2. Add a push webhook with the secret header, and connect GitHub (contents write), Anthropic, Slack and Google Sheets.
3. Publish the first release by hand, then push the next version tag.

### n8n

The workflow has 27 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Tag pushed | webhook | yes |
| Settings | set | no |
| Read ref | code | no |
| Version tag? | if | no |
| Log ignored ref | googleSheets | yes |
| List releases | httpRequest | yes |
| Pick previous tag | code | no |
| Release not yet made? | if | no |
| Has a previous release? | if | no |
| No earlier release | slack | yes |
| Compare with last release | httpRequest | yes |
| Fetch merged pull requests | httpRequest | yes |
| Match pull requests | code | no |
| Write summaries request | httpRequest | yes |
| Write summaries | code | no |
| Build input | code | no |
| Assemble and check notes | code (logic.js) | no |
| Anything to tell users? | if | no |
| Save draft release | httpRequest | yes |
| Approve release notes | slack | yes |
| Publish approved? | if | no |
| Publish release | httpRequest | yes |
| Announce release | slack | yes |
| Log published | googleSheets | yes |
| Log kept draft | googleSheets | yes |
| Say nothing to release | slack | yes |
| Log empty release | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `SHEET_ID`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/release-notes-builder/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin release-notes-builder -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/release-notes-builder` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Tag pushed | GitHub webhook | GitHub trigger |
| Find the range | GitHub API | Webhooks by Zapier |
| Write sentences | Anthropic Claude | Anthropic Claude |
| Check and assemble | HTTP to serve.py | Webhooks to serve.py |
| Save a draft | GitHub | GitHub |
| Approve | Slack | Slack |
| Publish and tell | GitHub and Slack | GitHub and Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses or fails | Titles are used, and the approval message says so |
| The repository has no earlier release | A message asks for the first notes by hand |
| Rebase merging | Only the last commit of a pull request matches; the others are listed as direct commits |
| Very large ranges | 250 commits and the 100 most recently updated closed pull requests are read, and gaps show as warnings |

**Running it twice.** If any release, draft included, already exists for the tag, the run stops. Delete the draft to build it again.

**Security and privacy.** Contributor text is data to the model, and its output is filtered for links and mentions. Public repositories only send public text; for private ones check your data policy before using Claude.

**Limits.** Pre-release tags are not handled. It does not write CHANGELOG.md or choose the version number.

## Measure it

- Time from tag to published notes
- Share of drafts published unchanged
- Warnings per release

## Sources

- [GitHub Docs: Automatically generated release notes](https://docs.github.com/en/repositories/releasing-projects-on-github/automatically-generated-release-notes). The built-in label-based list this improves on.
- [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Write for people, group by kind of change, do not dump commit logs.
- [GitHub REST API: Commits and compare](https://docs.github.com/en/rest/commits/commits). The 250 commit limit of a comparison.
- [GitHub REST API: Releases](https://docs.github.com/en/rest/releases/releases). Draft and publish fields.
