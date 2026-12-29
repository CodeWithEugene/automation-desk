# Triage a reported phishing email across every mailbox

Takes one user report, finds every copy and click across the company, weighs the evidence, and removes the mail only after an analyst approves.

![Flow of Triage a reported phishing email across every mailbox: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** security, phishing, microsoft-365, defender, incident-response

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/phishing-report-triage/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin phishing-report-triage` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A "report phishing" button turns every doubtful email into analyst work. For each report somebody has to read it, check the sender and links, search for the other recipients, find out who clicked, remove the copies and answer the reporter. Most reports are harmless, and the one that is not is often sitting in other inboxes while it waits.

**Who it helps:** SOC analysts, IT security leads, Managed service providers running Microsoft 365.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| An analyst searches the mail logs by hand for other recipients | One hunting query lists every copy with the same sender and subject, and its delivery result |
| Clickers are found late or not at all | Allowed clicks on any copy raise the severity and can be signed out in the same approval |
| The same campaign is triaged once per reporter | A settled campaign is counted and the reporter is thanked without new work |
| Reporters hear nothing and stop reporting | Every report gets a plain answer |

## How it works

**Trigger.** A report button, mail rule or flow posts {reporter, messageId}.

1. **Take the report** (trigger). Refuses anything that is not a company reporter and a well-formed message ID.
2. **Find every copy** (fetch). EmailEvents rows with the same sender and subject in the last 7 days.
3. **Skip settled campaigns** (decision). A campaign removed or closed in the last 7 days is only counted.
4. **Collect links, files and clicks** (fetch). Reads the message and three hunting tables.
5. **Check reputation and age** (fetch). VirusTotal for up to 4 domains and 3 files, RDAP registration date for the domains.
6. **Judge the wording** (ai). Claude names what the message wants the reader to do and quotes it.
7. **Weigh the evidence** (logic). Fixed points per signal give the verdict and the list of copies to remove.
8. **Approve containment** (human). An analyst sees the reasons and counts before anything is deleted.
9. **Contain** (action). Soft deletes delivered copies and revokes the sessions of people who clicked.
10. **Ticket, answer and record** (store). Opens a ticket for anything not closed, records the campaign and replies to the reporter.

### Decision rules

- A training-simulation sender domain ends the matter: thank the reporter.
- Defender's Phish or Malware label, or at least 3 VirusTotal engines on a link domain or file, means malicious.
- Otherwise a trusted sender domain that passes DMARC is clean.
- Points: 1-2 engines +2, lookalike of our domain +3, domain under 30 days +3 (under 90 days +1), DMARC fail +2 (SPF fail without DKIM +1), Reply-To elsewhere +2, risky attachment type +2, verified wording +2 or +3.
- 6 points or more is malicious, 3 to 5 goes to an analyst, below 3 is clean.
- Only Delivered and Junked copies are removed, and only after approval.
- Any allowed click makes the severity high.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `reporter and messageId` | text | Report webhook | yes | Both are checked before they go into a query |
| `message` | object with subject, sender, replyTo, bodyText, authentication, threatTypes, copies | Microsoft Graph | yes |  |
| `links, files, clicks` | arrays | Defender advanced hunting | no |  |
| `reputation and ages` | arrays | VirusTotal and RDAP | no | A failed lookup counts for nothing either way |
| `judgement` | {intent, quotes} | Claude | no |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `verdict` | malicious, suspicious, clean or simulation | Routing |  |
| `score and reasons` | number and array | Slack and Jira |  |
| `remove` | array | Defender remediation | Delivered and junked copies only |
| `clickers` | array | Session revocation |  |
| `reply` | text | Reporter |  |

### Example

recorded run: lookalike payroll lure with a click.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "reporter": "priya.nair@lumora.example",
  "messageId": "<c1f9a7@mail.lurnora.example>",
  "message": {
    "subject": "Your salary statement needs verification",
    "sender": "payroll@lurnora.example",
    "replyTo": "hr.desk@freemail.example",
    "bodyText": "Hello,\r\n\r\nYour salary statement is on hold. Sign in with your work password before 5pm today to release it.\r\n\r\nPayroll team",
    "authentication": {
      "spf": "pass",
      "dkim": "pass",
      "dmarc": "pass"
    },
    "threatTypes": "",
    "copies": [
      {
        "recipient": "priya.nair@lumora.example",
        "networkMessageId": "11111111-0000-0000-0000-000000000001",
        "delivery": "Delivered"
      },
      {
        "recipient": "tom.okafor@lumora.example",
        "networkMessageId": "11111111-0000-0000-0000-000000000002",
        "delivery": "Junked"
      },
      {
        "recipient": "lena.vogt@lumora.example",
        "networkMessageId": "11111111-0000-0000-0000-000000000003",
        "delivery": "Blocked"
      }
    ]
  },
  "links": [
    "lurnora.example",
    "lumora.example"
  ],
  "files": [
    {
      "name": "statement.html",
      "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    }
  ],
  "clicks": [
    {
      "user": "Tom.Okafor@lumora.example"
    }
  ],
  "reputation": [
    {
      "kind": "domain",
      "id": "lurnora.example",
      "known": true,
      "malicious": 2
    },
    {
      "kind": "file",
      "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "known": false,
      "malicious": 0
    }
  ],
  "ages": [
    {
      "domain": "lurnora.example",
      "ageDays": 8
    }
  ],
  "judgement": {
    "intent": "credential_theft",
... 18 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "verdict": "malicious",
  "route": "contain",
  "severity": "high",
  "score": 15,
  "reasons": [
    "2 engine(s) flag the domain lurnora.example",
    "lurnora.example imitates lumora.example",
    "lurnora.example was registered 8 day(s) ago",
    "Replies go to hr.desk@freemail.example, not to the sender's domain",
    "Attachment statement.html is a type often used to deliver malware",
    "Wording reads as credential theft: \"Sign in with your work password before 5pm today\""
  ],
  "remove": [
    {
      "networkMessageId": "11111111-0000-0000-0000-000000000001",
      "recipientEmailAddress": "priya.nair@lumora.example"
    },
    {
      "networkMessageId": "11111111-0000-0000-0000-000000000002",
      "recipientEmailAddress": "tom.okafor@lumora.example"
    }
  ],
  "clickers": [
    "tom.okafor@lumora.example"
  ],
  "campaignKey": "payroll@lurnora.example|your salary statement needs verification",
  "message": "Reported message \"Your salary statement needs verification\" from payroll@lurnora.example: MALICIOUS (score 15). Recipients: 3, still in mailboxes: 2, clicked: 1.\n- 2 engine(s) flag the domain lurnora.example\n- lurnora.example imitates lumora.example\n- lurnora.example was registered 8 day(s) ago\n- Replies go to hr.desk@freemail.example, not to the sender's domain\n- Attachment statement.html is a type often used to deliver malware\n- Wording reads as credential theft: \"Sign in with your work password before 5pm today\"",
  "reply": "Thank you for reporting. This looks like a phishing message. Do not click its links or open its files. If you already did, tell IT now."
}
```

</details>

## The AI step

Reads the subject and body and says what the message asks the reader to do, with copied quotes.

**Guardrail:** Quotes that are not in the message are discarded. Wording is worth at most 3 points, so it can send a message to an analyst but cannot remove mail by itself. A failed answer never closes a report as clean.

## Set it up

1. Run schema.sql on a Postgres database.
2. Register an Entra app with ThreatHunting.Read.All, Mail.Read, Mail.Send, SecurityAnalyzedMessage.ReadWrite.All and User.RevokeSessions.All, and restrict mail access to the mailboxes it needs.
3. Set your domains, trusted senders, training-platform domains, Slack channel and Jira project in Settings.
4. Connect Graph (OAuth2), VirusTotal (header x-apikey), Anthropic, Slack, Jira and Postgres, and point your report button at the webhook.
5. Replay old reports with the approval declined and compare verdicts before relying on it.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Report webhook | webhook | yes |
| Settings | set | no |
| Check the report | code | no |
| Usable report? | if | no |
| Flag unusable report | slack | yes |
| Find every copy | httpRequest | yes |
| Message found? | if | no |
| Read earlier case | postgres | yes |
| Already settled? | if | no |
| Count this report | postgres | yes |
| Thank repeat reporter | httpRequest | yes |
| Read the message | httpRequest | yes |
| Find links | httpRequest | yes |
| Find attachments | httpRequest | yes |
| Find clicks | httpRequest | yes |
| Wait for evidence | merge | no |
| Choose lookups | code | no |
| One per lookup | splitOut | no |
| Check reputation | httpRequest | yes |
| One per domain | splitOut | no |
| Look up domain age | httpRequest | yes |
| Judge wording request | httpRequest | yes |
| Judge wording | code | no |
| Wait for checks | merge | no |
| Build input | code | no |
| Weigh the evidence | code (logic.js) | no |
| Route by verdict | switch | no |
| Ask analyst to remove | slack | yes |
| Approved? | if | no |
| Copies to remove? | if | no |
| Remove the copies | httpRequest | yes |
| Anyone clicked? | if | no |
| One per clicker | code | no |
| Sign out clicker | httpRequest | yes |
| Open ticket | jira | yes |
| Record case | postgres | yes |
| Answer the reporter | httpRequest | yes |
| Escalate missing message | slack | yes |
| Ticket missing message | jira | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `DATABASE_URL`, `GRAPH_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `VIRUSTOTAL_API_KEY` in the environment.
Optional settings: `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `NEW_DOMAIN_DAYS`, `OWN_DOMAINS`, `SIMULATION_DOMAINS`, `SLACK_CHANNEL`, `SOC_MAILBOX`, `TRUSTED_DOMAINS`, `VT_HARD_COUNT`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/security-it/phishing-report-triage/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin phishing-report-triage -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/phishing-report-triage` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Take the report | Webhooks | Webhooks by Zapier |
| Find every copy | HTTP | Webhooks by Zapier |
| Skip settled campaigns | Postgres and Router | PostgreSQL and Filter |
| Collect links, files and clicks | HTTP | Webhooks by Zapier |
| Check reputation and age | HTTP | Webhooks by Zapier |
| Judge the wording | Anthropic Claude | AI by Zapier |
| Weigh the evidence | HTTP to serve.py | Webhooks to serve.py |
| Approve containment | Slack | Slack |
| Contain | HTTP | Webhooks by Zapier |
| Ticket, answer and record | Jira, Postgres, HTTP | Jira, PostgreSQL, Webhooks |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The report is faster than the mail logs | The message is not found. A ticket and a Slack message ask for a manual check |
| Claude is down or refuses | A report that would otherwise be clean goes to an analyst |
| VirusTotal does not know a file or rate limits | That lookup adds no points and does not stop the run |
| Nobody answers the approval | The mail stays in place. Set a time limit on the Slack node and escalate |
| The remediation call fails | The run stops with an error before the case is recorded, so the report can be replayed |

**Running it twice.** A campaign is keyed by sender and subject. Once removed or closed it is only counted for 7 days. Soft delete and session revocation are safe to repeat.

**Security and privacy.** The message is untrusted: Claude is told to treat it as data, has no tools, and cannot remove anything. The reporter and message ID are validated before they are placed in KQL. The subject and body are sent to the Claude API, and domains and file hashes (never files or URLs) to VirusTotal and RDAP.

**Limits.** Needs Defender for Office 365 Plan 2. The remediation call is a Graph beta API. The campaign match is exact sender and subject, so a campaign that varies either is split. It does not open links or detonate files. The lookalike test is a simple character check, not a full homoglyph list. Clickers are signed out but passwords are not reset.

## Measure it

- Minutes from report to removal
- Share of reports closed without an analyst
- Clickers per campaign
- Verdicts an analyst overturns

## Sources

- [Microsoft Community Hub: automating phishing email triage](https://techcommunity.microsoft.com/blog/SecurityCopilotBlog/automating-phishing-email-triage-with-microsoft-security-copilot/4416559). How reports are triaged by hand and why it is slow.
- [Microsoft Graph: security runHuntingQuery](https://learn.microsoft.com/en-us/graph/api/security-security-runhuntingquery). Query and response format.
- [Microsoft Graph: analyzedEmail remediate (beta)](https://learn.microsoft.com/en-us/graph/api/security-analyzedemail-remediate?view=graph-rest-beta). Soft delete request body and permission.
- [VirusTotal API v3: domain report](https://docs.virustotal.com/reference/domain-info). Lookup URL and key header.
- [About RDAP.org](https://about.rdap.org/). Domain registration lookups and rate limit.
