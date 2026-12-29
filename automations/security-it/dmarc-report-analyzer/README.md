# DMARC report analyzer and policy rollout

Reads each DMARC aggregate report, names broken senders and likely spoofing, and proposes the next DMARC policy stage only after a clean period.

![Flow of DMARC report analyzer and policy rollout: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** email-security, dmarc, spf, dkim, dns

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/dmarc-report-analyzer/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin dmarc-report-analyzer` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Mailbox providers send DMARC reports as compressed XML, one per provider per day. Few teams read them, so the domain stays at p=none and anyone can send as it. Teams that move to reject without reading them block their own invoices and newsletters.

**Who it helps:** IT administrators, Security teams, Anyone who owns a sending domain.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| XML attachments pile up unread | Each report is parsed and every sending address is classed against your sender list |
| Nobody knows which internal tool fails alignment | A ticket names the service and its owner with the failing counts |
| Moving from none to reject is guesswork | The next stage is proposed only after enough clean days and messages, and a person approves it |

## How it works

**Trigger.** One POST per report, with the decompressed XML. A mail rule or inbound-parse service does the unzipping.

1. **Receive and parse** (trigger). Accepts the XML, refuses a DTD or anything over 2 MB.
2. **Skip repeats** (decision). A report id already stored is answered and ignored.
3. **Look up DNS** (fetch). Reads the published DMARC record and the reverse DNS of up to 10 failing addresses.
4. **Class every source** (logic). Matches addresses to the sender list, then separates broken, forwarded and unknown.
5. **Fix and alert** (action). Ticket for a broken sender, warning for likely spoofing.
6. **Approve the next stage** (human). A person approves the new record; another edits DNS.
7. **Remember** (store). Stores sources and the report totals.

### Decision rules

- A message passes DMARC when the receiver reports DKIM or SPF as aligned and passing.
- An address in the sender list with any failure is a broken sender.
- An unlisted failing address that carries a signature of your domain is treated as forwarding, not spoofing.
- 20 or more failures from unknown addresses in one report raise a security warning.
- A stage change needs 14 days, 100 messages, no known-sender failure and a DNS record that matches the report.
- Stages are none, quarantine at 10, 25, 50 and 100 percent, then reject.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `report` | object | Report XML | yes | Parsed org, report id, domain, policy and records |
| `senders` | array of {cidr, service, owner} | Senders tab | yes | IPv4 ranges or single addresses |
| `history` | {days, total, knownFailed} | Postgres | yes | Reports under the same policy in the last 30 days |
| `dnsRecord` | text | Google DNS over HTTPS | no | The record published now |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `sources` | array | Postgres | Each address is aligned, broken, unlisted, forwarded or unknown |
| `brokenText` | text | Jira and Slack |  |
| `spoofText` | text | Slack security channel |  |
| `proposal` | text | Email to DNS owner | New TXT record |

### Example

A known sender is broken and a stranger is spoofing, so no tightening.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-06T06:00:00.000Z",
  "key": "mail.example.net!8812",
  "report": {
    "org": "mail.example.net",
    "reportId": "8812",
    "domain": "example.com",
    "begin": 1767484800,
    "end": 1767571199,
    "policy": {
      "p": "none",
      "pct": 100
    },
    "records": [
      {
        "ip": "198.51.100.10",
        "count": 300,
        "dkim": "pass",
        "spf": "pass",
        "dkimAuth": [
          {
            "domain": "example.com",
            "result": "pass"
          }
        ],
        "spfDomain": "example.com"
      },
      {
        "ip": "192.0.2.44",
        "count": 12,
        "dkim": "fail",
        "spf": "fail",
        "dkimAuth": [
          {
            "domain": "sendgrid.example.net",
            "result": "pass"
          }
        ],
        "spfDomain": "sendgrid.example.net"
      },
      {
        "ip": "203.0.113.77",
        "count": 40,
        "dkim": "fail",
        "spf": "fail",
        "dkimAuth": [
          {
            "domain": "attacker.example.org",
            "result": "pass"
          }
        ],
        "spfDomain": "attacker.example.org"
      }
    ]
  },
  "dnsRecord": "v=DMARC1; p=none; rua=mailto:dmarc@example.com",
  "ptr": {
    "192.0.2.44": "o1.sendgrid.example.net",
    "203.0.113.77": ""
  },
  "senders": [
    {
      "cidr": "198.51.100.0/24",
      "service": "Google Workspace",
      "owner": "it@example.com"
    },
    {
      "cidr": "192.0.2.0/24",
      "service": "SendGrid",
      "owner": "marketing@example.com"
... 17 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "key": "mail.example.net!8812",
  "domain": "example.com",
  "policy": "none:100",
  "end": 1767571199,
  "total": 352,
  "failed": 52,
  "knownFailed": 12,
  "unknownFailed": 40,
  "sources": [
    {
      "ip": "203.0.113.77",
      "service": "",
      "owner": "",
      "kind": "unknown",
      "count": 40,
      "failed": 40,
      "host": "",
      "isNew": true
    },
    {
      "ip": "192.0.2.44",
      "service": "SendGrid",
      "owner": "marketing@example.com",
      "kind": "broken",
      "count": 12,
      "failed": 12,
      "host": "o1.sendgrid.example.net",
      "isNew": false
    },
    {
      "ip": "198.51.100.10",
      "service": "Google Workspace",
      "owner": "it@example.com",
      "kind": "aligned",
      "count": 300,
      "failed": 0,
      "host": "",
      "isNew": false
    }
  ],
  "brokenText": "example.com: 12 messages from your own senders fail DMARC. Fix DKIM signing or SPF before tightening.\n- 192.0.2.44 (o1.sendgrid.example.net): 12 of 12 failed [SendGrid, owner marketing@example.com]",
  "spoofText": ":rotating_light: example.com: 40 messages from senders not in your list failed DMARC (mail.example.net, policy none).\n- 203.0.113.77: 40 of 40 failed, first seen",
  "hold": "a known sender failed during this stage",
  "proposal": "",
  "proposalText": ""
}
```

</details>

## Set it up

1. Create tables: dmarc_reports(report_key text primary key, domain text, policy text, end_at timestamptz, total int, known_failed int) and dmarc_sources(domain text, ip text, service text, first_seen timestamptz, last_seen timestamptz, failed int, primary key (domain, ip)).
2. Add a Senders tab with columns cidr, service, owner.
3. Point the rua address of your DMARC record at a mailbox whose rule unzips the attachment and posts {xml} to the webhook.
4. Connect Postgres, Google Sheets, Slack, Gmail and Jira.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Report webhook | webhook | yes |
| Settings | set | no |
| Parse report | code | no |
| Readable report? | if | no |
| Answer unreadable | respondToWebhook | no |
| Warn about bad report | slack | yes |
| Look for this report | postgres | yes |
| First time seen? | if | no |
| Answer duplicate | respondToWebhook | no |
| Read stage history | postgres | yes |
| Read seen sources | postgres | yes |
| Fetch published record | httpRequest | yes |
| Read known senders | googleSheets | yes |
| List failing sources | code | no |
| Any failing source? | if | no |
| One item per source | splitOut | no |
| Look up reverse DNS | httpRequest | yes |
| Build input | code | no |
| Judge the report | code (logic.js) | no |
| Answer accepted | respondToWebhook | no |
| Known sender failing? | if | no |
| Open alignment ticket | jira | yes |
| Tell email team | slack | yes |
| Possible spoofing? | if | no |
| Warn security | slack | yes |
| Ready for next stage? | if | no |
| Ask to tighten | slack | yes |
| Approved? | if | no |
| Send record to DNS owner | gmail | yes |
| Note that policy stays | slack | yes |
| Save sources | postgres | yes |
| Save report | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DNS_OWNER`, `EMAIL_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `READY_DAYS`, `READY_MESSAGES`, `SECURITY_CHANNEL`, `SHEET_ID`, `SPOOF_THRESHOLD`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/security-it/dmarc-report-analyzer/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin dmarc-report-analyzer -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/dmarc-report-analyzer` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive and parse | Webhooks | Webhooks by Zapier |
| Skip repeats | PostgreSQL and Router | PostgreSQL and Filter |
| Look up DNS | HTTP | Webhooks by Zapier |
| Class every source | HTTP to serve.py | Webhooks to serve.py |
| Fix and alert | Jira, Slack | Jira, Slack |
| Approve the next stage | Slack | Slack |
| Remember | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The same report arrives twice | The report id is looked up first and stored last |
| A hostile or broken XML file | It is refused with status 400 and a warning is posted |
| A run fails halfway | The report is not stored, so a resend repeats it. Source failure counts can then be added twice |
| Nobody answers the approval | The policy stays. A later report asks again |

**Running it twice.** The report key (reporter and report id) is checked first and inserted last with ON CONFLICT DO NOTHING.

**Security and privacy.** Reports come from outside. The parser reads fixed tags only, expands no entities and limits the size. Nothing changes DNS automatically.

**Limits.** IPv6 senders must be listed one address at a time and get no reverse lookup. Unzipping happens before the webhook. The 14 day and 100 message minimums are cautious defaults; Google suggests at least one week of monitoring.

## Measure it

- Share of mail that passes DMARC
- Number of broken senders open
- Days from p=none to p=reject
- Unknown failing messages per week

## Sources

- [RFC 7489: DMARC](https://www.rfc-editor.org/rfc/rfc7489.html). Alignment rules and the aggregate report XML schema.
- [Google Workspace: recommended DMARC rollout](https://knowledge.workspace.google.com/admin/security/recommended-dmarc-rollout). Monitor first, then quarantine a small share and raise it.
