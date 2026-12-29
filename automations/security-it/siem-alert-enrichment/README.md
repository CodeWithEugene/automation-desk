# SIEM alert enrichment and triage

Adds asset, identity, history and reputation context to each SIEM alert, scores it, and routes it to a page, a ticket, a review queue or a logged close.

![Flow of SIEM alert enrichment and triage: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** siem, soc, threat-intelligence, incident-response

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/siem-alert-enrichment/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin siem-alert-enrichment` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A SIEM alert arrives with a rule name and an address. The analyst opens four tabs to learn whether the address is known bad, whether the host matters, whether the account is an administrator and whether this already happened today. Most of that is the same lookup every time.

**Who it helps:** SOC analysts, IT security teams without a 24/7 SOC, Managed service providers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The analyst looks up each address by hand | VirusTotal and AbuseIPDB answers arrive with the alert |
| Every alert looks equally urgent | A score with written reasons decides between page, ticket, queue and close |
| Blocking an address waits for someone with console access | An analyst approves the block in Slack and it is placed at once |

## How it works

**Trigger.** The SIEM posts one alert as JSON with id, rule (id, title, level), host, user and srcip.

1. **Receive and normalise** (trigger). Checks the fields and marks private addresses.
2. **Drop repeats** (decision). Inserts the alert id; a second copy stops here.
3. **Add context** (fetch). Asset, identity, 24 hour history, allowlist and reputation.
4. **Score** (logic). Fixed points with a written reason for each.
5. **Route** (action). Page, ticket, review queue or closed log.
6. **Approve a block** (human). An analyst has 30 minutes to approve.
7. **Block** (action). Creates a Cloudflare IP access rule and reports whether it worked.

### Decision rules

- Base score by level: informational 0, low 10, medium 30, high 50, critical 70.
- Malicious source (AbuseIPDB 75 or more, or 5 engines) +25. Some reports (25 or more, or 1 engine) +10.
- Crown asset +20, high +10, unknown host +5, privileged account +15.
- 5 or more other alerts from the source in 24 hours +10. 3 or more rules on the host +10.
- 80 is p1, 55 is p2, 30 is p3, below is closed. An alert that could not be checked is never closed.
- Allowlisted sources are closed unless the rule is critical.
- A block is offered only for a p1 with a malicious source that neither your allowlist nor AbuseIPDB whitelists.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `alert` | object | SIEM | yes | Level is informational, low, medium, high or critical |
| `asset and identity` | object | Postgres | no | Criticality crown, high or other; privileged flag |
| `history` | {sameSource, hostRules} | Postgres | yes | Counts over 24 hours |
| `vt and abuse` | object | VirusTotal and AbuseIPDB | no | Public addresses only |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `priority` | p1, p2, p3 or closed | Routing |  |
| `evidence` | text | Jira and Slack |  |
| `block` | object | Cloudflare IP access rules | Only after approval |

### Example

Brute force on a crown database from a reported address pages and offers a block.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-06T06:00:00.000Z",
  "alert": {
    "id": "a-1001",
    "ruleId": "5712",
    "title": "SSH brute force",
    "level": "high",
    "host": "db-01",
    "user": "deploy",
    "srcip": "203.0.113.50",
    "isPublic": true
  },
  "asset": {
    "criticality": "crown",
    "owner": "platform@example.com"
  },
  "privileged": true,
  "history": {
    "sameSource": 7,
    "hostRules": 1
  },
  "allowlisted": false,
  "vt": {
    "malicious": 9
  },
  "abuse": {
    "score": 92,
    "whitelisted": false,
    "usage": "Data Center"
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "alertId": "a-1001",
  "priority": "p1",
  "score": 100,
  "verdict": "malicious",
  "reasons": [
    "rule level high",
    "+25 source reported as malicious",
    "+20 asset criticality crown",
    "+15 privileged account",
    "+10 7 other alerts from this source in 24 hours"
  ],
  "summary": "P1 SSH brute force on db-01",
  "evidence": "P1 SSH brute force on db-01 (score 100)\nAlert a-1001, rule 5712, user deploy\nSource 203.0.113.50: malicious. AbuseIPDB 92/100, Data Center; VirusTotal 9 engines\nAsset: crown, owner platform@example.com\nWhy: rule level high; +25 source reported as malicious; +20 asset criticality crown; +15 privileged account; +10 7 other alerts from this source in 24 hours",
  "offerBlock": true,
  "ip": "203.0.113.50",
  "page": {
    "event_action": "trigger",
    "dedup_key": "siem|db-01|5712",
    "payload": {
      "summary": "P1 SSH brute force on db-01",
      "source": "db-01",
      "severity": "critical",
      "timestamp": "2026-01-06T06:00:00.000Z"
    }
  },
  "block": {
    "mode": "block",
    "configuration": {
      "target": "ip",
      "value": "203.0.113.50"
    },
    "notes": "SIEM alert a-1001"
  }
}
```

</details>

## Set it up

1. Create tables siem_alerts(alert_id text primary key, received_at timestamptz, host text, srcip text, rule_id text, priority text, score int), assets(hostname text primary key, criticality text, owner text), identities(username text primary key, privileged bool) and siem_allowlist(ip text, expires_at timestamptz).
2. Add Queue and Closed tabs with columns alertId, priority, score, summary, reasons, loggedAt.
3. Add header credentials for VirusTotal (x-apikey), AbuseIPDB (Key) and Cloudflare (Authorization), and a custom credential that adds the PagerDuty routing_key.
4. Point your SIEM at the webhook and mount a header secret.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| SIEM alert webhook | webhook | yes |
| Settings | set | no |
| Normalise alert | code | no |
| Usable alert? | if | no |
| Answer unusable | respondToWebhook | no |
| Report broken feed | slack | yes |
| Claim alert | postgres | yes |
| New alert? | if | no |
| Answer duplicate | respondToWebhook | no |
| Answer accepted | respondToWebhook | no |
| Read asset | postgres | yes |
| Read identity | postgres | yes |
| Read 24 hour history | postgres | yes |
| Read allowlist | postgres | yes |
| Public source? | if | no |
| Check VirusTotal | httpRequest | yes |
| Check AbuseIPDB | httpRequest | yes |
| Build input | code | no |
| Score the alert | code (logic.js) | no |
| Save score | postgres | yes |
| Route by priority | switch | no |
| Page on-call | httpRequest | yes |
| Open incident ticket | jira | yes |
| Post evidence | slack | yes |
| Queue for review | googleSheets | yes |
| Log closed alert | googleSheets | yes |
| Offer to block? | if | no |
| Ask to block address | slack | yes |
| Block approved? | if | no |
| Block at Cloudflare | httpRequest | yes |
| Confirm block | slack | yes |
| Note no block | slack | yes |

</details>

### Python and Rust

Set `ABUSEIPDB_API_KEY`, `CLOUDFLARE_API_TOKEN`, `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `PAGERDUTY_ROUTING_KEY`, `SLACK_BOT_TOKEN`, `VIRUSTOTAL_API_KEY` in the environment.
Optional settings: `CLOUDFLARE_ACCOUNT_ID`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `SHEET_ID`, `SOC_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/security-it/siem-alert-enrichment/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin siem-alert-enrichment -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/siem-alert-enrichment` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive and normalise | Webhooks | Webhooks by Zapier |
| Drop repeats | PostgreSQL | PostgreSQL |
| Add context | PostgreSQL and HTTP | PostgreSQL and Webhooks |
| Score | HTTP to serve.py | Webhooks to serve.py |
| Route | PagerDuty, Jira, Slack, Google Sheets | PagerDuty, Jira, Slack, Google Sheets |
| Approve a block | Slack | Slack |
| Block | HTTP | Webhooks by Zapier |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A reputation service is down or rate limited | The alert is scored without it, says so, and is never closed |
| The same alert is sent twice | The second copy is answered as duplicate |
| The run fails after the alert was claimed | The row stays without a priority. Query siem_alerts for empty priority and resend with a new id |
| Nobody answers the block question | No block is placed and the channel is told |

**Running it twice.** The alert id is inserted first with ON CONFLICT DO NOTHING. PagerDuty also receives a dedup key per host and rule.

**Security and privacy.** Private addresses are never sent to VirusTotal or AbuseIPDB. API keys stay in credentials. Blocking needs a person.

**Limits.** The points are a starting policy, not a measured model. Tune them on your own closed alerts. Map your SIEM's fields to the input shape; only source addresses are enriched, not files or domains. Wazuh alerts do not arrive in this shape: rule.level is a number from 0 to 15, the title is rule.description, the host is agent.name, and the address and user are under data (srcip, srcuser, dstuser). Convert them before the webhook and choose which numbers count as which level.

## Measure it

- Median minutes from alert to first action
- Share of alerts closed automatically
- Closed alerts later found to be real
- Approved and declined blocks

## Sources

- [n8n template: SIEM alert enrichment with MITRE ATT&CK](https://n8n.io/workflows/2840). A common approach: AI context added to a ticket, without scoring or containment.
- [VirusTotal IP address object](https://docs.virustotal.com/reference/ip-object). last_analysis_stats fields.
- [AbuseIPDB API v2](https://docs.abuseipdb.com/). check endpoint and confidence score.
- [Cloudflare API: create an IP access rule](https://developers.cloudflare.com/api/resources/firewall/subresources/access_rules/methods/create/). Request body for a block.
