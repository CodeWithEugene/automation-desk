# Error-spike watch with checked explanations

Counts errors per service every 5 minutes against its own recent level and yesterday, groups and masks sample lines, has Claude explain the spike with quotes that are verified, and alerts once.

![Flow of Error-spike watch with checked explanations: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** logs, loki, incident-detection, claude, pagerduty

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/log-error-spike/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin log-error-spike` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A fixed error threshold is wrong for almost every service: too high for a quiet one, always firing for a noisy one. When an alert does fire, someone still has to open the logs, find which message is new, check whether a deploy just went out, and avoid pasting customer emails or tokens into a chat channel while doing it.

**Who it helps:** On-call engineers, Site reliability teams, Small teams without a dedicated observability platform.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| One threshold for every service | Each service is compared with its own last two hours and the same time yesterday |
| The on-call person reads hundreds of lines | Lines are grouped by shape, counted and summarised |
| The same spike alerts every five minutes | One alert, another only if it doubles, and an all-clear when it ends |
| Raw log lines with personal data get pasted into chat | Emails, addresses, card-like numbers and secrets are masked first |

## How it works

**Trigger.** Every 5 minutes, over the last 10 minutes of logs.

1. **Every five minutes** (trigger). Sets the current window and the comparison windows.
2. **Count errors** (fetch). Counts by service now, over the last two hours and yesterday.
3. **Sample and mask** (logic). Fetches up to 200 lines for suspicious services, masks them and groups them by shape.
4. **Explain** (ai). Claude names a likely cause and quotes the lines it used.
5. **Judge** (logic). Decides spike, severity, muting, escalation and recovery, and checks the quotes.
6. **Tell people** (action). Slack for every alert, PagerDuty for critical ones, Jira for new errors.
7. **Remember** (store). Appends the spike state and new message shapes.

### Decision rules

- Spike: at least 20 errors, 3 times the median of the last 2 hours, more than 6 median absolute deviations above it, and twice the same window yesterday.
- Critical: a tier-1 service at 10 times usual or more. High: 10 times usual, or new message shapes are 30% of the sample. Otherwise medium.
- A spike whose sample is 90% muted shapes is silent.
- An open spike alerts again only when it reaches twice its peak.
- It closes below 20 errors or 1.5 times the baseline saved when it began, so a long spike does not become the new normal.
- A deploy in the last 40 minutes is named.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `services` | array of {service, current, history, yesterday, sampled, samples, analysis} | Loki and Claude | yes | history is 12 counts of 10 minutes, zeros filled in |
| `open` | array of {service, peak, baseline, severity} | Spikes tab | no | Spikes already announced |
| `deploys` | array of {service, version, at} | Deploys tab | no | Your pipeline appends to it |
| `known` | array of {service, signature, muted} | Signatures tab | no | Message shapes seen before |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `alerts and allClear` | array | Slack |  |
| `pages and resolves` | array | PagerDuty |  |
| `tickets` | array | Jira | Only for a new message shape in a serious spike |
| `rows and signatures` | array | Google Sheets |  |

### Example

A new timeout in a tier-1 service twenty minutes after a deploy: page, ticket and remember it.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-05T08:00:00.000Z",
  "metricsError": null,
  "services": [
    {
      "service": "checkout",
      "current": 240,
      "history": [
        8,
        8,
        8,
        0,
        8,
        8,
        8,
        8,
        8,
        8,
        8,
        8
      ],
      "yesterday": 12,
      "sampled": 4,
      "samples": [
        {
          "signature": "PaymentGatewayTimeout: order <n> for <email> from <ip> timed out after <n> ms",
          "count": 3,
          "example": "PaymentGatewayTimeout: order 88123 for <email> from <ip> timed out after 3000 ms"
        },
        {
          "signature": "cart lock busy for session <n>",
          "count": 1,
          "example": "cart lock busy for session 5512"
        }
      ],
      "analysis": {
        "summary": "Calls to the payment gateway time out.",
        "probableCause": "The gateway is not answering within 3 seconds.",
        "category": "dependency",
        "quotes": [
          "timed out after 3000 ms"
        ]
      }
    },
    {
      "service": "search",
      "current": 9,
      "history": [
        7,
        7,
        7,
        7,
        7,
        7,
        7,
        7,
        7,
        7,
        7,
        7
      ],
      "yesterday": 8,
      "sampled": 0,
      "samples": [],
      "analysis": null
    }
  ],
  "open": [],
  "deploys": [
    {
... 26 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "spiking",
  "services": [
    {
      "service": "checkout",
      "verdict": "spike",
      "ratio": 30
    },
    {
      "service": "search",
      "verdict": "normal",
      "ratio": 1.3
    }
  ],
  "alerts": [
    {
      "text": ":rotating_light: CRITICAL checkout: 240 errors in 10 min, usual 8 (30x).\nDeploy v214 went out 20 min ago.\nLikely dependency: Calls to the payment gateway time out. The gateway is not answering within 3 seconds.\n• 3x PaymentGatewayTimeout: order &lt;n&gt; for &lt;email&gt; from &lt;ip&gt; timed out after &lt;n&gt; ms\n• 1x cart lock busy for session &lt;n&gt;"
    }
  ],
  "pages": [
    {
      "dedupKey": "errors:checkout",
      "summary": "checkout: 240 errors in 10 min, 30x usual",
      "source": "checkout"
    }
  ],
  "resolves": [],
  "tickets": [
    {
      "summary": "New error in checkout: PaymentGatewayTimeout: order <n> for <email> from <ip> timed out after <n> ms",
      "description": ":rotating_light: CRITICAL checkout: 240 errors in 10 min, usual 8 (30x).\nDeploy v214 went out 20 min ago.\nLikely dependency: Calls to the payment gateway time out. The gateway is not answering within 3 seconds.\n• 3x PaymentGatewayTimeout: order &lt;n&gt; for &lt;email&gt; from &lt;ip&gt; timed out after &lt;n&gt; ms\n• 1x cart lock busy for session &lt;n&gt;\n\nPaymentGatewayTimeout: order 88123 for <email> from <ip> timed out after 3000 ms"
    }
  ],
  "rows": [
    {
      "service": "checkout",
      "status": "open",
      "peak": 240,
      "baseline": 8,
      "severity": "critical",
      "at": "2026-01-05T08:00:00.000Z"
    }
  ],
  "signatures": [
    {
      "service": "checkout",
      "signature": "PaymentGatewayTimeout: order <n> for <email> from <ip> timed out after <n> ms",
      "muted": "no",
      "firstSeen": "2026-01-05T08:00:00.000Z"
    }
... 4 more lines in cases.json
```

</details>

## The AI step

Explains one spike from at most five masked sample lines.

**Guardrail:** The explanation is shown only if its category is allowed and every quote is at least 8 characters and found in a sample. It never decides whether to alert or page.

## Set it up

1. Create a sheet with tabs Spikes (service, status, peak, baseline, severity, at), Deploys (service, version, at) and Signatures (service, signature, muted, firstSeen).
2. Label your logs with env, level and service, or change the three queries.
3. Set tier1 and the addresses in Settings, and connect Loki, Anthropic, Slack, PagerDuty (Custom Auth with routing_key in the body), Jira and Google Sheets.
4. Run it for a week, then set muted to yes on known noisy shapes.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every 5 minutes | scheduleTrigger | no |
| Settings | set | no |
| Set windows | code | no |
| Count errors now | httpRequest | yes |
| Count earlier errors | httpRequest | yes |
| Count errors yesterday | httpRequest | yes |
| Read open spikes | googleSheets | yes |
| Read recent deploys | googleSheets | yes |
| Read known signatures | googleSheets | yes |
| Wait for all reads | merge | no |
| Pick candidates | code | no |
| Anything to sample? | if | no |
| One item per candidate | splitOut | no |
| Fetch sample lines | httpRequest | yes |
| Redact and group | code | no |
| Explain spike request | httpRequest | yes |
| Explain spike | code | no |
| Build input | code | no |
| Judge spikes | code (logic.js) | no |
| Could not read logs? | if | no |
| Warn that the watch is blind | slack | yes |
| One item per alert | splitOut | no |
| Post the alert | slack | yes |
| One item per all-clear | splitOut | no |
| Post the all-clear | slack | yes |
| One item per page | splitOut | no |
| Page on-call | httpRequest | yes |
| One item per recovered page | splitOut | no |
| Resolve page | httpRequest | yes |
| One item per new error | splitOut | no |
| Open bug ticket | jira | yes |
| One item per spike row | splitOut | no |
| Record spike state | googleSheets | yes |
| One item per new signature | splitOut | no |
| Remember signatures | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `LOKI_TOKEN`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CRITICAL_RATIO`, `DEPLOY_MINUTES`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LOKI_URL`, `MIN_DEVIATIONS`, `MIN_ERRORS`, `MIN_RATIO`, `NEW_SHARE`, `SHEET_ID`, `SLACK_CHANNEL`, `TIER1`, `YESTERDAY_RATIO`.

```bash
python3 automations/devops-sre/log-error-spike/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin log-error-spike -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/log-error-spike` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every five minutes | Scheduler | Schedule by Zapier |
| Count errors | HTTP | Webhooks by Zapier |
| Sample and mask | HTTP and code | Code by Zapier |
| Explain | Anthropic Claude | Anthropic Claude |
| Judge | HTTP to serve.py | Webhooks to serve.py |
| Tell people | Slack, PagerDuty, Jira | Slack, PagerDuty, Jira |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Loki does not answer | Nothing is judged or closed, and the channel is told the watch is blind |
| Claude refuses, fails or invents a quote | The alert goes out without a summary and says to read the lines |
| A secret has a shape the masking does not know | It can reach Claude and Slack. Masking covers emails, IPv4 addresses, UUIDs, long mixed tokens, 13 to 19 digit numbers and values after password, token, secret or bearer |
| A service stops logging altogether | This flow does not see it. Use a heartbeat or a no-data alert |

**Running it twice.** The last Spikes row per service is its state, so a repeat run stays quiet. A failure between the Slack post and the sheet can repeat one alert.

**Security and privacy.** Log lines are masked before they reach Claude, Slack or Jira, and are treated as data in the prompt. Loki needs a read-only token.

**Limits.** Counts errors, not rates, so a traffic surge raises them too. Needs a level and service label. It samples 200 lines, and JSON fields quoted like "password":"x" are not masked.

## Measure it

- Time from first error to alert
- Alerts judged not useful
- Share of summaries accepted by the quote check

## Sources

- [Grafana Loki HTTP API](https://grafana.com/docs/loki/latest/reference/loki-http-api/). Query endpoints, timestamp formats and response shapes.
- [Google SRE workbook: alerting on SLOs](https://sre.google/workbook/alerting-on-slos/). Why one threshold over one short window is imprecise.
- [PagerDuty: send an alert event](https://docs.pagerduty.com/developer/send-alert-event). Trigger and resolve with a dedup key.
