# Canary gate that rolls back on evidence

After each canary step, compares the new version with the running one route by route, answers promote, hold or rollback, aborts a bad Argo Rollout and asks a person when the data cannot decide.

![Flow of Canary gate that rolls back on evidence: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** progressive-delivery, argo-rollouts, prometheus, kubernetes, release

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/canary-rollback-gate/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin canary-rollback-gate` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A canary only protects users if somebody reads it correctly. Teams glance at a total error graph, where one broken route disappears among healthy ones, promote on a quiet night with a handful of requests, or roll back on a single noisy minute. When the metrics are missing, silence often passes for health.

**Who it helps:** Release engineers, Service owners, Platform teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone watches dashboards after every step | The pipeline calls the gate and gets promote, hold or rollback with the reasons |
| One broken route hides in a healthy total | Every route is tested against the same route on the stable version |
| Low traffic looks like success | Too few requests means hold, and after three holds a person decides |
| A failed rollback is noticed by customers | If the abort is refused, on-call is paged |

## How it works

**Trigger.** The deploy pipeline posts service, namespace, rollout, canaryHash, stableHash, step and finalStep after each step has soaked.

1. **Receive the step** (trigger). Checks the token and rejects unsafe values.
2. **Collect evidence** (fetch). Reads the rollout, earlier checks, request and error counts per route, p99 and firing alerts.
3. **Judge the canary** (logic). Applies the severe, breach and blocker rules in that order.
4. **Record the answer** (store). Keeps each verdict so a second breach and repeated holds can be seen.
5. **Answer the pipeline** (decision). Replies with the verdict and when to ask again.
6. **Ask the release owner** (human). For the last step, or after repeated holds. No answer in 4 hours aborts.
7. **Abort and report** (action). Sets status.abort on the Rollout, then posts and opens a ticket, or pages if the abort fails.

### Decision rules

- A rollout that is aborted, finished or running another hash is stale. Nothing is changed.
- Severe: at least 100 canary requests, 20 errors, a 5% error rate and three times the baseline. Rollback at once.
- Total breach: 500 requests on each side, at least 0.5 points worse and z of 2.58 or more.
- Route breach: 100 requests on each side, 10 errors, at least 2 points worse and z of 3.29 or more, stricter because many routes are tested.
- Latency breach: p99 at least 1.3 times the baseline and 100 ms slower.
- The first breach holds. A second in a row rolls back.
- Missing metrics, little traffic, a failing baseline or a firing alert hold. After three holds a person decides.
- The last step needs a person even when every check passes.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `request` | object | Pipeline webhook | yes | Names are limited to lowercase letters, digits and dashes because they go into queries |
| `rollout` | {currentHash, stableHash, aborted} or null | Kubernetes API | no | Guards against acting on a replaced rollout |
| `routes` | array of {route, canary, baseline} | Prometheus | yes | Requests and 5xx errors over 10 minutes |
| `latency` | {canaryMs, baselineMs} | Prometheus | no | p99 |
| `alerts` | array of names | Alertmanager | no | Active and not silenced |
| `history` | array of {verdict, breach} | Postgres | no | Earlier answers for this step |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `verdict` | promote, hold, ask, rollback or stale | Pipeline and Argo Rollouts | The pipeline sees ask as hold while a person decides |
| `reasons and stats` | object | Pipeline, Slack and Jira |  |

### Example

One broken route hides in a healthy total, for the second time, so the canary goes back.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-05T08:00:00.000Z",
  "request": {
    "service": "checkout",
    "namespace": "shop",
    "rollout": "checkout",
    "canaryHash": "7d9f8b6c5d",
    "stableHash": "5b6c7d8e9f",
    "step": 1,
    "finalStep": false
  },
  "rollout": {
    "currentHash": "7d9f8b6c5d",
    "stableHash": "5b6c7d8e9f",
    "aborted": false
  },
  "metricsError": null,
  "routes": [
    {
      "route": "/cart",
      "canary": {
        "requests": 20000,
        "errors": 40
      },
      "baseline": {
        "requests": 180000,
        "errors": 360
      }
    },
    {
      "route": "/pay",
      "canary": {
        "requests": 600,
        "errors": 30
      },
      "baseline": {
        "requests": 5400,
        "errors": 27
      }
    }
  ],
  "latency": {
    "canaryMs": 410,
    "baselineMs": 400
  },
  "alerts": [],
  "history": [
    {
      "verdict": "hold",
      "breach": true
    }
  ],
  "settings": {
    "minRequests": 500,
    "severeMinRequests": 100,
    "severeMinErrors": 20,
    "severeErrorPct": 5,
    "maxErrorGapPct": 0.5,
    "maxLatencyRatio": 1.3,
    "minLatencyGapMs": 100,
    "maxHolds": 3,
    "retryAfterSeconds": 600
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "verdict": "rollback",
  "reasons": [
    "Route /pay fails 5% against 0.5% (z 10.78).",
    "Second breach in a row."
  ],
  "breach": true,
  "waiting": false,
  "releaseId": "shop/checkout/7d9f8b6c5d/1",
  "stats": {
    "canaryRequests": 20600,
    "canaryErrorPct": 0.34,
    "baselineRequests": 185400,
    "baselineErrorPct": 0.21,
    "z": 3.79
  },
  "retryAfterSeconds": 0,
  "message": "Canary checkout step 1: ROLLBACK. Route /pay fails 5% against 0.5% (z 10.78). Second breach in a row. Canary 0.34% errors of 20600 requests, baseline 0.21% of 185400."
}
```

</details>

## Set it up

1. Create the table: CREATE TABLE canary_checks (id bigserial PRIMARY KEY, release_id text, verdict text, breach boolean, reasons text, at timestamptz DEFAULT now());
2. Export http_requests_total with code and route labels and a request duration histogram, both labelled rollouts_pod_template_hash.
3. Add a Rollout pause after each weight and have the pipeline call the gate, then promote only on the promote answer.
4. Give the gate a Kubernetes token limited to the rollouts it guards, and set the addresses in Settings.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Canary check requested | webhook | yes |
| Settings | set | no |
| Check request | code | no |
| Valid request? | if | no |
| Reject request | respondToWebhook | no |
| Read rollout | httpRequest | yes |
| Read earlier checks | postgres | yes |
| Query request counts | httpRequest | yes |
| Query error counts | httpRequest | yes |
| Query p99 latency | httpRequest | yes |
| Fetch firing alerts | httpRequest | yes |
| Wait for evidence | merge | no |
| Build input | code | no |
| Judge canary | code (logic.js) | no |
| Record check | postgres | yes |
| Route verdict | switch | no |
| Answer promote | respondToWebhook | no |
| Breach seen? | if | no |
| Warn release channel | slack | yes |
| Answer hold | respondToWebhook | no |
| Answer stale | respondToWebhook | no |
| Answer pending | respondToWebhook | no |
| Ask release owner | slack | yes |
| Approved? | if | no |
| Record approval | postgres | yes |
| Record decline | postgres | yes |
| Answer rollback | respondToWebhook | no |
| Abort rollout | httpRequest | yes |
| Abort worked? | if | no |
| Report rollback | slack | yes |
| Open follow-up ticket | jira | yes |
| Page: abort failed | httpRequest | yes |

</details>

### Python and Rust

Set `ALERTMANAGER_TOKEN`, `DATABASE_URL`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `KUBERNETES_TOKEN`, `PAGERDUTY_ROUTING_KEY`, `PROMETHEUS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ALERTMANAGER_URL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `KUBERNETES_URL`, `MAX_ERROR_GAP_PCT`, `MAX_HOLDS`, `MAX_LATENCY_RATIO`, `MIN_LATENCY_GAP_MS`, `MIN_REQUESTS`, `PROMETHEUS_URL`, `RETRY_AFTER_SECONDS`, `SEVERE_ERROR_PCT`, `SEVERE_MIN_ERRORS`, `SEVERE_MIN_REQUESTS`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/canary-rollback-gate/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin canary-rollback-gate -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/canary-rollback-gate` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the step | Webhooks | Webhooks by Zapier |
| Collect evidence | HTTP and Postgres | Webhooks and Postgres |
| Judge the canary | HTTP to serve.py | Webhooks to serve.py |
| Record the answer | Postgres | Postgres |
| Answer the pipeline | Webhook response | Webhooks by Zapier |
| Ask the release owner | Slack | Slack |
| Abort and report | HTTP, Slack, Jira, PagerDuty | Webhooks, Slack, Jira, PagerDuty |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Prometheus or Alertmanager is unreachable | The answer is hold, never promote. After three holds a person is asked |
| The abort request is refused | On-call is paged with the verdict. The pipeline has already been told to roll back |
| The same step is checked twice at once | Both may record a row and a warning can be sent twice. Call the gate from one pipeline job |
| Nobody answers the question | After 4 hours it counts as no and the rollout is aborted |
| Request totals are very different between versions | Rates and z scores account for size. A canary with under 1% of traffic will mostly hold |

**Running it twice.** Each answer is a new row. A pending question is not asked again, and a check for an aborted or replaced rollout changes nothing.

**Security and privacy.** The webhook needs a token. Request values are matched against strict patterns before they reach a URL or query. The Kubernetes account needs only get on rollouts and patch on rollouts/status in the namespaces it guards.

**Limits.** Compares error counts and p99 latency. It does not see wrong answers with status 200, slow leaks that appear after the step, or business metrics. Rollbacks do not undo database migrations.

## Measure it

- Bad releases stopped before full traffic
- Rollbacks later judged unnecessary
- Time from step to verdict
- Share of steps that needed a person

## Sources

- [Argo Rollouts: analysis and progressive delivery](https://argo-rollouts.readthedocs.io/en/stable/features/analysis/). How analysis gates canaries today, including inconclusive runs and pod template hashes.
- [Argo Rollouts abort command source](https://raw.githubusercontent.com/argoproj/argo-rollouts/master/pkg/kubectl-argo-rollouts/cmd/abort/abort.go). The merge patch on the status subresource.
- [Prometheus HTTP API](https://prometheus.io/docs/prometheus/latest/querying/api/). Instant query responses.
- [PagerDuty: send an alert event](https://docs.pagerduty.com/developer/send-alert-event). Page when the abort fails.
