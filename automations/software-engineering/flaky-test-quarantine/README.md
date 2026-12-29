# Flaky test quarantine with a way back

Finds tests that both pass and fail on the same commit, keeps real breakage out, quarantines the flaky ones after a yes, releases them when stable and chases the ones left to rot.

![Flow of Flaky test quarantine with a way back: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** testing, ci, flaky-tests, postgres, github

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/flaky-test-quarantine/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin flaky-test-quarantine` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A flaky test fails a good build. People press rerun until it passes, and soon nobody believes any red result. Skipping the test by hand works once, then the skip stays for a year. Retrying everything hides the flake and also hides the race condition behind it.

**Who it helps:** Engineering teams with a shared CI pipeline, Developer productivity teams, QA leads.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody reruns the job and says it is flaky | The same-commit pass and fail is counted from history |
| A real bug is skipped as flaky | A test failing every time on main is reported as broken and never quarantined |
| Skipped tests are forgotten | Each has an issue, a release rule and a reminder after two weeks |

## How it works

**Trigger.** Weekdays at 06:00 over the last 14 days of results.

1. **Weekday schedule** (trigger). Runs before the working day.
2. **Read results** (fetch). Failing and quarantined tests with how much of each run failed.
3. **Read owners** (fetch). CODEOWNERS names who is told.
4. **Classify** (logic). Infrastructure runs out, then broken, flaky or watch.
5. **Report broken** (action). Real failures go to the channel at once.
6. **Approve quarantine** (human). A person sees owners and counts and says yes or no.
7. **Quarantine and track** (action). Opens an issue and writes the table CI reads.
8. **Release or chase** (decision). Stable tests come back and old ones get a reminder.
9. **Digest** (store). Counts are posted and every decision is in the table.

### Decision rules

- A run of at least 20 tests with over 30% failing is treated as infrastructure and ignored.
- Results 14 or more days old do not count.
- Broken: the last 5 runs on main all failed. It is never quarantined.
- Flaky: passed and failed on the same commit for at least 2 commits. One such commit is only watched.
- A rejected test is not asked about again for 7 days. At most 10 tests are quarantined, flakiest first.
- Released after 30 passing runs in a row since quarantine. After 14 days without that, the issue is reminded, at most weekly.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `runs` | array of {testId, file, sha, runId, branch, passed, message, at, runFailed, runTotal} | Postgres table written by CI | yes |  |
| `quarantine` | array of {testId, status, since, issueNumber, remindedAt, decidedAt} | Postgres | no |  |
| `codeowners` | text or null | GitHub | no |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `candidates` | array | Approval, GitHub issue and quarantine table |  |
| `releases` | array | Quarantine table and issue |  |
| `broken` | array | Slack |  |
| `overdue` | array | Issue comment |  |
| `digest` | text | Slack |  |

### Example

One flaky, one broken, one released and one overdue.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-08T06:00:00.000Z",
  "repo": "example-org/shop",
  "runs": [
    {
      "testId": "login remembers user",
      "file": "tests/auth/login.test.ts",
      "sha": "g0",
      "runId": "g0-2025-12-27T08:00:00Z",
      "branch": "main",
      "passed": true,
      "message": null,
      "at": "2025-12-27T08:00:00Z",
      "runFailed": 1,
      "runTotal": 200
    },
    {
      "testId": "login remembers user",
      "file": "tests/auth/login.test.ts",
      "sha": "g1",
      "runId": "g1-2025-12-27T09:00:00Z",
      "branch": "main",
      "passed": true,
      "message": null,
      "at": "2025-12-27T09:00:00Z",
      "runFailed": 1,
      "runTotal": 200
    },
    {
      "testId": "login remembers user",
      "file": "tests/auth/login.test.ts",
      "sha": "g2",
      "runId": "g2-2025-12-27T10:00:00Z",
      "branch": "main",
      "passed": true,
      "message": null,
      "at": "2025-12-27T10:00:00Z",
      "runFailed": 1,
      "runTotal": 200
    },
    {
      "testId": "login remembers user",
      "file": "tests/auth/login.test.ts",
      "sha": "g3",
      "runId": "g3-2025-12-27T11:00:00Z",
      "branch": "main",
      "passed": true,
      "message": null,
      "at": "2025-12-27T11:00:00Z",
      "runFailed": 1,
      "runTotal": 200
    },
    {
      "testId": "login remembers user",
      "file": "tests/auth/login.test.ts",
      "sha": "g4",
      "runId": "g4-2025-12-27T12:00:00Z",
      "branch": "main",
      "passed": true,
      "message": null,
      "at": "2025-12-27T12:00:00Z",
      "runFailed": 1,
      "runTotal": 200
    },
    {
      "testId": "login remembers user",
      "file": "tests/auth/login.test.ts",
      "sha": "g5",
      "runId": "g5-2025-12-27T13:00:00Z",
      "branch": "main",
... 436 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "candidates": [
    {
      "testId": "checkout retries payment",
      "file": "tests/checkout/pay.test.ts",
      "owners": [
        "@example-org/payments"
      ],
      "flakyShas": 2,
      "failPct": 50,
      "message": "Timeout after 5000 ms",
      "title": "Flaky test: checkout retries payment",
      "body": "`checkout retries payment` passed and failed on the same commit 2 times in 14 days and failed 50% of runs.\nFile: tests/checkout/pay.test.ts\nOwners: @example-org/payments\nLast failure: Timeout after 5000 ms\n\nIt is quarantined. It returns after 30 passing runs in a row. Please fix or delete it within 14 days."
    }
  ],
  "releases": [
    {
      "testId": "login remembers user",
      "issueNumber": 41,
      "passes": 30
    }
  ],
  "overdue": [
    {
      "testId": "search ranks exact match",
      "issueNumber": 39,
      "days": 19,
      "comment": "Still quarantined after 19 days, 0 passing runs in a row. It protects nothing while it is off. Fix it or delete it."
    }
  ],
  "broken": [
    {
      "testId": "invoice totals round",
      "owners": [
        "@example-org/billing"
      ],
      "message": "expected 10.01 to equal 10.00"
    }
  ],
  "watch": [],
  "overCap": [],
  "infraRuns": [],
  "approvalText": "Quarantine 1 flaky test(s) in example-org/shop? They will stop blocking merges.\n- checkout retries payment (@example-org/payments): 2 flaky commits, 50% failures",
  "brokenText": ":red_circle: Broken on main in example-org/shop, not quarantined:\n- invoice totals round (@example-org/billing): expected 10.01 to equal 10.00",
  "digest": "Flaky tests in example-org/shop: 1 proposed, 1 released, 1 overdue, 1 broken, 0 on watch, 1 stay quarantined, 0 over the limit of 10, 0 infrastructure run(s) ignored."
}
```

</details>

## Set it up

1. Create test_results(test_id text, file text, sha text, run_id text, attempt int, branch text, passed boolean, message text, ran_at timestamptz) and quarantine(test_id text primary key, file text, status text, since timestamptz, issue_number int, reminded_at timestamptz, decided_at timestamptz).
2. Have CI insert one row per test per run, and run tests listed as active in quarantine without failing the build.
3. Connect Postgres, GitHub and Slack, and set the repository and channel in Settings.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Read test results | postgres | yes |
| Collect runs | code | no |
| Read quarantine | postgres | yes |
| Collect quarantine | code | no |
| Fetch CODEOWNERS | httpRequest | yes |
| Build input | code | no |
| Classify tests | code (logic.js) | no |
| Anything broken? | if | no |
| Report broken tests | slack | yes |
| New flaky tests? | if | no |
| Ask before quarantine | slack | yes |
| Quarantine approved? | if | no |
| One per flaky test | code | no |
| Open tracking issue | httpRequest | yes |
| Link issues | code | no |
| Add to quarantine | postgres | yes |
| Rejected tests | code | no |
| Remember the no | postgres | yes |
| One per release | code | no |
| Has an issue to close? | if | no |
| Close fixed issue | httpRequest | yes |
| Released tests | code | no |
| Release from quarantine | postgres | yes |
| One per overdue | code | no |
| Has an issue to nudge? | if | no |
| Remind on the issue | httpRequest | yes |
| Reminded tests | code | no |
| Note the reminder | postgres | yes |
| Post the digest | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GITHUB_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ASK_AGAIN_DAYS`, `BROKEN_STREAK`, `INFRA_MIN_TESTS`, `INFRA_SHARE`, `MAIN_BRANCH`, `MAX_DAYS`, `MAX_QUARANTINED`, `MIN_FLAKY_SHAS`, `RELEASE_PASSES`, `REMIND_DAYS`, `REPO`, `SLACK_CHANNEL`, `WINDOW_DAYS`.

```bash
python3 automations/software-engineering/flaky-test-quarantine/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin flaky-test-quarantine -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/flaky-test-quarantine` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekday schedule | Scheduler | Schedule by Zapier |
| Read results | PostgreSQL | PostgreSQL |
| Read owners | GitHub | Webhooks by Zapier |
| Classify | HTTP to serve.py | Webhooks to serve.py |
| Report broken | Slack | Slack |
| Approve quarantine | Slack | Slack |
| Quarantine and track | GitHub and PostgreSQL | GitHub and PostgreSQL |
| Release or chase | Router | Paths |
| Digest | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| CI did not record results | Nothing is classified from missing data; the digest shows zero proposals |
| Quarantined tests are not executed at all | CI must still run them as non-blocking, or they can never be released |
| Nobody answers the approval | No answer counts as no and the question returns after 7 days |
| The issue cannot be created | The run fails before the test is added. The next run asks again |

**Running it twice.** Quarantined tests are skipped by the classifier and the table has one row per test, so a second run proposes nothing twice.

**Security and privacy.** Failure messages go into Slack and issues. Strip tokens and personal data in CI before writing them. The database user needs select on test_results and write on quarantine only.

**Limits.** Same-commit evidence needs reruns or repeated runs of a commit. A test that is flaky across commits but never rerun is missed. It does not find the cause.

## Measure it

- Builds failed only by flaky tests
- Tests in quarantine and their age
- Time from first flake to fix

## Sources

- [Google Testing Blog: Flaky Tests at Google and How We Mitigate Them](https://testing.googleblog.com/2016/05/flaky-tests-at-google-and-how-we.html). Definition of a flaky result as pass and fail on the same code, and quarantine practice.
- [Martin Fowler: Eradicating Non-Determinism in Tests](https://martinfowler.com/articles/nonDeterminism.html). Why quarantine needs a limit on count and time.
- [GitHub REST API: Issues and labels](https://docs.github.com/en/rest/issues/labels). Labelled tracking issues.
