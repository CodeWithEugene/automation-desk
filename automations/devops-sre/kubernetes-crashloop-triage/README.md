# Kubernetes crash loop triage with approved rollback

Takes a crash loop alert, gathers pod state, the crashed run's log, events and rollout history, names a likely cause, tells the owning team, and offers a rollback when a fresh release is to blame.

![Flow of Kubernetes crash loop triage with approved rollback: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** kubernetes, sre, incident-response, alertmanager

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/kubernetes-crashloop-triage/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin kubernetes-crashloop-triage` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A crash loop alert says that a pod keeps restarting and nothing about why. Someone has to run describe, logs --previous, get events and rollout history, then decide whether to roll back, often at night and often again for every replica. Rolling back is wrong when the database is down, when GitOps will undo it, or when the pod was already failing before the release.

**Who it helps:** On-call engineers, Platform teams, Developers who own services.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The same four commands are typed for every alert | The evidence is gathered before anyone opens a laptop |
| One broken release pages once per replica | One incident per workload and silence while the diagnosis stays the same |
| Rolling back is a guess | It is offered only when the failing pod is on a release made in the last two hours |
| Logs with passwords are pasted into chat | Lines that look like credentials are blanked before they leave the cluster |

## How it works

**Trigger.** Alertmanager sends KubePodCrashLooping alerts, grouped by namespace and pod.

1. **Alertmanager webhook** (trigger). Accepts only crash loop alerts with safe names.
2. **Collect evidence** (fetch). Reads the pod, the previous log, events, the Deployment and its ReplicaSets.
3. **Explain the log** (ai). Claude names a cause and quotes the line that shows it.
4. **Diagnose** (logic). Fixed rules on exit codes, reasons and events; the log reading only refines an application error.
5. **Tell the team** (action). Posts to the team's channel and records the incident.
6. **Page when down** (action). Opens a PagerDuty incident if no replica is available.
7. **Ask to roll back** (human). Shows the evidence and the target revision.
8. **Roll back and check** (action). Patches the Deployment, waits three minutes and reports whether it worked.

### Decision rules

- A missing pod, a container ready for 10 minutes or fewer than 3 restarts is only logged.
- Causes are checked in order: missing Secret or ConfigMap, out of memory, bad command (exit 126 or 127), liveness probe (exit 137 or 143), other SIGKILL, clean exit, then the log reading.
- A log reading counts only if its quote of at least 10 characters is in the log.
- A rollback is offered when the pod belongs to the current revision, that revision is at most 120 minutes old and an earlier one exists.
- No rollback for a dependency fault, a paused Deployment, a GitOps-managed one or a protected namespace.
- The same diagnosis for a workload is not repeated for 6 hours, unless the last replica has since gone.
- No available replica pages the on-call engineer.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `alert` | {namespace, pod, container} | Alertmanager | yes |  |
| `pod` | {replicaSet, containers} | Kubernetes API | no | Missing when the pod is already gone |
| `events and log` | arrays | Kubernetes API | no | The log is from the previous, crashed run |
| `deployment and revisions` | objects | Kubernetes API | no | Missing for StatefulSets and bare pods |
| `reading` | {cause, summary, quote} | Claude | no |  |
| `incident` | {verdict, outage, postedAt} | Postgres | no |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action` | quiet, repeat or report | Workflow | Whether anyone is told |
| `verdict` | string | Slack and Postgres | The likely cause, such as oom or missing-config |
| `rollback` | object | Approver | Which revision to return to, or nothing |

### Example

recorded run: bad release, nothing available, rollback offered.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-28T10:00:00.000Z",
  "alert": {
    "namespace": "shop",
    "pod": "checkout-7d9f-x2k4p",
    "container": "api"
  },
  "pod": {
    "replicaSet": "checkout-7d9f",
    "containers": [
      {
        "name": "api",
        "restarts": 6,
        "ready": false,
        "waiting": "CrashLoopBackOff",
        "reason": "Error",
        "exitCode": 1,
        "finishedAt": "2026-12-28T09:58:00Z",
        "memoryLimit": "512Mi"
      }
    ]
  },
  "events": [
    {
      "reason": "Pulled",
      "message": "Container image already present on machine"
    },
    {
      "reason": "BackOff",
      "message": "Back-off restarting failed container api"
    }
  ],
  "deployment": {
    "name": "checkout",
    "replicas": 3,
    "available": 0,
    "paused": false,
    "revision": 12,
    "gitops": false,
    "team": "payments"
  },
  "revisions": [
    {
      "name": "checkout-5c1a",
      "revision": 11,
      "createdAt": "2026-12-20T08:00:00Z",
      "image": "registry.example.com/checkout:1.7.3",
      "template": {
        "metadata": {
          "labels": {
            "app": "checkout"
          }
        },
        "spec": {
          "containers": [
            {
              "name": "api",
              "image": "registry.example.com/checkout:1.7.3",
              "resources": {
                "limits": {
                  "memory": "512Mi"
                }
              }
            }
          ]
        }
      }
    },
    {
      "name": "checkout-7d9f",
... 51 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "action": "report",
  "verdict": "config",
  "workload": "shop/checkout",
  "namespace": "shop",
  "pod": "checkout-7d9f-x2k4p",
  "channel": "#payments-oncall",
  "outage": true,
  "rollback": {
    "name": "checkout",
    "from": 12,
    "to": 11,
    "fromImage": "registry.example.com/checkout:1.8.0",
    "toImage": "registry.example.com/checkout:1.7.3",
    "template": {
      "metadata": {
        "labels": {
          "app": "checkout"
        }
      },
      "spec": {
        "containers": [
          {
            "name": "api",
            "image": "registry.example.com/checkout:1.7.3",
            "resources": {
              "limits": {
                "memory": "512Mi"
              }
            }
          }
        ]
      }
    }
  },
  "message": "Crash loop in shop/checkout: no replica is available\nContainer api: 6 restarts, exit code 1 (Error)\nDiagnosis: config. It rejects its configuration.\nIt started after revision 12 (registry.example.com/checkout:1.8.0) was rolled out 40 minutes ago.\nLog reading: It stops because the PAYMENT_REGION setting is missing.\n> env PAYMENT_REGION is required\nLast event: BackOff: Back-off restarting failed container api",
  "approvalText": "Crash loop in shop/checkout: no replica is available\nContainer api: 6 restarts, exit code 1 (Error)\nDiagnosis: config. It rejects its configuration.\nIt started after revision 12 (registry.example.com/checkout:1.8.0) was rolled out 40 minutes ago.\nLog reading: It stops because the PAYMENT_REGION setting is missing.\n> env PAYMENT_REGION is required\nLast event: BackOff: Back-off restarting failed container api\n\nRoll checkout back from revision 12 to 11 (registry.example.com/checkout:1.7.3)?"
}
```

</details>

## The AI step

Reads at most 60 redacted log lines and names a cause with a quote.

**Guardrail:** The quote must appear in the log, only dependency, config and permission are accepted, and the reading never creates a rollback.

## Set it up

1. Create the tables: crash_incidents(workload text primary key, namespace text, pod text, verdict text, outage boolean, status text, posted_at timestamptz, seen int) and crash_log(id serial primary key, workload text, outcome text, at timestamptz).
2. Create a ServiceAccount with the permissions under Security and use its token as an Authorization header credential.
3. Set the API server address, Slack channels and PagerDuty service in Settings. For Python with a private certificate authority, set SSL_CERT_FILE.
4. Add the webhook to Alertmanager with send_resolved on, group_by namespace and pod, and a bearer token.

### n8n

The workflow has 40 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Alertmanager webhook | webhook | yes |
| Settings | set | no |
| Read alert | code | no |
| Kind of alert | switch | no |
| Log ignored alert | postgres | yes |
| Close incident | postgres | yes |
| Was one open? | if | no |
| Say it recovered | slack | yes |
| Read pod | httpRequest | yes |
| Find owner | code | no |
| Read previous log | httpRequest | yes |
| Read events | httpRequest | yes |
| Read deployment | httpRequest | yes |
| Read revisions | httpRequest | yes |
| Read open incident | postgres | yes |
| Hide secrets in log | code | no |
| Any log? | if | no |
| Explain the log request | httpRequest | yes |
| Explain the log | code | no |
| Build input | code | no |
| Diagnose | code (logic.js) | no |
| What now? | switch | no |
| Note quiet alert | postgres | yes |
| Count repeat | postgres | yes |
| Tell the owning team | slack | yes |
| Save incident | postgres | yes |
| Nothing available? | if | no |
| Page on-call | pagerDuty | yes |
| Page failed? | if | no |
| Say the page failed | slack | yes |
| Offer rollback? | if | no |
| Ask to roll back | slack | yes |
| Approved? | if | no |
| Note refusal | postgres | yes |
| Roll back | httpRequest | yes |
| Wait for rollout | wait | no |
| Read deployment again | httpRequest | yes |
| Check rollout | code | no |
| Report outcome | slack | yes |
| Note rollback | postgres | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `DATABASE_URL`, `K8S_TOKEN`, `PAGERDUTY_AUTHORIZATION`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `K8S_API_SERVER`, `MIN_RESTARTS`, `PAGERDUTY_FROM`, `PAGERDUTY_SERVICE`, `PROTECTED_NAMESPACES`, `REPEAT_HOURS`, `ROLLOUT_WINDOW_MIN`, `SLACK_CHANNEL`, `TEAM_CHANNELS`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/devops-sre/kubernetes-crashloop-triage/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin kubernetes-crashloop-triage -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/kubernetes-crashloop-triage` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Alertmanager webhook | Webhooks | Webhooks by Zapier |
| Collect evidence | HTTP | Webhooks by Zapier |
| Explain the log | Anthropic Claude | Anthropic |
| Diagnose | HTTP to serve.py | Webhooks to serve.py |
| Tell the team | Slack, Postgres | Slack, PostgreSQL |
| Page when down | PagerDuty | PagerDuty |
| Ask to roll back | Slack | Slack |
| Roll back and check | HTTP | Webhooks by Zapier |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The pod was replaced before it could be read | The alert is logged as gone and the next one is handled |
| The Deployment changed while the approval waited | The patch tests the revision number first and is refused |
| Claude fails or invents a quote | The message says so and the rule-based cause stands |
| The rollback does not restore the replicas | The team is told to take over by hand |

**Running it twice.** One incident row per workload. Repeats only raise a counter, and a resolved alert closes the row. A rollback cannot apply twice because the revision number moves.

**Security and privacy.** The service account needs get and list on pods, pods/log, events, deployments and replicasets, and patch on deployments only where rollback is wanted. Log lines and events are redacted by pattern before they reach Claude or Slack, which will not catch every secret. Do not use this on namespaces whose logs hold personal data.

**Limits.** Deployments only get rollbacks. Init container crashes are not read. One alert is handled per delivery, so group by pod. The diagnosis is a likely cause, not proof. The approval message has no time limit unless you set one. The Rust program trusts public certificate authorities only, so reach a cluster with a private one through a proxy that has a public certificate.

## Measure it

- Minutes from alert to diagnosis
- Share of diagnoses the team agrees with
- Rollbacks offered and accepted
- Repeat alerts suppressed

## Sources

- [Prometheus runbook: KubePodCrashLooping](https://runbooks.prometheus-operator.dev/runbooks/kubernetes/kubepodcrashlooping/). The alert and the usual causes.
- [Kubernetes: debug running pods](https://kubernetes.io/docs/tasks/debug/debug-application/debug-running-pod/). Previous logs, events and last state.
- [Kubernetes: Deployments](https://kubernetes.io/docs/concepts/workloads/controllers/deployment/). Revisions, ReplicaSets, rollback and paused rollouts.
- [Robusta: built-in alert enrichment](https://docs.robusta.dev/master/playbook-reference/builtin-alert-enrichment.html). How teams do it today: logs and events attached to the alert.
- [Alertmanager configuration](https://prometheus.io/docs/alerting/latest/configuration/). Webhook payload.
