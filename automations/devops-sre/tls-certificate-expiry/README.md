# TLS certificate expiry with the reason

Checks every morning which certificates your servers really serve, compares them with the public issuance logs, and tells the owner what to do before one expires.

![Flow of TLS certificate expiry with the reason: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** tls, certificates, prometheus, certificate-transparency

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/tls-certificate-expiry/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin tls-certificate-expiry` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Certificates still expire on teams that renew automatically. Often the renewal worked and nobody reloaded the server, so a check of the file on disk looks fine while visitors get an error. Expiry checks with a fixed limit make this worse. Thirty days is too late to buy a yearly certificate through a purchasing process, and constant noise for certificates that live 47 days. An alert that only says "expires soon" leaves the owner to find out which of these problems they have.

**Who it helps:** Platform and SRE teams, IT administrators, Agencies that run sites for clients.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| An alert says how many days are left and somebody investigates | The alert says whether the renewal failed, was never deployed, is waiting for a purchase or reached only some servers |
| The same warning arrives every day until people mute it | A warning is sent once, repeated after 7 days with the team leads, and becomes a page only when time is short |
| Certificates that nobody put on the list expire unseen | Every name with a public certificate that is missing from the list is reported once |

## How it works

**Trigger.** Every day at 06:00. Prometheus keeps probing during the day, and this run reads its latest result.

1. **Every morning** (trigger). Starts before working hours.
2. **Read and check the list** (fetch). Reads endpoints and earlier alerts, and rejects rows without a usable host and port.
3. **Read served certificates** (fetch). Asks Prometheus for expiry, serial number and names as seen by the blackbox exporter in every region.
4. **Fetch issued certificates** (fetch). Asks crt.sh once for each domain which certificates exist. A failure is noted and the run continues.
5. **Judge certificates** (decision). Sets limits from the lifetime, finds the cause, and compares with the last alert so that nothing is said twice.
6. **Tell people** (action). Pages for critical certificates, posts to each owner's channel, and emails the buyer of a certificate that is renewed by hand.
7. **Track until fixed** (action). Opens one Jira ticket for each problem and comments on it when the situation changes, including recovery.
8. **Remember** (store). Saves the stage, cause and ticket after people were told, and logs every run.

### Decision rules

- Automatic renewal: warning below a quarter of the lifetime (at most 30 days), critical below a tenth (at most 10 days). Let's Encrypt advises renewing with a third left, so a quarter means that at least one attempt was missed.
- Renewal by hand: warning below a third of the lifetime (at most 45 days), critical below a sixth (at most 14 days).
- Lifetime unknown, because the certificate is not in the public logs or they are down: warning at 30 days, critical at 7.
- The region with the earliest expiry counts. An intermediate certificate that ends first counts too.
- A certificate for the wrong name is critical, however long it is valid.
- A newer certificate that was issued 24 hours ago or more and is not served gets the cause not deployed. While the old one has time left it is only watched.
- Only a certificate that repeats a name of the served one counts as its renewal. A wildcard that also matches does not.
- Different certificates in different regions are a warning, unless one of them is less than 24 hours old.
- An alert is sent when the stage or cause changes. Critical alerts repeat daily and warnings every 7 days, and both repeats also go to the escalation channel.
- If no probe succeeded the run reports a monitoring fault and does not judge any certificate.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `endpoints` | array of {id, host, domain, owner, ownerEmail, channel, renewal} | Google Sheet | yes | Renewal is automatic or manual. Leave domain blank for names with an internal issuer |
| `problems` | array of text | Google Sheet | yes | Rows that could not be used |
| `probes` | array of {endpoint, region, up, serial, names, expires} | Prometheus blackbox exporter | yes | One entry for each region |
| `logs` | array of {domain, ok, certs} | crt.sh | yes | Valid certificates issued for each domain. ok is false if the log could not be read |
| `history` | array | Alerts tab | yes | Earlier alerts. The last row for an endpoint counts |
| `settings` | object | Settings | yes | Hours allowed for a rollout, days between reminders, channels |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | changes, quiet or blocked | Routing |  |
| `pages` | array | PagerDuty | Opens and closes one incident for each critical certificate |
| `tickets and comments` | array | Jira |  |
| `posts` | array | Slack | One message for each channel, worst first |
| `emails` | array | Gmail | Only for certificates renewed by hand |
| `rows` | array | Alerts tab | The state for tomorrow |
| `counts and message` | object and text | Runs tab |  |

### Example

mixed morning: one critical, one reminder, one recovery.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-14T06:00:00.000Z",
  "endpoints": [
    {
      "id": "shop.example.com:443",
      "host": "shop.example.com",
      "domain": "example.com",
      "owner": "Shop team",
      "ownerEmail": "shop@example.com",
      "channel": "#shop",
      "renewal": "automatic"
    },
    {
      "id": "api.example.com:443",
      "host": "api.example.com",
      "domain": "example.com",
      "owner": "API team",
      "ownerEmail": "api@example.com",
      "channel": "#api",
      "renewal": "automatic"
    },
    {
      "id": "billing.example.com:443",
      "host": "billing.example.com",
      "domain": "example.com",
      "owner": "Finance systems",
      "ownerEmail": "finance-it@example.com",
      "channel": "#finance-eng",
      "renewal": "manual"
    },
    {
      "id": "ldap.corp.example:636",
      "host": "ldap.corp.example",
      "domain": "",
      "owner": "IT",
      "ownerEmail": "it@example.com",
      "channel": "#it",
      "renewal": "automatic"
    }
  ],
  "problems": [
    "row 6 has no valid host and port"
  ],
  "probes": [
    {
      "endpoint": "shop.example.com:443",
      "region": "eu",
      "up": true,
      "serial": "4aa01",
      "names": [
        "shop.example.com"
      ],
      "expires": "2026-04-22T00:00:00Z"
    },
    {
      "endpoint": "shop.example.com:443",
      "region": "us",
      "up": true,
      "serial": "4aa01",
      "names": [
        "shop.example.com"
      ],
      "expires": "2026-04-22T00:00:00Z"
    },
    {
      "endpoint": "api.example.com:443",
      "region": "eu",
      "up": true,
      "serial": "5cc03",
      "names": [
... 107 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "changes",
  "message": "4 endpoint(s): 1 critical, 2 warning, 0 to watch, 1 fine.",
  "pages": [
    {
      "event_action": "trigger",
      "dedup_key": "tls-shop.example.com:443",
      "payload": {
        "summary": "TLS certificate shop.example.com:443 expires in 7 days (2026-04-22)",
        "source": "shop.example.com:443",
        "severity": "critical",
        "component": "Shop team",
        "class": "not deployed",
        "custom_details": {
          "advice": "A new certificate was issued on 2026-04-10 but the old one is still served. Reload or restart the server and check its deploy hook."
        }
      }
    },
    {
      "event_action": "resolve",
      "dedup_key": "tls-api.example.com:443"
    }
  ],
  "tickets": [
    {
      "key": "shop.example.com:443",
      "summary": "TLS certificate shop.example.com:443 expires in 7 days (2026-04-22)",
      "description": "A new certificate was issued on 2026-04-10 but the old one is still served. Reload or restart the server and check its deploy hook.\nOwner: Shop team"
    }
  ],
  "comments": [
    {
      "ticket": "OPS-41",
      "text": "api.example.com:443 is fine again, expires in 45 days (2026-05-30)."
    },
    {
      "ticket": "OPS-38",
      "text": "billing.example.com:443 expires in 23 days (2026-05-08). This certificate is renewed by hand. Order the new one now."
    }
  ],
  "posts": [
    {
      "channel": "#shop",
      "text": "*TLS certificates*\n:red_circle: *shop.example.com:443* expires in 7 days (2026-04-22). A new certificate was issued on 2026-04-10 but the old one is still served. Reload or restart the server and check its deploy hook. Owner: Shop team."
    },
    {
      "channel": "#finance-eng",
      "text": "*TLS certificates*\n:warning: *billing.example.com:443* expires in 23 days (2026-05-08). This certificate is renewed by hand. Order the new one now. Owner: Finance systems."
    },
    {
... 67 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with three tabs and format all cells as plain text. Endpoints: host, port, domain, owner, ownerEmail, channel, renewal. Alerts: key, stage, cause, ticket, since, notifiedOn. Runs: ranAt, status, summary.
2. Add a blackbox exporter module of type tcp with tls: true and insecure_skip_verify: true, so that an expired certificate is still reported. Scrape all endpoints with it as job tls. If you probe from several places, add a region label to each.
3. Use blackbox exporter 0.26.0 or later, the first version whose probe_ssl_last_chain_info metric has the serialnumber label. Without it every lifetime counts as unknown.
4. Fill domain with the registered domain, for example example.com. It is what crt.sh is asked for.
5. Set the Prometheus address, sheet ID, channels and Jira project in Settings, and connect Google Sheets, Slack, Gmail, Jira and a PagerDuty Events API v2 key.
6. Run it once by hand. The first run reports every unlisted name, so read that message before you activate the schedule.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Read endpoints | googleSheets | yes |
| Read earlier alerts | googleSheets | yes |
| Check endpoint list | code | no |
| Read served certificates | httpRequest | yes |
| One item per domain | splitOut | no |
| Fetch issued certificates | httpRequest | yes |
| Wait for both | merge | no |
| Build input | code | no |
| Judge certificates | code (logic.js) | no |
| Route by status | switch | no |
| Report blind spot | slack | yes |
| One item per page | splitOut | no |
| Page or resolve | httpRequest | yes |
| One item per channel | splitOut | no |
| Post to owners | slack | yes |
| One item per email | splitOut | no |
| Email buyer | gmail | yes |
| One item per ticket | splitOut | no |
| Open ticket | jira | yes |
| One item per comment | splitOut | no |
| Comment on ticket | jira | yes |
| Wait for tickets | merge | no |
| Rows to save | code | no |
| One item per row | splitOut | no |
| Save alert state | googleSheets | yes |
| Log run | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `PAGERDUTY_ROUTING_KEY`, `PROMETHEUS_AUTH`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DEPLOY_HOURS`, `ESCALATION_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MAX_NAMES`, `PLATFORM_CHANNEL`, `PROMETHEUS_URL`, `REMIND_DAYS`, `SHEET_ID`.

```bash
python3 automations/devops-sre/tls-certificate-expiry/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin tls-certificate-expiry -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/tls-certificate-expiry` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every morning | Scheduler | Schedule by Zapier |
| Read and check the list | Google Sheets | Google Sheets |
| Read served certificates | HTTP | Webhooks by Zapier |
| Fetch issued certificates | HTTP | Webhooks by Zapier |
| Judge certificates | HTTP to serve.py and Router | Webhooks to serve.py and Paths |
| Tell people | HTTP, Slack and Gmail | Webhooks, Slack and Gmail |
| Track until fixed | Jira | Jira |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| crt.sh is slow or returns an error page | The request is retried. After that the run uses fixed limits, and says that the cause is unconfirmed |
| Prometheus is unreachable | The run fails after three attempts. Set an error workflow. If it answers without data the platform channel is told |
| An endpoint disappears while its certificate is critical | It stays critical and the page stays open |
| The run stops between telling people and saving the state | The next run repeats the messages. PagerDuty joins them by key, but a second Jira ticket can appear |
| A renewed certificate comes from a CDN and is not meant for your server | It is reported as not deployed. Put the CDN host in the list, or leave the domain blank |

**Running it twice.** The Alerts tab holds the last stage, cause and ticket for each endpoint. A second run on the same day finds no change and sends nothing. PagerDuty events use the endpoint as dedup key.

**Security and privacy.** It reads public certificate data and sends your domain names to crt.sh, which already has them. It never touches private keys. Internal host names stay inside if their domain is left blank.

**Limits.** It sees only endpoints that a probe can reach. crt.sh is a free service without a service promise. Certificates from an internal issuer have no public record, so for them only expiry, name and differences between regions are checked. It does not renew or reload anything.

## Measure it

- Certificates that expired in production
- Days left when a new certificate goes live
- Share of alerts caused by a missing reload
- Names found that were not on the list

## Sources

- [Let's Encrypt community: Certificate is renewed but connection shows as not secure till you restart nginx](https://community.letsencrypt.org/t/certificate-is-renewed-but-connection-shows-as-not-secure-till-you-restart-nginx/165695). The missing reload after a renewal, and the deploy hook that fixes it.
- [Let's Encrypt integration guide](https://letsencrypt.org/docs/integration-guide/). Renew when a third of the lifetime is left.
- [CA/Browser Forum ballot SC-081v3](https://cabforum.org/2025/04/11/ballot-sc081v3-introduce-schedule-of-reducing-validity-and-data-reuse-periods/). Maximum lifetime falls from 398 to 47 days between March 2026 and March 2029.
- [Prometheus blackbox exporter source, TLS probe metrics](https://github.com/prometheus/blackbox_exporter/blob/master/prober/tcp.go). Metric names and labels.
- [Prometheus HTTP API](https://prometheus.io/docs/prometheus/latest/querying/api/). Instant queries.
- [crt.sh certificate search](https://crt.sh/). Certificate transparency search with JSON output. Its fields were checked with a live request, and another request returned a 502 error.
- [n8n template 2694: SSL Expiry Alert](https://n8n.io/workflows/2694). A popular simple version with one fixed limit and one message.
