# Resume evidence sheet for a human reviewer

Marks where each resume speaks to the published criteria, checks every quote, and leaves the decision to a person, with no score, ranking or rejection.

![Flow of Resume evidence sheet for a human reviewer: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** hiring, recruiting, claude, human-in-the-loop, fairness

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/resume-screening-assist/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin resume-screening-assist` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A recruiter opens dozens of resumes for one role and reads each one against the same few requirements. Popular screening templates answer this with a score out of ten. A score hides what it was based on, can lean on names, dates and schools, and invites people to stop reading below a line.

**Who it helps:** Recruiters, Hiring managers, Small talent teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A reader hunts through every resume for the same requirements | Each requirement comes with the sentence in the resume that speaks to it |
| An AI summary states experience that is not on the page | A quote must exist word for word in the resume and pass a second reading, or it is marked unverified |
| Names and birth dates sit beside the skills being judged | Contact lines, labelled personal details and the name are removed before the AI reads |
| Applications that nobody decides on are quietly forgotten | A hiring lead is told and the application stays open |

## How it works

**Trigger.** The careers form or ATS posts one application: ids, name, email, resume text and an opt-out flag. The same submission sent twice is logged as a duplicate.

1. **Receive the application** (trigger). Takes one application from the careers form or ATS.
2. **Skip repeats** (decision). Matches application id and submission time against the review log.
3. **Redact** (logic). Drops contact and labelled personal lines and masks the name, before any AI call.
4. **Gate the AI** (decision). No AI reading after an opt-out, without 14 days of public notice, for unreadable files or for text aimed at a screening tool.
5. **Extract evidence** (ai). Claude quotes the words that show each criterion.
6. **Check quotes** (ai). A second call sees only criteria and quotes and says whether each quote proves its claim.
7. **Verify in code** (logic). Rejects quotes that are short or absent from the resume and sets one state per criterion.
8. **Reviewer decides** (human). Sees the sheet in Slack and says whether to interview. Saying nothing changes nothing for the candidate.
9. **Follow through** (action). Opens a scheduling or manual-reading task, reminds the hiring lead and emails the candidate.
10. **Log** (store). Records advanced, held, manual, blocked or duplicate.

### Decision rules

- The output has no score, no rank and no reject value. Only a person can close an application, and this flow has no step that does.
- A met or partial finding counts only if its quote has at least 12 characters, appears in the resume text and passes the second reading. Otherwise it is unverified.
- A criterion with no answer from Claude is 'not checked', not 'not found'.
- If any required criterion is not fully shown, the reviewer is told to read the resume in full.
- Opt-out, under 14 days of notice, under 300 readable characters, text aimed at a screening tool, or a Claude failure gives a manual read with no AI sheet.
- A role that is unknown or has no written criteria is blocked and retried when the application is sent again.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `application` | object | Webhook | yes | Redacted resume text, its length, opt-out and injection flags |
| `role` | {jobId, title, noticePostedAt} or null | Roles tab | yes | noticePostedAt is the day the AI-use notice went public |
| `criteria` | array of {id, kind, text} | Criteria tab | yes | kind is must or nice. Write them before applications arrive |
| `findings` | array of {criterionId, finding, quote} | Claude | no | First reading |
| `verdicts` | array of {criterionId, supported} | Claude | no | Second reading of the quotes only |
| `settings` | object | Settings | yes | Shortest readable resume (300), shortest quote (12), notice period (14 days) |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | evidence, manual or blocked | Routing |  |
| `criteria` | array of {id, kind, text, state, quote, why} | Reviewer message | shown, partly shown, not found, unverified or not checked |
| `attention` | read in full or check the quotes | Reviewer message | How much reading is left, not how good the candidate is |
| `reasons` | array | Jira and Slack | Why there is no AI sheet |
| `ackText` | text | Gmail to the candidate | Says whether an AI tool was used |

### Example

Every required criterion is shown.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T08:00:00.000Z",
  "application": {
    "id": "APP-1042",
    "jobId": "BE-7",
    "submittedAt": "2026-12-28T09:15:00Z",
    "optOut": false,
    "textChars": 383,
    "injection": false,
    "removed": 2,
    "resumeText": "[name] [name]\nSummary\nBackend developer. [name] has built payment services in Python for six years.\nExperience\nDesigned and ran PostgreSQL databases for a billing platform handling monthly invoicing.\nLed the on-call rota for a team of four engineers and wrote the incident reviews.\nAdded structured logging and alerting to every service the team owned.\nEducation\nBSc Computer Science"
  },
  "role": {
    "jobId": "BE-7",
    "title": "Backend Engineer",
    "noticePostedAt": "2026-12-01"
  },
  "criteria": [
    {
      "id": "C1",
      "kind": "must",
      "text": "At least 3 years building backend services in Python"
    },
    {
      "id": "C2",
      "kind": "must",
      "text": "Has designed and run a relational database in production"
    },
    {
      "id": "C3",
      "kind": "nice",
      "text": "Has led people or an on-call rota"
    },
    {
      "id": "C4",
      "kind": "nice",
      "text": "Has worked with Kubernetes"
    }
  ],
  "findings": [
    {
      "criterionId": "C1",
      "finding": "met",
      "quote": "built payment services in Python for six years"
    },
    {
      "criterionId": "C2",
      "finding": "met",
      "quote": "Designed and ran PostgreSQL databases for a billing platform"
    },
    {
      "criterionId": "C3",
      "finding": "partial",
      "quote": "Led the on-call rota for a team of four engineers"
    },
    {
      "criterionId": "C4",
      "finding": "not_found",
      "quote": ""
    }
  ],
  "verdicts": [
    {
      "criterionId": "C1",
      "supported": true
    },
    {
      "criterionId": "C2",
      "supported": true
    },
... 12 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "evidence",
  "applicationId": "APP-1042",
  "jobId": "BE-7",
  "attention": "check the quotes",
  "criteria": [
    {
      "id": "C1",
      "kind": "must",
      "text": "At least 3 years building backend services in Python",
      "state": "shown",
      "quote": "built payment services in Python for six years",
      "why": ""
    },
    {
      "id": "C2",
      "kind": "must",
      "text": "Has designed and run a relational database in production",
      "state": "shown",
      "quote": "Designed and ran PostgreSQL databases for a billing platform",
      "why": ""
    },
    {
      "id": "C3",
      "kind": "nice",
      "text": "Has led people or an on-call rota",
      "state": "partly shown",
      "quote": "Led the on-call rota for a team of four engineers",
      "why": ""
    },
    {
      "id": "C4",
      "kind": "nice",
      "text": "Has worked with Kubernetes",
      "state": "not found",
      "quote": "",
      "why": ""
    }
  ],
  "mustNotShown": [],
  "reasons": [],
  "note": "Application APP-1042 for Backend Engineer. Suggested reading: check the quotes.\n- [shown] Required: At least 3 years building backend services in Python\n    \"built payment services in Python for six years\"\n- [shown] Required: Has designed and run a relational database in production\n    \"Designed and ran PostgreSQL databases for a billing platform\"\n- [partly shown] Nice to have: Has led people or an on-call rota\n    \"Led the on-call rota for a team of four engineers\"\n- [not found] Nice to have: Has worked with Kubernetes\n2 contact or personal line(s) were removed before the AI read the text.\nThis is not a score. \"not found\" means the text does not show it, not that the person lacks it. A person decides.",
  "ackText": "We received your application for Backend Engineer. A person will read it and make every decision.\n\nAn AI tool helped that person by marking where your resume speaks to the published criteria. It does not score, rank or reject. Reply to this email to ask for a review without it."
}
```

</details>

## The AI step

Claude finds and quotes resume text for each criterion, and a second call checks whether each quote proves it.

**Guardrail:** Every quote is checked in code against the resume. There is no score or recommendation field in either schema.

## Set it up

1. Create a Google Sheet with tabs Roles (jobId, title, noticePostedAt), Criteria (jobId, id, kind, text) and Reviews (loggedAt, applicationId, jobId, submittedAt, status, detail). Write dates as text, YYYY-MM-DD.
2. Publish a notice that an AI tool marks evidence, with a way to ask for a human-only review, and enter the date in Roles.
3. Point your careers form at the webhook with applicationId, jobId, name, email, resumeText, submittedAt and optOut.
4. Set the sheet ID, channels and Jira project in Settings, and connect Google Sheets, Slack, Gmail, Jira and Anthropic.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Application received | webhook | yes |
| Settings | set | no |
| Read open roles | googleSheets | yes |
| Read criteria | googleSheets | yes |
| Read review log | googleSheets | yes |
| Wait for reads | merge | no |
| Prepare application | code | no |
| Already handled? | if | no |
| Log duplicate | googleSheets | yes |
| Use AI? | if | no |
| Extract evidence request | httpRequest | yes |
| Extract evidence | code | no |
| Anything quoted? | if | no |
| List quotes | code | no |
| Check quotes request | httpRequest | yes |
| Check quotes | code | no |
| Build input | code | no |
| Evidence check | code (logic.js) | no |
| Route by status | switch | no |
| Ask reviewer | slack | yes |
| Advance? | if | no |
| Open scheduling task | jira | yes |
| Log advanced | googleSheets | yes |
| Remind hiring lead | slack | yes |
| Log held | googleSheets | yes |
| Open manual review | jira | yes |
| Post manual notice | slack | yes |
| Log manual | googleSheets | yes |
| Alert recruiting ops | slack | yes |
| Log blocked | googleSheets | yes |
| Can acknowledge? | if | no |
| Email acknowledgement | gmail | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LEAD_CHANNEL`, `MIN_NOTICE_DAYS`, `MIN_QUOTE_CHARS`, `MIN_RESUME_CHARS`, `RECRUITING_CHANNEL`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/people-hr/resume-screening-assist/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin resume-screening-assist -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/resume-screening-assist` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the application | Webhooks | Webhooks by Zapier |
| Skip repeats | Google Sheets and Filter | Google Sheets and Filter |
| Redact | Code | Code by Zapier |
| Gate the AI | Router | Paths |
| Extract evidence | Anthropic Claude | Anthropic |
| Check quotes | Anthropic Claude | Anthropic |
| Verify in code | HTTP to serve.py | Webhooks to serve.py |
| Reviewer decides | Slack | Slack |
| Follow through | Jira, Slack, Gmail | Jira, Slack, Gmail |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude refuses, times out or returns a cut-off answer | The application goes to a manual read with the reason |
| The resume is a scan with no text layer | Under 300 characters is routed to a person. Add OCR before the webhook if this is common |
| Redaction misses a personal detail in running text | The prompt tells Claude to ignore protected traits, but that is an instruction and not a guarantee. Audit a sample of the redacted texts |
| The reviewer never answers | After two days the hiring lead is told and the application is logged as held |

**Running it twice.** The pair of application id and submission time is logged once. A repeat is logged as duplicate and nothing else happens. Blocked entries are allowed to run again.

**Security and privacy.** Resumes are personal data. Only redacted text and the criteria go to the Anthropic API. The Slack channel and sheet need the same access limits as your ATS. The webhook needs a secret header. Set a retention period for the sheet and the Jira tasks.

**Limits.** This is a reading aid, not a legal assessment. Laws on automated hiring tools differ. New York City's Local Law 144 requires a bias audit and 10 business days of notice for the tools it covers; the EU AI Act lists recruitment AI as high risk. Ask counsel whether they apply, and do not rely on the 14-day default, which approximates 10 business days and ignores holidays. Name masking misses nicknames and names inside other words. Redaction works line by line in English. The flow does not parse files; it needs text.

## Measure it

- Time to first human decision
- Share of quotes marked unverified
- Share of applications read without AI
- Advance rate by group in a periodic audit done outside this flow

## Sources

- [NYC: Automated Employment Decision Tools (Local Law 144)](https://www.nyc.gov/site/dca/about/automated-employment-decision-tools.page). Bias audit and 10 business days of notice.
- [n8n template 5453: resume screening with Gemini](https://n8n.io/workflows/5453). A common approach today: extract personal details and score the candidate from 1 to 10.
- [Claude structured outputs](https://platform.claude.com/docs/en/build-with-claude/structured-outputs). output_config.format with a JSON schema.
