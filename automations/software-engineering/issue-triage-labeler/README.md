# New issue triage with duplicate and security checks

Classifies each new GitHub issue, checks the answer against the repository's labels and search results, keeps possible vulnerabilities private and asks for missing details.

![Flow of New issue triage with duplicate and security checks: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** github, issues, triage, claude, open-source

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/issue-triage-labeler/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin issue-triage-labeler` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

New issues sit unlabelled until a maintainer has an hour. Duplicates split the discussion, reports without a version wait weeks for a question, and now and then somebody posts a vulnerability in public and it gets a "bug" label.

**Who it helps:** Open-source maintainers, Product engineering teams, Support engineers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A maintainer reads every issue to label it | Clear cases are labelled within a minute and unclear ones are listed for a person |
| The reporter is asked for the version a week later | The question is posted at once |
| A vulnerability sits in the public tracker | Nothing public is added and the security channel is told |

## How it works

**Trigger.** GitHub issues events. Only newly opened, unlabelled issues from people.

1. **Issue opened** (trigger). Edits, bots and labelled issues are logged and ignored.
2. **Gather context** (fetch). Repository labels and up to ten similar issues.
3. **Classify** (ai). Type, area, priority with a quote, security, duplicate and missing details.
4. **Check the answer** (logic). Words for security and urgency, real labels, real issue numbers and title overlap.
5. **Route** (decision). Six outcomes with a different response each.
6. **Label and reply** (action). Adds labels and comments, never closes.
7. **Tell people** (human). Security, urgent and unclear issues go to Slack.
8. **Log** (store). Route, labels and corrections for each issue.

### Decision rules

- Security words or a security flag: private alert only, nothing on the issue.
- A new author, 3 or more links and under 300 characters: possible spam.
- A failed answer, type other, or confidence under 0.7: a person triages.
- A duplicate needs a searched issue number, and title overlap of 0.3 or confidence of 0.9.
- Bugs without steps or version get one question, unless priority is p1.
- p1 needs a real quote. Words such as crash or data loss raise p3 to p2.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `issue` | {number, title, body, url, newAuthor} | GitHub webhook | yes |  |
| `labels` | array | GitHub labels API | yes | Areas are labels named area:* |
| `candidates` | array of {number, title} | GitHub search | no |  |
| `ai` | classification or {error} | Claude | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `route` | security, spam, human, duplicate, needs_info or triaged | Routing |  |
| `labels` | array | GitHub |  |
| `comment` | text | GitHub issue |  |
| `message` | text | Slack |  |

### Example

A crash with evidence is labelled and raised as urgent.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T09:00:00.000Z",
  "repo": "example-org/shop",
  "issue": {
    "number": 120,
    "title": "Export report crashes on large ranges",
    "body": "The app crashes when I export a report with more than 100 rows.\nSteps: open Reports, pick last year, press Export.\nVersion 4.2.0.",
    "url": "https://github.com/example-org/shop/issues/120",
    "newAuthor": true
  },
  "labels": [
    "bug",
    "feature",
    "area:reports",
    "area:billing",
    "priority:p1"
  ],
  "candidates": [
    {
      "number": 88,
      "title": "CSV export of report is slow"
    }
  ],
  "ai": {
    "type": "bug",
    "area": "reports",
    "priority": "p1",
    "priorityQuote": "crashes when I export a report",
    "security": false,
    "duplicateOf": 0,
    "confidence": 0.93,
    "hasSteps": true,
    "hasVersion": true
  },
  "settings": {
    "minConfidence": 0.7,
    "sureConfidence": 0.9,
    "minOverlap": 0.3,
    "spamLinks": 3,
    "spamMaxChars": 300
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "route": "triaged",
  "number": 120,
  "labels": [
    "bug",
    "area:reports",
    "priority:p1"
  ],
  "comment": "",
  "message": ":rotating_light: Urgent bug: https://github.com/example-org/shop/issues/120 \"Export report crashes on large ranges\"\nEvidence: \"crashes when I export a report\"",
  "priority": "p1",
  "duplicateOf": 0,
  "notes": []
}
```

</details>

## The AI step

Proposes type, area, priority, duplicate and whether details are missing.

**Guardrail:** Areas must exist as labels, duplicates must come from the search, p1 needs a quote that is in the issue, low confidence goes to a person, and only fixed template comments are posted.

## Set it up

1. Create labels bug, feature, question, needs-info, needs-triage, possible-duplicate, possible-spam, priority:p1 to p3, and one area:NAME per area.
2. Add an issues webhook with the secret header. Connect GitHub, Anthropic, Slack and Google Sheets with a Triage tab (loggedAt, repo, issue, route, labels, notes).
3. Run it on a week of old issues and compare before switching on.

### n8n

The workflow has 27 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Issue opened | webhook | yes |
| Settings | set | no |
| Read issue | code | no |
| New and unlabelled? | if | no |
| Log skipped | googleSheets | yes |
| List repository labels | httpRequest | yes |
| Collect labels | code | no |
| Search similar issues | httpRequest | yes |
| Write the question | code | no |
| Classify the issue request | httpRequest | yes |
| Classify the issue | code | no |
| Build input | code | no |
| Decide the triage | code (logic.js) | no |
| Route issue | switch | no |
| Alert security privately | slack | yes |
| Mark possible spam | httpRequest | yes |
| Mark needs triage | httpRequest | yes |
| Ask a person | slack | yes |
| Mark possible duplicate | httpRequest | yes |
| Point to the earlier issue | httpRequest | yes |
| Mark needs info | httpRequest | yes |
| Ask for details | httpRequest | yes |
| Apply triage labels | httpRequest | yes |
| Urgent? | if | no |
| Page the channel | slack | yes |
| Log row | code | no |
| Log the triage | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `MIN_CONFIDENCE`, `MIN_OVERLAP`, `SECURITY_CHANNEL`, `SHEET_ID`, `SLACK_CHANNEL`, `SPAM_LINKS`, `SPAM_MAX_CHARS`, `SURE_CONFIDENCE`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/issue-triage-labeler/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin issue-triage-labeler -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/issue-triage-labeler` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Issue opened | GitHub webhook | GitHub trigger |
| Gather context | GitHub API | Webhooks by Zapier |
| Classify | Anthropic Claude | Anthropic Claude |
| Check the answer | HTTP to serve.py | Webhooks to serve.py |
| Route | Router | Paths |
| Label and reply | GitHub | GitHub |
| Tell people | Slack | Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses or times out | The issue gets needs-triage and the channel is told |
| Search finds nothing | No duplicate is claimed |
| A label does not exist | GitHub creates it when added by someone with push access; create the labels first to keep colours and names |
| A vulnerability described without any of the words | Only the classifier can catch it. Publish a SECURITY.md with a private reporting route |

**Running it twice.** Only unlabelled issues are handled, so a redelivered event after labelling does nothing. A security report gets no label and a redelivery alerts again.

**Security and privacy.** Issue text is data to the model and cannot choose the comment text. The security channel must be private. Issue text is sent to Anthropic.

**Limits.** Duplicate search matches words, so differently worded reports are missed. English word lists. It does not assign or close.

## Measure it

- Time from opened to first label
- Share sent to a person
- Labels a maintainer changed afterwards

## Sources

- [github/issue-labeler](https://github.com/github/issue-labeler). The common regular-expression labelling approach.
- [GitHub REST API: Search](https://docs.github.com/en/rest/search/search). Issue search and its limit of 30 requests a minute.
- [GitHub Docs: Repository security advisories](https://docs.github.com/en/code-security/security-advisories/working-with-repository-security-advisories/about-repository-security-advisories). Where a real report should move.
