# Certificate expiry reminders that protect the roster

Reminds people at 90, 60, 30, 14 and 7 days, has new uploads verified and, with approval, marks shifts that nobody is certified to work.

![Flow of Certificate expiry reminders that protect the roster: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** compliance, certifications, roster, hr, safety

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/certification-expiry-reminder/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin certification-expiry-reminder` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Licences and safety cards expire on different dates for different people. A calendar reminder says a card is expiring, but not that its holder is rostered to drive the forklift next week, and an uploaded renewal is often taken as proof before anyone has checked it.

**Who it helps:** Compliance officers, Shift leads, Operations managers in warehousing, care and construction.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody filters a spreadsheet for dates now and then | Every record is checked each morning |
| The same warning repeats until it is ignored | Each stage is sent once and only the most urgent |
| An uploaded scan counts as renewed | It counts after a person has verified it |
| Rostered shifts are not compared with expiry dates | Uncovered shifts are listed for compliance to block |

## How it works

**Trigger.** Every morning at 06:00.

1. **Daily schedule** (trigger). Runs before the first shift.
2. **Read the records** (fetch). People, requirements, certificates, roster and what was already sent.
3. **Check certificates** (logic). Picks the newest verified certificate, the stage and the uncovered shifts.
4. **Remind** (action). Emails holders and tells shift leads.
5. **Verify uploads** (action). Opens a task to check each new certificate with its issuer.
6. **Approve blocks** (human). Compliance sees the uncovered shifts and decides.
7. **Block and find cover** (action). Records blocked shifts and asks rostering for cover.
8. **Remember** (store). Logs each message so it is sent once.

### Decision rules

- A certificate is valid through its expiry date. Only a verified one counts, and the latest verified one wins.
- Stages are 90, 60, 30, 14 and 7 days and expired. Each is sent once per certificate and date, and only the current one.
- Shift leads are told from 30 days out. A newer unverified upload stops reminders until expiry, but not after it.
- A shift is uncovered when it falls after expiry plus any grace days, or when there is no verified certificate at all.
- Shifts are blocked only after a person approves. Without an answer the leads are alerted and it is asked again tomorrow.
- A required certificate with no verified record, or an unreadable date, is reported.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `people` | array | People tab | yes | role, email, leadName |
| `requirements` | array of {role, type, graceDays, blocksShifts} | Requirements tab | yes | role * applies to everyone |
| `certificates` | array | Certificates tab | yes | expires as YYYY-MM-DD, verified yes or no |
| `shifts` | array of {shiftId, employeeId, date, requires} | Shifts tab | no |  |
| `sent and blocks` | array | Sent and Blocks tabs | no | Memory of earlier runs |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `notices` | array | Email to the holder |  |
| `leadAlerts` | array | Slack shift leads | From 30 days out |
| `verify` | array | Jira |  |
| `blockShifts` | array | Compliance approval, then the Blocks tab |  |
| `missing and problems` | array | Compliance |  |

### Example

Thirty days, an expired driver and a new upload.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T06:00:00.000Z",
  "today": "2026-12-29",
  "people": [
    {
      "employeeId": "E1",
      "name": "Jo Park",
      "email": "jo@example.com",
      "role": "driver",
      "leadName": "Rosa Kim"
    },
    {
      "employeeId": "E2",
      "name": "Max Roy",
      "email": "max@example.com",
      "role": "driver",
      "leadName": "Rosa Kim"
    },
    {
      "employeeId": "E3",
      "name": "Ida Voss",
      "email": "ida@example.com",
      "role": "driver",
      "leadName": "Rosa Kim"
    }
  ],
  "requirements": [
    {
      "role": "driver",
      "type": "Forklift",
      "graceDays": 0,
      "blocksShifts": true
    }
  ],
  "certificates": [
    {
      "certId": "C1",
      "employeeId": "E1",
      "type": "Forklift",
      "expires": "2027-01-28",
      "verified": true,
      "evidence": ""
    },
    {
      "certId": "C2",
      "employeeId": "E2",
      "type": "Forklift",
      "expires": "2026-12-20",
      "verified": true,
      "evidence": ""
    },
    {
      "certId": "C3",
      "employeeId": "E3",
      "type": "Forklift",
      "expires": "2027-06-30",
      "verified": true,
      "evidence": ""
    },
    {
      "certId": "C4",
      "employeeId": "E3",
      "type": "Forklift",
      "expires": "2030-06-30",
      "verified": false,
      "evidence": "https://files.example.com/ida-forklift.pdf"
    }
  ],
  "shifts": [
    {
... 24 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "work",
  "today": "2026-12-29",
  "notices": [
    {
      "email": "jo@example.com",
      "name": "Jo Park",
      "type": "Forklift",
      "stage": "30",
      "daysLeft": 30,
      "expires": "2027-01-28",
      "subject": "Your Forklift expires in 30 day(s)",
      "text": "Hello Jo Park,\n\nYour Forklift expires on 2027-01-28, in 30 day(s).\nPlease book the renewal and upload the new certificate. It counts once somebody has checked it."
    },
    {
      "email": "max@example.com",
      "name": "Max Roy",
      "type": "Forklift",
      "stage": "expired",
      "daysLeft": -9,
      "expires": "2026-12-20",
      "subject": "Your Forklift has expired",
      "text": "Hello Max Roy,\n\nYour Forklift expired on 2026-12-20.\nPlease book the renewal and upload the new certificate. It counts once somebody has checked it."
    }
  ],
  "verify": [
    {
      "certId": "C4",
      "name": "Ida Voss",
      "type": "Forklift",
      "expires": "2030-06-30",
      "evidence": "https://files.example.com/ida-forklift.pdf"
    }
  ],
  "blockShifts": [
    {
      "shiftId": "S1",
      "date": "2026-12-30",
      "employeeId": "E2",
      "name": "Max Roy",
      "type": "Forklift"
    },
    {
      "shiftId": "S3",
      "date": "2027-01-29",
      "employeeId": "E1",
      "name": "Jo Park",
      "type": "Forklift"
    }
  ],
... 24 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with tabs People (employeeId, name, email, role, leadName), Requirements (role, type, graceDays, blocksShifts), Certificates (certId, employeeId, type, expires, verified, evidence), Shifts (shiftId, employeeId, date, requires), Sent (date, key) and Blocks (shiftId, date, employeeId, type, blockedOn).
2. Write dates as text, YYYY-MM-DD.
3. Set channels and the Jira project in Settings and connect Google Sheets, Gmail, Slack and Jira.
4. Make your rostering step skip shifts listed in Blocks.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Read people | googleSheets | yes |
| Read requirements | googleSheets | yes |
| Read certificates | googleSheets | yes |
| Read roster | googleSheets | yes |
| Read sent reminders | googleSheets | yes |
| Read shift blocks | googleSheets | yes |
| Wait for reads | merge | no |
| Build input | code | no |
| Check certificates | code (logic.js) | no |
| One email per notice | splitOut | no |
| Email the holder | gmail | yes |
| Leads to tell? | if | no |
| Tell shift leads | slack | yes |
| One task per upload | splitOut | no |
| Open verification task | jira | yes |
| Records to fix? | if | no |
| Report record gaps | slack | yes |
| Uncovered shifts? | if | no |
| Ask compliance to block | slack | yes |
| Block approved? | if | no |
| Blocked shift rows | code | no |
| Record blocks | googleSheets | yes |
| Ask rostering for cover | slack | yes |
| Escalate open shifts | slack | yes |
| One row per reminder | splitOut | no |
| Append sent log | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `COMPLIANCE_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LEAD_CHANNEL`, `LEAD_FROM_DAYS`, `ROSTER_CHANNEL`, `SHEET_ID`.

```bash
python3 automations/people-hr/certification-expiry-reminder/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin certification-expiry-reminder -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/certification-expiry-reminder` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Daily schedule | Scheduler | Schedule by Zapier |
| Read the records | Google Sheets | Google Sheets |
| Check certificates | HTTP to serve.py | Webhooks to serve.py |
| Remind | Gmail and Slack | Gmail and Slack |
| Verify uploads | Jira | Jira |
| Approve blocks | Slack | Slack |
| Block and find cover | Google Sheets and Slack | Google Sheets and Slack |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The job does not run for some days | The next run sends only the current stage |
| Nobody answers the block request | Shift leads get the list and it returns the next morning |
| An issuer revokes a certificate early | Not detected. Set verified to no, which blocks the shifts on the next run |
| The sheet write fails after sending | The reminder is sent again next run, which is safer than not at all |

**Running it twice.** Every message has a key from the certificate, its expiry date and the stage. A renewed certificate has a new date and starts over. Blocked shifts are not asked about twice.

**Security and privacy.** Certificate numbers and evidence links are personal data. Email goes to the holder; Slack messages carry names, types and dates only.

**Limits.** The roster block is a row in a sheet that your rostering process has to read; the flow does not edit a scheduling system. It does not check registers with issuers. Which certificates are required, and whether a grace period exists, is for you to decide from the law that applies. As one example, OSHA requires forklift operator evaluation at least every three years, which is not the same as a card's printed date.

## Measure it

- Shifts found without cover
- Days before expiry that renewals are verified
- Lapsed certificates per month

## Sources

- [OSHA 1910.178, powered industrial trucks](https://www.osha.gov/laws-regs/regulations/standardnumber/1910/1910.178). Operator evaluation at least once every three years.
- [n8n template 3493: SSL expiry monitor with a sheet](https://n8n.io/workflows/3493). The usual shape of expiry alerts: read dates from a sheet and notify.
