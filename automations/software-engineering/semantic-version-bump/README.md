# Next semantic version and release pull request

On every push to main, works out the next version from the commits since the last tag, questions it when public files disappeared, and keeps one release pull request up to date.

![Flow of Next semantic version and release pull request: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** releases, semver, conventional-commits, github

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/semantic-version-bump/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin semantic-version-bump` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Choosing the version number is left to whoever cuts the release. A breaking change goes out as a patch because one commit message said "fix", or nothing is released for weeks because nobody wants to work it out.

**Who it helps:** Library and SDK maintainers, Platform teams publishing internal packages, Open-source projects.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody reads the log to choose a number | The number follows written rules on every push |
| A removed public file ships as a minor release | The team is asked before the pull request is written |
| A script rewrites the release branch over manual edits | Hand-made commits stop the run and are reported |

## How it works

**Trigger.** GitHub push events on the main branch, except the release commit itself.

1. **Push to main** (trigger). Other branches and release commits are ignored.
2. **Read history** (fetch). Last version tag, commits, changed files and package.json.
3. **Read the open release** (fetch). Release pull request, its commits and the branch.
4. **Work out the version** (logic). Commit levels, reverts, Release-As and the public file check.
5. **Stop safely** (decision). Nothing to release, already bumped or hand-edited branch.
6. **Confirm a doubtful version** (human). Asks whether removed public files make it breaking.
7. **Write the release branch** (action). One commit that changes package.json on top of main.
8. **Log** (store). Every push gets an outcome.

### Decision rules

- Breaking (! or a BREAKING CHANGE footer) is major, feat is minor, fix, perf and revert are patch. Other types release nothing.
- Below 1.0.0 a breaking change moves the minor number.
- A revert of a commit in the same range cancels both.
- Release-As: x.y.z wins if it is newer than the last tag.
- A removed or renamed file under a public path, without a declared break, asks before choosing.
- No new pull request content, a version already in package.json, or manual commits on release/next: nothing is written.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `lastTag` | text | GitHub tags | yes |  |
| `commits and files` | arrays | GitHub compare | yes |  |
| `manifest` | text | package.json at the pushed commit | yes |  |
| `releasePr, branchCommits and branchExists` | object | GitHub | no |  |
| `settings` | {publicPaths} | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | write, blocked or none | Routing |  |
| `normal and breaking` | {version, title, body, manifest} | Release branch and pull request |  |
| `needsConfirm` | boolean | Approval |  |

### Example

A feature says minor, a removed public file asks whether it is major.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T09:00:00.000Z",
  "repo": "example-org/shop-sdk",
  "head": "headsha0",
  "lastTag": "v1.4.2",
  "manifest": "{\n  \"name\": \"shop-sdk\",\n  \"version\": \"1.4.2\",\n  \"engines\": {\"node\": \">=20\"}\n}\n",
  "commits": [
    {
      "sha": "aaaaaaa1",
      "message": "feat(cart): add saved carts (#51)"
    },
    {
      "sha": "bbbbbbb2",
      "message": "fix: round tax correctly (#52)"
    },
    {
      "sha": "ccccccc3",
      "message": "chore: update tooling"
    }
  ],
  "files": [
    {
      "filename": "src/api/legacy.ts",
      "status": "removed",
      "previous": null
    },
    {
      "filename": "src/cart.ts",
      "status": "modified",
      "previous": null
    }
  ],
  "releasePr": null,
  "branchCommits": [],
  "branchExists": false,
  "settings": {
    "publicPaths": [
      "src/api/"
    ]
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "write",
  "detail": "v1.4.2 to 1.5.0",
  "needsConfirm": true,
  "normal": {
    "version": "1.5.0",
    "title": "chore(release): 1.5.0",
    "body": "Releases 1.5.0 (last tag v1.4.2). Merge to accept, then tag the merge commit.\n\n## Features\n- feat(cart): add saved carts (#51) (aaaaaaa)\n\n## Fixes\n- fix: round tax correctly (#52) (bbbbbbb)",
    "manifest": "{\n  \"name\": \"shop-sdk\",\n  \"version\": \"1.5.0\",\n  \"engines\": {\"node\": \">=20\"}\n}\n"
  },
  "breaking": {
    "version": "2.0.0",
    "title": "chore(release): 2.0.0",
    "body": "Releases 2.0.0 (last tag v1.4.2). Merge to accept, then tag the merge commit.\n\n## Features\n- feat(cart): add saved carts (#51) (aaaaaaa)\n\n## Fixes\n- fix: round tax correctly (#52) (bbbbbbb)",
    "manifest": "{\n  \"name\": \"shop-sdk\",\n  \"version\": \"2.0.0\",\n  \"engines\": {\"node\": \">=20\"}\n}\n"
  },
  "warnings": [],
  "message": "example-org/shop-sdk: the commits say 1.5.0, but public files were removed or renamed: src/api/legacy.ts.\nRelease it as 2.0.0 (breaking) instead? No keeps 1.5.0."
}
```

</details>

## Set it up

1. Tag the current release, for example v1.4.2, and use Conventional Commit titles when squash merging.
2. Create a Google Sheet tab Versions (loggedAt, repo, head, outcome, detail). Add a push webhook and connect GitHub, Slack and Google Sheets.
3. Set publicPaths to the folders that form your public interface, and tag the merge commit after merging a release pull request.

### n8n

The workflow has 37 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Push to main | webhook | yes |
| Settings | set | no |
| Read push | code | no |
| Push to main branch? | if | no |
| Log ignored push | googleSheets | yes |
| List tags | httpRequest | yes |
| Pick last version | code | no |
| Any version tag? | if | no |
| Ask for a first tag | slack | yes |
| Compare since last tag | httpRequest | yes |
| Fetch package.json | httpRequest | yes |
| Find release pull request | httpRequest | yes |
| Note release pull request | code | no |
| Release already open? | if | no |
| Fetch release branch commits | httpRequest | yes |
| Collect branch commits | code | no |
| No release open | code | no |
| Look for release branch | httpRequest | yes |
| Build input | code | no |
| Work out next version | code (logic.js) | no |
| Route by outcome | switch | no |
| Version in doubt? | if | no |
| Confirm the version | slack | yes |
| Settle the version | code | no |
| Create tree | httpRequest | yes |
| Create commit | httpRequest | yes |
| Branch exists? | if | no |
| Move release branch | httpRequest | yes |
| Create release branch | httpRequest | yes |
| Pull request open? | if | no |
| Update release pull request | httpRequest | yes |
| Open release pull request | httpRequest | yes |
| Tell the team | slack | yes |
| Log proposal | googleSheets | yes |
| Report blocked release | slack | yes |
| Log blocked | googleSheets | yes |
| Log nothing to do | googleSheets | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `MAIN_BRANCH`, `PUBLIC_PATHS`, `SHEET_ID`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/semantic-version-bump/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin semantic-version-bump -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/semantic-version-bump` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Push to main | GitHub webhook | GitHub trigger |
| Read history | GitHub API | Webhooks by Zapier |
| Read the open release | GitHub API | Webhooks by Zapier |
| Work out the version | HTTP to serve.py | Webhooks to serve.py |
| Stop safely | Router | Paths |
| Confirm a doubtful version | Slack | Slack |
| Write the release branch | GitHub Git data API | Webhooks by Zapier |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| No version tag | A message asks for one; nothing is guessed |
| Commits are not Conventional Commits | They do not count and are listed on the pull request |
| Nobody answers the version question | No answer keeps the version the commits give |
| A tag is not created after merging | The version stays ahead of the tag and the flow waits |

**Running it twice.** The same commits give the same title and body, so an existing release pull request is left alone.

**Security and privacy.** Needs contents and pull requests write. Only release/next is ever force-updated. Protect main so the release pull request is reviewed.

**Limits.** One package.json at the root; lockfiles, monorepos and pre-releases are not handled. It does not tag or publish. The first 250 commits and 300 files are read.

## Measure it

- Days between a fix and its release
- Releases whose number was corrected by hand
- Share of commits that did not count

## Sources

- [Semantic Versioning 2.0.0](https://semver.org/). Version rules and the unstable 0.y.z range.
- [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/). Commit types and breaking change markers.
- [release-please](https://github.com/googleapis/release-please). The release pull request practice and Release-As.
- [GitHub REST API: Git trees](https://docs.github.com/en/rest/git/trees). Writing a file change from plain text.
- [GitHub REST API: Git references](https://docs.github.com/en/rest/git/refs). Creating and force-updating the release branch.
