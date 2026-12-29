# Vendor security risk review

Each week tiers vendors by what they can touch, finds missing or stale evidence, checks public signals, and routes each due vendor to a request, a chase, a risk decision or a clean record.

![Flow of Vendor security risk review: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** vendor-risk, third-party, compliance, procurement

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/vendor-risk-review/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin vendor-risk-review` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Vendor reviews live in a spreadsheet. SOC 2 reports expire without anyone noticing, small tools get the same questionnaire as the payroll system, requests are sent and forgotten, and nobody records who accepted a risk.

**Who it helps:** Security and compliance teams, IT managers, Procurement.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every vendor gets the same review | A tier from data, access and criticality sets evidence and cadence |
| Expired reports are found during an audit | Report age and bridge letters are checked weekly |
| Evidence requests go unanswered quietly | A vendor silent for 30 days gets a chase task |

## How it works

**Trigger.** Mondays at 07:00.

1. **Read register and log** (trigger). Weekly.
2. **Check from outside** (fetch). Exploited vulnerabilities, DMARC record and security.txt.
3. **Assess** (logic). Tier, gaps, findings and next action.
4. **Approve a request** (human). The owner reads the email before it goes to a vendor.
5. **Request evidence** (action). Sends the list of missing items.
6. **Chase** (action). Opens a task for a silent vendor.
7. **Accept high risk** (human). Security accepts for a year, or a remediation task opens.
8. **Log** (store). Every request and decision with its reasons.

### Decision rules

- Tier 1: personal or restricted data with production or admin access, or a critical supplier. Tier 2: any one of sensitive data, deep access, high criticality. Tier 3: internal data or limited access. Tier 4: not reviewed.
- Tiers 1 and 2 need an assurance report no older than 365 days, or a bridge letter dated within 90 days.
- Personal data needs a DPA. All reviewed tiers need MFA and encryption. Tier 1 needs an incident notification procedure.
- Each gap is 2 points; report exceptions 2; exploited vulnerabilities in 12 months 2; weak DMARC 1; no security.txt 1.
- High from 4 points for tier 1 and 6 for others; medium from 2.
- Tiers 1 and 2 are reviewed yearly, tier 3 every two years, and again when a new exploited vulnerability appears.
- A silent vendor is chased once after 30 days. A held request is offered again.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `vendors` | array | Vendors tab | yes | Domain, data class, access, criticality, assurance dates and questionnaire answers |
| `log` | array | Reviews tab | no | Requests and decisions so far |
| `kev` | array | CISA KEV | no | Matched on the kevName column |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `actions` | array | Slack, Gmail, Jira and the Reviews tab | request, chase, accept or clear |
| `summary` | text | Slack |  |

### Example

Four vendors: request, risk decision, clean re-review, and a tier 3 request.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-05T07:00:00.000Z",
  "vendors": [
    {
      "vendor": "Paylane",
      "domain": "paylane.example.com",
      "kevName": "",
      "contact": "security@paylane.example.com",
      "owner": "ann@example.com",
      "dataClass": "personal",
      "access": "production",
      "criticality": "high",
      "assurance": "",
      "periodEnd": "",
      "bridgeTo": "",
      "exceptions": "0",
      "dpa": "no",
      "mfa": "yes",
      "encryption": "yes",
      "incidentPlan": "yes",
      "dmarc": "enforced",
      "securityTxt": true
    },
    {
      "vendor": "Mailhub",
      "domain": "mailhub.example.com",
      "kevName": "Mailhub",
      "contact": "security@mailhub.example.com",
      "owner": "ann@example.com",
      "dataClass": "personal",
      "access": "production",
      "criticality": "high",
      "assurance": "SOC 2",
      "periodEnd": "2025-09-30",
      "bridgeTo": "",
      "exceptions": "2",
      "dpa": "yes",
      "mfa": "yes",
      "encryption": "yes",
      "incidentPlan": "yes",
      "dmarc": "weak",
      "securityTxt": true
    },
    {
      "vendor": "Chatdesk",
      "domain": "chatdesk.example.com",
      "kevName": "",
      "contact": "security@chatdesk.example.com",
      "owner": "ann@example.com",
      "dataClass": "personal",
      "access": "production",
      "criticality": "high",
      "assurance": "SOC 2",
      "periodEnd": "2025-09-30",
      "bridgeTo": "",
      "exceptions": "0",
      "dpa": "yes",
      "mfa": "yes",
      "encryption": "yes",
      "incidentPlan": "yes",
      "dmarc": "enforced",
      "securityTxt": true
    },
    {
      "vendor": "Docbox",
      "domain": "docbox.example.com",
      "kevName": "",
      "contact": "security@docbox.example.com",
      "owner": "ann@example.com",
      "dataClass": "internal",
... 29 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "actions": [
    {
      "action": "request",
      "vendor": "Paylane",
      "contact": "security@paylane.example.com",
      "tier": 1,
      "residual": "high",
      "detail": "missing a SOC 2 Type II or ISO 27001 report; missing a signed data processing agreement",
      "question": "Paylane (tier 1, residual high, owner ann@example.com) is missing evidence. Send this to security@paylane.example.com?\n\nHello,\n\nAs part of our annual security review of Paylane, please send us:\n- a SOC 2 Type II or ISO 27001 report\n- a signed data processing agreement\n\nA reply within 30 days is appreciated.\n\nThank you.",
      "subject": "Security review: evidence needed from Paylane",
      "text": "Hello,\n\nAs part of our annual security review of Paylane, please send us:\n- a SOC 2 Type II or ISO 27001 report\n- a signed data processing agreement\n\nA reply within 30 days is appreciated.\n\nThank you."
    },
    {
      "action": "accept",
      "vendor": "Mailhub",
      "contact": "security@mailhub.example.com",
      "tier": 1,
      "residual": "high",
      "detail": "2 exception(s) in the assurance report; 1 known exploited vulnerabilities in 12 months, latest CVE-2025-90001; DMARC is not enforced",
      "question": "Mailhub (tier 1, residual high, owner ann@example.com) has no missing evidence but stays high risk: 2 exception(s) in the assurance report; 1 known exploited vulnerabilities in 12 months, latest CVE-2025-90001; DMARC is not enforced. Accept the risk for a year?",
      "subject": "Reduce risk from Mailhub",
      "text": "Mailhub (tier 1, residual high, owner ann@example.com) was not accepted. Findings: 2 exception(s) in the assurance report; 1 known exploited vulnerabilities in 12 months, latest CVE-2025-90001; DMARC is not enforced."
    },
    {
      "action": "clear",
      "vendor": "Chatdesk",
      "contact": "security@chatdesk.example.com",
      "tier": 1,
      "residual": "low",
      "detail": "no gaps or findings",
      "question": "",
      "subject": "",
      "text": ""
    },
    {
      "action": "clear",
      "vendor": "Docbox",
      "contact": "security@docbox.example.com",
      "tier": 3,
      "residual": "low",
      "detail": "no gaps or findings",
      "question": "",
      "subject": "",
      "text": ""
    }
  ],
  "summary": "Vendor reviews: 1 need evidence, 0 to chase, 1 need a risk decision, 2 clean."
}
```

</details>

## Set it up

1. Create a Vendors tab with vendor, domain, kevName, contact, owner, dataClass (public, internal, personal, restricted), access (none, limited, production, admin), criticality, assurance, periodEnd, bridgeTo, exceptions, dpa, mfa, encryption, incidentPlan.
2. Create a Reviews tab with vendor, status, tier, residual, detail, at.
3. Keep dates as text in YYYY-MM-DD form.
4. Connect Google Sheets, Slack, Gmail and Jira.

### n8n

The workflow has 30 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Read vendor register | googleSheets | yes |
| Read review log | googleSheets | yes |
| Fetch exploited list | httpRequest | yes |
| Wait for the register | merge | no |
| List vendors | code | no |
| Any vendors? | if | no |
| One item per vendor | splitOut | no |
| Check DMARC record | httpRequest | yes |
| Check security contact | httpRequest | yes |
| Build input | code | no |
| Assess vendors | code (logic.js) | no |
| Anything due? | if | no |
| Post weekly summary | slack | yes |
| One item per action | splitOut | no |
| Route by action | switch | no |
| Ask owner to send request | slack | yes |
| Send approved? | if | no |
| Email vendor | gmail | yes |
| Log request | googleSheets | yes |
| Log request not sent | googleSheets | yes |
| Open chase task | jira | yes |
| Log chase | googleSheets | yes |
| Ask security to accept | slack | yes |
| Risk accepted? | if | no |
| Log acceptance | googleSheets | yes |
| Open remediation task | jira | yes |
| Log rejection | googleSheets | yes |
| Log clean review | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `RISK_CHANNEL`, `SHEET_ID`.

```bash
python3 automations/security-it/vendor-risk-review/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin vendor-risk-review -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/vendor-risk-review` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read register and log | Google Sheets | Google Sheets |
| Check from outside | HTTP | Webhooks by Zapier |
| Assess | HTTP to serve.py | Webhooks to serve.py |
| Approve a request | Slack | Slack |
| Request evidence | Gmail | Gmail |
| Chase | Jira | Jira |
| Accept high risk | Slack | Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The CISA list cannot be read | The review goes on and every finding says the list was not checked |
| A vendor site does not answer | security.txt counts as missing and DMARC as unknown |
| The register holds an internal or malformed domain | The vendor is left out and never probed. Fix the domain |
| Evidence arrives | Update the register; the next run sees the gap closed and records the result |

**Running it twice.** The review log decides what is due, so a second run in the same week only repeats actions that were not logged.

**Security and privacy.** Only public DNS and security.txt are fetched from vendor domains. Nothing is emailed to a vendor without a person.

**Limits.** The register answers are self-reported and report contents are not read. A KEV match means the vendor's products have had exploited flaws, not that your service was breached. Public signals are weak evidence.

## Measure it

- Tier 1 vendors with current evidence
- Days from request to evidence
- Accepted high risks
- Overdue reviews

## Sources

- [UpGuard: vendor tiering and inherent risk](https://www.upguard.com/blog/vendor-tiering-mapping-to-inherent-risk). How tiering and review cadence are commonly set.
- [NIST SP 800-161 Rev. 1](https://csrc.nist.gov/pubs/sp/800/161/r1/upd1/final). Supply chain risk management guidance.
- [CISA Known Exploited Vulnerabilities](https://www.cisa.gov/known-exploited-vulnerabilities-catalog). The catalogue matched by vendor name.
- [RFC 9116: security.txt](https://www.rfc-editor.org/rfc/rfc9116.html). Location and Contact field.
