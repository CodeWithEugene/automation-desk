# SaaS spend audit

Compares card payments, contracts, sign-ins and staff accounts once a month, and reports unused seats, overlapping tools, cancelled tools that still charge, unknown tools and notice dates.

![Flow of SaaS spend audit: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** saas, spend-management, ramp, google-workspace, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/saas-spend-audit/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin saas-spend-audit` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Software is bought by many people on many cards. The facts needed to cut the bill sit in four places: the card statement, the contract list, the sign-in log and the staff directory. Somebody joins them in a spreadsheet once a year, often after the largest contract has already renewed. Merchant names on statements rarely match product names, which is where most of the hours go.

**Who it helps:** Finance managers, IT managers without a SaaS management tool, Operations leads in growing companies.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Merchant names are decoded by hand | Claude matches new names to the contract register, and a name it cannot place goes to a person |
| Licences are renewed for people who never sign in | Paid seats are compared with the people who signed in during the last 90 days |
| Notice dates are found after they have passed | Owners get an email up to 60 days before the last day to give notice |
| Cancelled tools keep charging a forgotten card | Every payment after the cancellation date is reported |

## How it works

**Trigger.** On the first day of each month at 06:00.

1. **Start the month** (trigger). Runs on the first day of the month.
2. **Collect the facts** (fetch). Reads the register, 12 months of card payments, 90 days of sign-ins and all active accounts.
3. **Name the merchants** (ai). Matches merchant names that are not in the Merchants tab to a vendor in the register.
4. **Audit subscriptions** (logic). Checks each match, then looks for eight kinds of findings and drops those reported in the last 90 days.
5. **Report** (action). Posts all new findings with their yearly value, and says which checks could not run.
6. **Email owners** (action). Sends each owner one email about their own subscriptions.
7. **Decide on savings** (human). The budget owner approves or refuses the list of savings.
8. **Open tasks** (action). Creates one task per approved saving, and one for merchants nobody could name.
9. **Remember** (store). Saves findings and confirmed merchant names.

### Decision rules

- Unused seats: at least 30% of paid seats had no sign-in for 90 days, and the unused part costs 500 or more a year. No sign-in at all is reported as idle.
- Overlap: two or more active tools with the same function. The one with the most users stays, and the cost of the others is the possible saving.
- Over contract: cards paid more than 120% of the yearly cost in the register within 12 months.
- Notice: the last day to give notice is within 60 days, or has passed while the renewal is still ahead.
- Any payment dated after the cancellation date is reported, whatever the amount.
- Unlisted: a software product that is not in the register was paid 500 or more in 12 months. The report names the card holders.
- A subscription whose owner has no active Google account has no owner.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `subscriptions` | array of {vendor, function, owner, seats, yearlyCost, renewalDate, noticeDays, signIn, status, cancelledOn} | Subscriptions tab | yes | signIn is the app name as Google shows it |
| `charges` | array of {merchant, amount, date, holder} | Ramp card payments | yes | 12 months, limited to software merchant codes and names already in the Merchants tab |
| `merchants` | array of {merchant, vendor} | Merchants tab | no | A dash as vendor means it is not software |
| `logins` | array of {app, user} | Google Workspace SAML log | yes |  |
| `people` | array of email addresses | Google Workspace directory | yes |  |
| `earlier` | array of {key, reportedOn} | Findings tab | no |  |
| `guesses` | array of {merchant, kind, vendor} | Claude | no |  |
| `claudeError` | text or null | Claude | no |  |
| `settings` | object | Settings | yes | 90 days of sign-ins, 30% unused, 500 minimum saving, 20% over contract, 60 days notice, 90 days before a repeat |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `findings` | array of {key, kind, subject, owner, saving, text, reportedOn} | Slack report and Findings tab |  |
| `emails` | array of {to, subject, body} | Subscription owners |  |
| `proposals` | array of findings with a saving | Slack approval and Asana |  |
| `learned` | array of {merchant, vendor, source, addedOn} | Merchants tab |  |
| `unclear` | array of {merchant, paid} | Asana task |  |
| `problems` | array of text | Slack report |  |

### Example

a month with every kind of finding.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-01T06:00:00.000Z",
  "today": "2026-12-01",
  "currency": "USD",
  "charges": [
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-04-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-05-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-06-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-07-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-08-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-09-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "DESKLY* HELPDESK INC",
      "amount": 1100.0,
      "date": "2026-10-05",
      "holder": "Mia Reyes"
    },
    {
      "merchant": "OLDMAILER.COM",
      "amount": 200.0,
      "date": "2026-08-15",
      "holder": "Tom Beck"
    },
    {
      "merchant": "OLDMAILER.COM",
      "amount": 200.0,
      "date": "2026-09-15",
      "holder": "Tom Beck"
    },
    {
      "merchant": "OLDMAILER.COM",
      "amount": 200.0,
      "date": "2026-10-15",
      "holder": "Tom Beck"
    },
    {
      "merchant": "SKETCHLY.IO",
      "amount": 450.0,
      "date": "2026-10-02",
      "holder": "Tom Beck"
... 154 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "report",
  "findings": [
    {
      "key": "unused:Taskboard Pro",
      "kind": "unused",
      "subject": "Taskboard Pro",
      "owner": "mia@example.com",
      "saving": 7200,
      "text": "Taskboard Pro: 4 of 10 seats were used in 90 days",
      "reportedOn": "2026-12-01"
    },
    {
      "key": "duplicate:project management",
      "kind": "duplicate",
      "subject": "project management",
      "owner": "",
      "saving": 3000,
      "text": "2 tools for project management: Taskboard Pro (4 users, USD 12,000), PlanIt (1 users, USD 3,000)",
      "reportedOn": "2026-12-01"
    },
    {
      "key": "unused:PlanIt",
      "kind": "unused",
      "subject": "PlanIt",
      "owner": "",
      "saving": 2850,
      "text": "PlanIt: 1 of 20 seats were used in 90 days",
      "reportedOn": "2026-12-01"
    },
    {
      "key": "overspend:Deskly",
      "kind": "overspend",
      "subject": "Deskly",
      "owner": "mia@example.com",
      "saving": 1700,
      "text": "Deskly: cards paid USD 7,700 in 12 months, the contract says USD 6,000",
      "reportedOn": "2026-12-01"
    },
    {
      "key": "zombie:OldMailer",
      "kind": "zombie",
      "subject": "OldMailer",
      "owner": "",
      "saving": 400,
      "text": "OldMailer was cancelled on 2026-08-31 but charged 2 time(s) since, USD 400 in total",
      "reportedOn": "2026-12-01"
    },
    {
      "key": "renewal:Taskboard Pro:2027-02-15",
... 84 more lines in cases.json
```

</details>

## The AI step

Matches merchant names on card statements to vendors in the register.

**Guardrail:** The answer must fit a schema, and a match to the register counts only if that vendor is there. New products are only reported, never stored. Uncertain names go to a person.

## Set it up

1. Create a sheet with dates as plain text. Subscriptions: vendor, function, owner, seats, yearlyCost, renewalDate, noticeDays, signIn, status, cancelledOn. Merchants: merchant, vendor, source, addedOn. Findings: key, kind, subject, owner, saving, text, reportedOn.
2. Use the same word for tools that do the same job in the function column. The overlap check depends on it.
3. Create a Google OAuth credential with the scopes admin.reports.audit.readonly and admin.directory.user.readonly, authorised by an administrator.
4. Create a Ramp developer app with the scope transactions:read.
5. Connect Slack, Gmail, Asana and Anthropic, and set the IDs in Settings.
6. Read the first report with IT before owners get emails. Turn off the Email the owner node until then.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| First of the month | scheduleTrigger | no |
| Settings | set | no |
| Read subscriptions | googleSheets | yes |
| Read merchant names | googleSheets | yes |
| Read earlier findings | googleSheets | yes |
| List card payments | httpRequest | yes |
| List Google sign-ins | httpRequest | yes |
| List active people | httpRequest | yes |
| Wait for all sources | merge | no |
| Tidy the data | code | no |
| Unknown merchants? | if | no |
| Name the merchants request | httpRequest | yes |
| Name the merchants | code | no |
| Build input | code | no |
| Audit subscriptions | code (logic.js) | no |
| Anything to report? | if | no |
| Post clean note | slack | yes |
| Post report | slack | yes |
| One row per finding | splitOut | no |
| Save findings | googleSheets | yes |
| One row per merchant | splitOut | no |
| Save merchant names | googleSheets | yes |
| Merchants left over? | if | no |
| Ask finance to name them | asana | yes |
| One email per owner | splitOut | no |
| Email the owner | gmail | yes |
| Savings to decide? | if | no |
| Ask the budget owner | slack | yes |
| Approved? | if | no |
| Load proposals | code | no |
| Open savings task | asana | yes |
| Note the refusal | slack | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `ASANA_ACCESS_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `GOOGLE_ADMIN_TOKEN`, `RAMP_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ASANA_PROJECT`, `ASANA_WORKSPACE`, `CURRENCY`, `LOGIN_DAYS`, `MIN_SAVING`, `OVERSPEND_PCT`, `RENEWAL_DAYS`, `REPEAT_DAYS`, `SHEET_ID`, `SLACK_CHANNEL`, `SOFTWARE_CODES`, `UNUSED_PCT`.

```bash
python3 automations/finance-accounting/saas-spend-audit/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin saas-spend-audit -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/saas-spend-audit` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Start the month | Scheduler | Schedule by Zapier |
| Collect the facts | Google Sheets, HTTP to Ramp and Google | Google Sheets, Webhooks to Ramp and Google |
| Name the merchants | Anthropic Claude | Anthropic (Claude) |
| Audit subscriptions | HTTP to serve.py | Webhooks to serve.py |
| Report | Slack | Slack |
| Email owners | Gmail | Gmail |
| Decide on savings | Slack | Slack |
| Open tasks | Asana | Asana |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude is down or refuses | The audit runs without new names. All unnamed merchants go to finance as a task and the report says why |
| Claude names a vendor that does not exist in the register | A match counts only if the register has that vendor. Otherwise a person names the merchant |
| Google returns no sign-ins | Seat checks are skipped and the report says so. Nobody is told that a tool is unused |
| People sign in with a password instead of Google | The tool looks idle. The text says that nobody signed in through Google, and a person decides |
| One source cannot be read | Three tries and then the run fails before any message is sent |

**Running it twice.** Findings have a key such as unused:Vendor and are not repeated for 90 days. A renewal key includes its date. The Findings tab is written last in Python and Rust, so a crashed run is repeated in full and can send a message twice.

**Security and privacy.** Sign-in data is personal data. The report shows only counts, but tell staff that it is used. Use read-only scopes for the Google log and directory and a Ramp token that can only read transactions. Claude sees merchant and vendor names, never people or amounts.

**Limits.** Seat checks work only for apps that use Google SAML sign-in. Card payments cover Ramp only, so tools paid by invoice show no overspending. Savings can overlap when a tool is both unused and a duplicate. The merchant codes catch common software sellers, not all. All thresholds are starting values.

## Measure it

- Yearly value of approved savings
- Share of seats used
- Renewals decided before the notice date
- Merchants named without a person

## Sources

- [Torii: How to find duplicate SaaS subscriptions](https://www.toriihq.com/articles/find-duplicate-saas-subscriptions). The manual method this automates, with the 90 days, 30%, 20% and 60 days used as starting values.
- [Google: SAML log events](https://developers.google.com/workspace/admin/reports/v1/appendix/activity/saml). The login_success event and its application_name.
- [Ramp: Pagination](https://docs.ramp.com/llms-guides/pagination.txt). How to follow page.next for transactions.
