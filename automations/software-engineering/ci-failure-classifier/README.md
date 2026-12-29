# CI failure classifier

Reads each failed GitLab pipeline, says whether every job failed because of the code, the runner, memory or a dependency, retries only what a retry can fix, and tells the right people.

![Flow of CI failure classifier: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** ci, gitlab, flaky-tests, claude, devops

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/ci-failure-classifier/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin ci-failure-classifier` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A red pipeline could mean a broken test, a runner that died, a full disk or a registry that hiccuped. Developers open the log, scroll to the end, and often just press retry. Retrying a real bug wastes a runner and teaches the team to ignore red builds. Not retrying a runner fault blocks a merge for no reason.

**Who it helps:** Developers, CI platform engineers, Release managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every failure is read by hand | Known causes are recognised from GitLab's failure reason and the log, with the line as evidence |
| People retry blindly | Only infrastructure faults and proven flaky jobs are retried, a limited number of times |
| Ten developers debug the same broken main branch | A failure already on the default branch is labelled as inherited |

## How it works

**Trigger.** GitLab pipeline events. Failed pipelines are classified and successful ones are used to learn which retries worked.

1. **Receive the pipeline** (trigger). Separates failed, successful and other events.
2. **Collect jobs and logs** (fetch). Lists jobs with earlier attempts and reads the log of each failed one.
3. **Recognise signatures** (logic). Looks for known error lines in the last 200 lines.
4. **Read unrecognised logs** (ai). Claude classifies logs that no rule matches and quotes a line.
5. **Decide** (decision). Retry, leave to the author, raise with the platform team or mark as inherited.
6. **Act** (action). Retries jobs, comments on the merge request and posts alerts.
7. **Remember** (store). Records each failure, and records a recovery when a retried job passes.

### Decision rules

- GitLab failure reasons for runner, scheduler and stuck jobs are infrastructure.
- Otherwise the log decides, in this order: code, memory, infrastructure, dependency. A timeout with no signature is a timeout.
- The same job and error on the default branch in the last 24 hours is inherited: no retry.
- The same infrastructure error in 3 pipelines within 30 minutes is an incident: no retries, one alert.
- An infrastructure failure is retried until the job has been retried twice, then raised with the platform team.
- A code failure on a job that recovered on retry 2 times in 14 days is retried once.
- Memory and timeout failures go to the platform team. Code, dependency and unknown failures go to the author, or to the team if there is no merge request.
- A job already recorded is not handled again.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `jobs` | array of {id, name, reason, attempts, logRead, hits, tail} | GitLab jobs and job logs | yes | hits holds the first log line matching each kind of signature |
| `history` | array of {at, kind, pipelineId, jobId, job, ref, signature} | Failures tab | yes |  |
| `answer` | {jobs} or {error} or null | Claude | no |  |
| `project and pipeline` | objects | Webhook | yes |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `results` | array | Routing | Class, evidence and action for each job |
| `retries` | array | GitLab |  |
| `comment` | text | Merge request note |  |
| `platformAlert and teamAlert` | text | Slack |  |

### Example

recorded run: a code error, a runner fault retried, a model guess held back.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T10:00:00.000Z",
  "project": {
    "id": 7,
    "path": "acme/shop",
    "defaultBranch": "main"
  },
  "pipeline": {
    "id": 500,
    "ref": "feature/cart",
    "url": "https://gitlab.example.com/acme/shop/-/pipelines/500",
    "mr": 31
  },
  "settings": {
    "maxRetries": 2,
    "stormPipelines": 3,
    "stormMinutes": 30,
    "brokenHours": 24,
    "flakyRecoveries": 2,
    "flakyDays": 14
  },
  "jobs": [
    {
      "id": 9001,
      "name": "unit",
      "stage": "test",
      "reason": "script_failure",
      "attempts": 0,
      "logRead": true,
      "hits": {
        "code": "AssertionError: expected 3 to equal 4",
        "resource": null,
        "infra": null,
        "dependency": null
      },
      "tail": ""
    },
    {
      "id": 9002,
      "name": "build",
      "stage": "build",
      "reason": "runner_system_failure",
      "attempts": 0,
      "logRead": true,
      "hits": {
        "code": null,
        "resource": null,
        "infra": null,
        "dependency": null
      },
      "tail": "Preparing environment\nERROR: Job failed (system failure)"
    },
    {
      "id": 9003,
      "name": "e2e",
      "stage": "test",
      "reason": "script_failure",
      "attempts": 1,
      "logRead": true,
      "hits": {
        "code": null,
        "resource": null,
        "infra": null,
        "dependency": null
      },
      "tail": "$ ./e2e.sh\nbrowser closed before the page loaded\nERROR: Job failed: exit code 1"
    }
  ],
  "history": [],
  "answer": {
... 9 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "projectId": 7,
  "mr": 31,
  "results": [
    {
      "id": 9001,
      "name": "unit",
      "class": "code",
      "by": "rules",
      "evidence": "AssertionError: expected 3 to equal 4",
      "signature": "code:AssertionError: expected # to equal #",
      "action": "author",
      "why": "the change needs fixing"
    },
    {
      "id": 9002,
      "name": "build",
      "class": "infra",
      "by": "rules",
      "evidence": "runner_system_failure",
      "signature": "infra:runner_system_failure",
      "action": "retry",
      "why": "infrastructure failure"
    },
    {
      "id": 9003,
      "name": "e2e",
      "class": "infra",
      "by": "model",
      "evidence": "browser closed before the page loaded",
      "signature": "infra:browser closed before the page loaded",
      "action": "platform",
      "why": "only the model says infrastructure, so it is not retried"
    }
  ],
  "retries": [
    {
      "id": 9002,
      "name": "build"
    }
  ],
  "comment": "Pipeline 500 failed.\n- unit: code (the change needs fixing). Evidence: AssertionError: expected 3 to equal 4",
  "platformAlert": "CI problem in acme/shop, pipeline 500:\n- e2e: infra (only the model says infrastructure, so it is not retried). Evidence: browser closed before the page loaded\nhttps://gitlab.example.com/acme/shop/-/pipelines/500",
  "teamAlert": "",
  "rows": [
    {
      "at": "2026-12-29T10:00:00.000Z",
      "kind": "failure",
      "project": "acme/shop",
      "pipelineId": 500,
... 33 more lines in cases.json
```

</details>

## The AI step

Claude reads the end of logs that no rule matches and names a cause with a quoted line.

**Guardrail:** The quote must be in that log and the class must be one of the allowed values. A model answer never causes a retry. A refusal or failure leaves the job unknown, for a person.

## Set it up

1. Add a project webhook for pipeline events with a secret token, and set the same value in the n8n header credential as X-Gitlab-Token.
2. Create a Google Sheet with tabs Failures (at, kind, project, pipelineId, jobId, job, ref, class, signature, action) and Ignored (at, status, pipelineId).
3. Add GitLab, Anthropic, Slack and Google Sheets credentials, and set your GitLab URL in Settings.
4. Let it record for a week, then compare its classes with what people found.

### n8n

The workflow has 30 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Pipeline webhook | webhook | yes |
| Settings | set | no |
| Read the event | code | no |
| What finished? | switch | no |
| Note the time | code | no |
| Log ignored event | googleSheets | yes |
| Read retry history | googleSheets | yes |
| Find recoveries | code | no |
| Record recovery | googleSheets | yes |
| Read failure history | googleSheets | yes |
| Keep history | code | no |
| List pipeline jobs | httpRequest | yes |
| One item per failed job | code | no |
| Fetch job log | httpRequest | yes |
| Match known signatures | code | no |
| Any unrecognised log? | if | no |
| Read unrecognised logs request | httpRequest | yes |
| Read unrecognised logs | code | no |
| Gather evidence | code | no |
| Classify and decide | code (logic.js) | no |
| One item per retry | splitOut | no |
| Retry job | httpRequest | yes |
| Tell the author? | if | no |
| Comment on the merge request | httpRequest | yes |
| Tell the platform team? | if | no |
| Alert platform team | slack | yes |
| Tell the whole team? | if | no |
| Alert the team | slack | yes |
| One item per failure | splitOut | no |
| Record failures | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GITLAB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `PRIVATE-TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BROKEN_HOURS`, `FLAKY_DAYS`, `FLAKY_RECOVERIES`, `GITLAB_URL`, `MAX_RETRIES`, `PLATFORM_CHANNEL`, `SHEET_ID`, `STORM_MINUTES`, `STORM_PIPELINES`, `TEAM_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/ci-failure-classifier/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin ci-failure-classifier -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/ci-failure-classifier` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the pipeline | Webhook | GitLab trigger |
| Collect jobs and logs | GitLab | GitLab |
| Recognise signatures | HTTP to serve.py | Webhooks to serve.py |
| Read unrecognised logs | Anthropic Claude | Anthropic |
| Decide | HTTP to serve.py | Webhooks to serve.py |
| Act | GitLab and Slack | GitLab and Slack |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A log cannot be read | The job is unknown and goes to a person |
| A test prints a network error on purpose | Code signatures are checked first, so an assertion in the same log wins |
| Two webhooks for one pipeline arrive together | Both may act before either writes. GitLab refuses a second retry of the same job. The run goes on; a refusal for another reason, such as token rights, looks the same, so check the execution if a job was not retried |
| The signature list misses your tools | Add lines to the list. Until then those logs go to Claude, which cannot retry |

**Running it twice.** Jobs already in the Failures tab are skipped. A retried job has a new id, so its next failure is judged again.

**Security and privacy.** Log tails of unrecognised failures are sent to the Claude API. Mask secrets in CI variables, because a log can contain them. The GitLab token needs the api scope to retry jobs; use a project token.

**Limits.** Signatures are English substrings and will miss some causes. Only the first 100 jobs of a pipeline are read. If your GitLab serves job logs by redirect, the Python and Rust versions do not follow it with a token and the job stays unknown.

## Measure it

- Retries that ended green
- Failures left unknown
- Minutes from failure to the right person

## Sources

- [GitLab jobs API](https://docs.gitlab.com/api/jobs/). Pipeline jobs, job trace, retry and failure_reason.
- [GitLab webhook events](https://docs.gitlab.com/user/project/integrations/webhook_events/). Pipeline event fields.
- [Understanding and Detecting Flaky Builds in GitHub Actions](https://arxiv.org/abs/2602.02307). Rerun data showing tests, network and dependency resolution as the most common causes of flaky builds.
