# Expense report check against policy, receipts and earlier claims

Checks every line of an expense report when it is submitted, returns simple mistakes to the employee, sends doubts to finance, and gives the manager one clear question.

![Flow of Expense report check against policy, receipts and earlier claims: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** expenses, receipts, ocr, claude, policy

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/expense-policy-check/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin expense-policy-check` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Managers approve expense reports without opening the receipts, because opening them takes longer than the money seems worth. Finance finds the problems weeks later. The hotel was over the limit. Two people claimed the same dinner. The taxi was split into three claims so that no receipt was needed. Typing a rule into a form does not help much, because the difficult checks need other data: what the receipt really says, what a night in that city costs, the exchange rate on the day, and what everybody else has claimed.

**Who it helps:** Finance teams, Managers who approve expenses, Companies that reimburse staff through payroll.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A clerk opens each receipt and compares it with the claim | Receipts are read, and the total counts only when the words that prove it are found in the receipt text |
| An employee waits a week to hear that guest names are missing | Simple mistakes go back at once, all in one email |
| One hotel limit for every city | US hotel nights are compared with the GSA rate for that city and month |
| Nobody can see that a colleague claimed the same dinner | Every line is compared with the claims of all employees |

## How it works

**Trigger.** The expense form or tool posts a report with a revision number. Each revision is handled once.

1. **Report submitted** (trigger). Checks the form fields and answers 400, 202 or duplicate.
2. **Collect rules and rates** (fetch). Reads people, policy, earlier claims, ECB rates and GSA lodging rates.
3. **Read receipt text** (fetch). Sends all receipt photos to Google Vision in one request.
4. **Extract receipt facts** (ai). Finds date, total, currency and items that policy excludes, each with the words that show it.
5. **Check against policy** (logic). Runs all checks on all lines, so the employee hears everything at once.
6. **Who acts first** (decision). Finance if there is a doubt, the employee if something must be corrected, otherwise the manager.
7. **Ask finance** (human). Shows matches and unread receipts. If finance clears them, the report continues to the employee or the manager.
8. **Ask manager** (human). One question with the exceptions and the reasons given for them.
9. **Queue for reimbursement** (store). Adds the approved total to the list that payroll pays from.
10. **Save the outcome** (store). Keeps the status and every finding, and emails the employee.

### Decision rules

- A receipt is needed from 75 in home currency, and always for categories marked so, such as lodging. This follows the US tax rule for travel expenses.
- Claims without a receipt at the same place on the same day are added up. If they reach 75 together, each needs a receipt.
- Lines older than 60 days at submission go to the manager as an exception. The IRS counts 60 days as a reasonable time to account for expenses.
- A US hotel night is compared with the GSA rate for the city and month, then with the state's standard rate. Elsewhere the policy limit applies.
- Limits are per claim, per night, per person at the table (guests plus the employee) or per day for all claims in the category.
- Over the limit with a reason goes to the manager. Over the limit without one goes back to the employee.
- The same merchant, date, amount and currency in another report, or twice in this one, goes to finance.
- Claiming more than the receipt shows, another currency, or a date more than 1 day off goes back to the employee. Hotel dates are not compared.
- Foreign amounts use the last ECB rate on or before the day of the expense, up to 7 days back.
- Someone who is their own manager, or is not in the People tab, needs finance first.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `report` | {id, revision, employee, submittedOn} | Webhook | yes |  |
| `lines` | array of {id, date, category, merchant, amount, currency, nights, guests, reason, hasReceipt, federalRate} | Webhook and GSA | yes | Up to 16 lines. federalRate is the GSA nightly rate, or null outside the US |
| `person` | {name, manager} or null | People tab | yes | The manager never comes from the form |
| `policy` | array of {category, limit, per, needsGuests, receiptAlways} | Policy tab | yes | per is claim, day, night or person |
| `history` | array of {reportId, employee, date, merchant, amount, currency} | Postgres | yes | Open and approved claims of everybody in the same period |
| `rates` | object of day to rates | Frankfurter (ECB rates) | yes |  |
| `receipts` | array of {lineId, text, read} | Google Vision and Claude | yes | read is null when the receipt could not be read |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `route` | finance, employee or manager | Routing | Who has to act first |
| `findings` | array of {lineId, level, text} | Postgres and messages |  |
| `lines and total` | array and number | Postgres and To pay tab | Amounts in the home currency |
| `fixCount` | number | Routing | Corrections still open after finance has cleared a doubt |
| `financeText, managerText and employeeText` | text | Slack and Gmail |  |

### Example

recorded run.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-16T14:20:00.000Z",
  "report": {
    "id": "EXP-2217",
    "revision": 1,
    "employee": "dana.reyes@example.com",
    "submittedOn": "2026-03-16"
  },
  "person": {
    "name": "Dana Reyes",
    "manager": "omar.haddad@example.com"
  },
  "lines": [
    {
      "id": "L1",
      "date": "2026-03-04",
      "category": "lodging",
      "merchant": "Harbor Hotel",
      "amount": 640,
      "currency": "USD",
      "nights": 2,
      "guests": [],
      "reason": "Conference hotel, all others were full",
      "hasReceipt": true,
      "federalRate": 291.0
    },
    {
      "id": "L2",
      "date": "2026-03-05",
      "category": "client meal",
      "merchant": "Harborside Grill",
      "amount": 186.4,
      "currency": "USD",
      "nights": 0,
      "guests": [
        "Lena Fox, Orbit Labs",
        "Raj Patel, Orbit Labs"
      ],
      "reason": "",
      "hasReceipt": true,
      "federalRate": null
    },
    {
      "id": "L3",
      "date": "2026-03-05",
      "category": "local transport",
      "merchant": "City Cab",
      "amount": 23.5,
      "currency": "USD",
      "nights": 0,
      "guests": [],
      "reason": "",
      "hasReceipt": false,
      "federalRate": null
    },
    {
      "id": "L4",
      "date": "2026-03-08",
      "category": "rail",
      "merchant": "Rail Europe",
      "amount": 84.71,
      "currency": "EUR",
      "nights": 0,
      "guests": [],
      "reason": "",
      "hasReceipt": true,
      "federalRate": null
    }
  ],
  "policy": [
... 107 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "route": "manager",
  "total": 947.83,
  "findings": [
    {
      "lineId": "L1",
      "level": "manager",
      "text": "Harbor Hotel, 2026-03-04, USD 640.00: USD 640.00 is USD 58.00 over the GSA limit of USD 582.00. Reason given: Conference hotel, all others were full"
    }
  ],
  "fixCount": 0,
  "lines": [
    {
      "id": "L1",
      "date": "2026-03-04",
      "merchant": "Harbor Hotel",
      "category": "lodging",
      "amount": 640,
      "currency": "USD",
      "home": 640
    },
    {
      "id": "L2",
      "date": "2026-03-05",
      "merchant": "Harborside Grill",
      "category": "client meal",
      "amount": 186.4,
      "currency": "USD",
      "home": 186.4
    },
    {
      "id": "L3",
      "date": "2026-03-05",
      "merchant": "City Cab",
      "category": "local transport",
      "amount": 23.5,
      "currency": "USD",
      "home": 23.5
    },
    {
      "id": "L4",
      "date": "2026-03-08",
      "merchant": "Rail Europe",
      "category": "rail",
      "amount": 84.71,
      "currency": "EUR",
      "home": 97.93
    }
  ],
  "financeText": "",
... 3 more lines in cases.json
```

</details>

## The AI step

Finds the date, total, currency and excluded items in the text of each receipt.

**Guardrail:** A total counts only if the quoted words are in the receipt text and contain exactly that figure. Excluded items need a quote that is there too. Anything else goes to finance, and a person approves every payment.

## Set it up

1. Create the tables: CREATE TABLE expense_reports (report_id text, revision int, employee text NOT NULL, status text NOT NULL, findings jsonb, received_at timestamptz NOT NULL, decided_at timestamptz, PRIMARY KEY (report_id, revision)); CREATE TABLE expense_lines (report_id text, revision int, line_id text, spent_on date NOT NULL, merchant text NOT NULL, category text, amount numeric NOT NULL, currency text NOT NULL, home_amount numeric, PRIMARY KEY (report_id, revision, line_id)).
2. Create a Google Sheet with three tabs. People: email, name, manager. Policy: category, limit, per, needsGuests, receiptAlways. To pay: reportId, employee, total, currency, approvedAt.
3. Get a free GSA key at open.gsa.gov (header x-api-key) and a Google Vision key (header x-goog-api-key). Restrict the Vision key to that API.
4. Send from your form: reportId, revision, employee and lines with date, category, merchant, amount, currency, city, state, nights, guests, reason and receiptUrl. Set a secret header on the webhook.
5. Set receiptStore to the start of your own receipt links, and connect Google Sheets, Postgres, Slack, Gmail and Anthropic.
6. Run last month's reports through it first, and adjust the limits until the findings match your own judgement.
7. Check that the GSA answer has a row with City 'Standard Rate' for the states you travel to. GSA's documentation does not promise one for every state, and without it a city that is not listed is checked against the policy limit.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Report submitted | webhook | yes |
| Settings | set | no |
| Check report | code | no |
| Complete? | if | no |
| Answer incomplete | respondToWebhook | no |
| Claim report | postgres | yes |
| New revision? | if | no |
| Answer duplicate | respondToWebhook | no |
| Answer accepted | respondToWebhook | no |
| Read people | googleSheets | yes |
| Read policy | googleSheets | yes |
| Read earlier claims | postgres | yes |
| Read ECB rates | httpRequest | yes |
| Read GSA lodging rates | httpRequest | yes |
| Wait for context | merge | no |
| List receipts | code | no |
| Any receipts? | if | no |
| Read receipt text | httpRequest | yes |
| Pair text with lines | code | no |
| Extract receipt facts request | httpRequest | yes |
| Extract receipt facts | code | no |
| Build input | code | no |
| Check against policy | code (logic.js) | no |
| Remember claim lines | postgres | yes |
| Start of routing | code | no |
| Who acts first | switch | no |
| Ask finance | slack | yes |
| Tell employee it is in review | gmail | yes |
| In order? | if | no |
| Anything to correct? | if | no |
| Email corrections | gmail | yes |
| Save as returned | postgres | yes |
| Ask manager | slack | yes |
| Approved? | if | no |
| Queue for reimbursement | googleSheets | yes |
| Save as approved | postgres | yes |
| Email approval | gmail | yes |
| Save as refused | postgres | yes |
| Email refusal | gmail | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `GOOGLE_VISION_API_KEY`, `GSA_API_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `APPROVAL_CHANNEL`, `FINANCE_CHANNEL`, `HOME_CURRENCY`, `MAX_AGE_DAYS`, `RECEIPT_FROM`, `RECEIPT_STORE`, `RESTRICTED`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/finance-accounting/expense-policy-check/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin expense-policy-check -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/expense-policy-check` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Report submitted | Custom webhook | Catch Hook |
| Collect rules and rates | Google Sheets, PostgreSQL, HTTP | Google Sheets, PostgreSQL, Webhooks |
| Read receipt text | Google Cloud Vision | Webhooks by Zapier |
| Extract receipt facts | Anthropic Claude | Anthropic Claude |
| Check against policy | HTTP to serve.py | Webhooks to serve.py |
| Who acts first | Router | Paths |
| Ask finance | Slack | Slack |
| Ask manager | Slack | Slack |
| Queue for reimbursement | Google Sheets | Google Sheets |
| Save the outcome | PostgreSQL and Gmail | PostgreSQL and Gmail |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Google Vision or Claude does not answer | The receipts count as unread and finance is asked to read them. Nothing is approved by default |
| A receipt was made or altered with software | This flow cannot tell. It only compares the claim with what the picture says |
| Two colleagues did have the same meal at the same price | Finance clears the match, and the report goes on. The employee gets neutral words, not an accusation |
| Nobody answers in Slack | After 5 days it counts as no, and the employee is told how to send it again |
| The GSA or ECB service is down | The run fails with the report in state checking. Set an error workflow in n8n. The employee sends the next revision, or you run it again after 14 days |

**Running it twice.** Report and revision are the key. A second copy is answered as duplicate. A corrected report has a new revision, and its own earlier revisions are not counted as duplicates.

**Security and privacy.** Receipts are fetched only from your own receipt store, and that store must let Google read the image by link, so use links that expire. Receipt text goes to Google and Anthropic. Text on a receipt is treated as data, and it cannot approve anything. Slack shows names and spending, so keep both channels private.

**Limits.** One photo per line and 16 lines per report, the most that Vision takes in one request. PDF receipts must be converted first. GSA rates cover the contiguous US only and exclude hotel tax. The categories, limits and the 75 and 60 day values are examples of a US policy. Slack approvals are not tied to one person: anyone in the channel can press the button.

## Measure it

- Hours from submission to decision
- Share of reports returned to the employee
- Matches that finance confirmed
- Receipts that could not be read

## Sources

- [IRS Publication 463: travel, gift and car expenses](https://www.irs.gov/publications/p463). Receipts for lodging and for other expenses of 75 dollars or more, and 60 days to account for them.
- [ICAEW: telltale signs of expenses fraud](https://www.icaew.com/insights/viewpoints-on-the-news/2026/feb-2026/telltale-signs-of-expenses-fraud). Double claims, thin evidence and made-up receipts, and why claims should be compared with each other.
- [GSA per diem API](https://open.gsa.gov/api/perdiem/). Lodging rates by city, month and fiscal year.
- [Google Cloud Vision: images.annotate](https://docs.cloud.google.com/vision/docs/reference/rest/v1/images/annotate). Reads the receipt photos.
- [Google Cloud Vision quotas](https://docs.cloud.google.com/vision/quotas). 16 images per request.
- [n8n template: receipt scanning and analysis](https://n8n.io/workflows/7990). A popular simple version. It stores what the receipt says but does not compare it with a claim or a policy.
