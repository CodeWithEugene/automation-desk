# Lead scoring with company enrichment

Scores every open HubSpot lead on fit and on recent interest, buys company data only when it is needed, and hands a lead to sales once both scores are high.

![Flow of Lead scoring with company enrichment: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** hubspot, lead-scoring, enrichment, people-data-labs

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/lead-scoring-enrichment/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin lead-scoring-enrichment` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Most lead scores add points and never take them away. A student who opened ten emails outranks a director who asked for a demo, and a lead that was keen in spring still looks hot in winter. Company data is often missing, and a missing value is quietly counted as a bad one. Reps stop trusting a number that nobody can explain, and go back to working from memory.

**Who it helps:** Sales development teams, Revenue operations, Marketing teams that pass leads to sales.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Reps research each lead by hand to see if it is worth a call | Company size, industry and country arrive on their own, and the task lists every point and its reason |
| Old activity keeps leads hot for months | Every signal loses half its value in 30 days and each lead is rescored daily |
| The same company is looked up and paid for again and again | Results are kept for 90 days, dead domains are filtered out for free, and a monthly limit caps the spend |
| A form flood fills the sales queue | More than five new handovers in one run wait for a person |

## How it works

**Trigger.** Every hour. Takes up to 50 leads that were never scored, and up to 50 whose score is more than a day old, oldest first.

1. **Pick leads** (trigger). Two searches find new leads and leads with an old score. Both are small, so a large database is worked through over the day.
2. **Check the mail server** (fetch). Asks Google's public DNS for each new company domain. A domain that cannot receive email is marked and never paid for.
3. **Enrich the company** (fetch). Asks People Data Labs for size, industry and country, within the monthly limit. The answer is kept for 90 days, also when there was no match.
4. **Score fit** (logic). Up to 35 points for size, 25 for industry, 20 for country and 20 for job title, as a percentage of what is known.
5. **Score interest** (logic). Meetings, replies, forms, visits and clicks count, and each fades with time.
6. **Write scores** (store). Saves both scores with the tier and the reasons on the contact in one request.
7. **Stop a flood** (human). If more than five leads become ready at once, revenue operations decides first. A refusal is remembered.
8. **Hand over** (action). Creates a HubSpot call task for the owner, posts the reasons in Slack and logs the handover.
9. **Ask for research** (action). Lists interested leads with too little company data once a month.

### Decision rules

- Fit is points earned divided by points possible for the facts that are known. With under 50 of 100 points known there is no fit score.
- Size gives 35 points inside your range, 17 from half the minimum to twice the maximum, and 0 beyond that.
- Interest adds a meeting (40), a sales email reply (35), a demo or pricing form (40, other forms 20), a visit (15) and a click (10). Each is halved every 30 days, and the sum stops at 100.
- Email opens are ignored, because mail programs load images without anyone reading.
- Ready means fit of 70 or more and interest of 50 or more. A lead that is already ready stays ready down to 60 and 40, so it does not flicker.
- Good fit without interest is nurture. Interest without fit is check. Neither is low.
- A bounced address, a domain without mail or a domain on the exclusion list is excluded whatever its points.
- The country a person states wins over the company data. The reasons show both when they differ.
- The same lead is handed over at most once in 30 days.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `leads` | array of {id, email, domain, freeMail, name, company, jobTitle, country, ownerId, optedOut, bounced, previousTier and five activity dates} | HubSpot | yes | Missing values are null, never zero |
| `companies` | array of {domain, status, employees, industry, country} | Companies tab and People Data Labs | yes | status is found, not found or no mail |
| `history` | array of {contactId, outcome, loggedAt} | History tab | yes | Earlier handovers, refusals and research requests |
| `failures` | array of {domain, status} | People Data Labs | yes | Lookups that failed, for example because the credit ran out |
| `settings` | object | Settings | yes | Your ideal customer, the two lines, the half-life and the limits |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `updates` | array | HubSpot | Fit, interest, tier, reasons and time for every lead |
| `counts` | object | Run history | Leads per tier |
| `handoffs` | array | HubSpot tasks, Slack and History tab | Ready leads that were not handed over in the last 30 days |
| `hold and holdMessage` | true or false and text | Slack approval | Set when too many leads become ready at once |
| `research and researchMessage` | array and text | Slack | Interested leads with too little company data |
| `problemMessage` | text or null | Slack | Failed lookups |

### Example

One lead is ready, one needs research, one address is dead and one lookup fails.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-14T08:10:00.000Z",
  "leads": [
    {
      "id": "5101",
      "email": "wanjiru@twigafreight.example",
      "domain": "twigafreight.example",
      "freeMail": false,
      "name": "Wanjiru Kamau",
      "company": "Twiga Freight",
      "jobTitle": "Head of Operations",
      "country": "kenya",
      "ownerId": null,
      "optedOut": false,
      "bounced": false,
      "previousTier": null,
      "meetingAt": null,
      "repliedAt": null,
      "formAt": "2026-12-13T08:10:00Z",
      "formName": "Website: Demo request",
      "visitedAt": "2026-12-14T02:10:00Z",
      "clickedAt": null
    },
    {
      "id": "5102",
      "email": "brian.otieno@gmail.com",
      "domain": "gmail.com",
      "freeMail": true,
      "name": "Brian Otieno",
      "company": "",
      "jobTitle": null,
      "country": null,
      "ownerId": null,
      "optedOut": false,
      "bounced": false,
      "previousTier": null,
      "meetingAt": "2026-12-14T08:10:00.000Z",
      "repliedAt": null,
      "formAt": "2026-12-14T08:10:00.000Z",
      "formName": "Pricing",
      "visitedAt": null,
      "clickedAt": null
    },
    {
      "id": "5103",
      "email": "sales@deadmail.example",
      "domain": "deadmail.example",
      "freeMail": false,
      "name": "sales@deadmail.example",
      "company": "Dead & Co",
      "jobTitle": null,
      "country": null,
      "ownerId": null,
      "optedOut": false,
      "bounced": false,
      "previousTier": null,
      "meetingAt": null,
      "repliedAt": null,
      "formAt": null,
      "formName": null,
      "visitedAt": null,
      "clickedAt": null
    },
    {
      "id": "4001",
      "email": "grace@jengafinance.example",
      "domain": "jengafinance.example",
      "freeMail": false,
      "name": "Grace Nakato",
      "company": "Jenga Finance",
... 102 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "counts": {
    "ready": 2,
    "nurture": 0,
    "check": 0,
    "low": 0,
    "unknown": 2,
    "excluded": 1
  },
  "updates": [
    {
      "id": "5101",
      "properties": {
        "lead_fit_score": "100",
        "lead_interest_score": "54",
        "lead_tier": "ready",
        "lead_score_reasons": "120 employees 35/35; logistics and supply chain 25/25; kenya 20/20; Head of Operations 20/20; sent the form \"Website: Demo request\" 1 days ago +39; visited the website 0 days ago +15",
        "lead_scored_at": "2026-12-14T08:10:00.000Z"
      }
    },
    {
      "id": "5102",
      "properties": {
        "lead_fit_score": "",
        "lead_interest_score": "80",
        "lead_tier": "unknown",
        "lead_score_reasons": "booked a meeting 0 days ago +40; sent the form \"Pricing\" 0 days ago +40",
        "lead_scored_at": "2026-12-14T08:10:00.000Z"
      }
    },
    {
      "id": "5103",
      "properties": {
        "lead_fit_score": "",
        "lead_interest_score": "0",
        "lead_tier": "excluded",
        "lead_score_reasons": "deadmail.example cannot receive email",
        "lead_scored_at": "2026-12-14T08:10:00.000Z"
      }
    },
    {
      "id": "4001",
      "properties": {
        "lead_fit_score": "92",
        "lead_interest_score": "45",
        "lead_tier": "ready",
        "lead_score_reasons": "800 employees 35/35; financial services 25/25; uganda 20/20; Finance Manager 12/20; replied to a sales email 30 days ago +18; sent the form \"Demo request\" 30 days ago +20; visited the website 30 days ago +8",
        "lead_scored_at": "2026-12-14T08:10:00.000Z"
      }
    },
... 33 more lines in cases.json
```

</details>

## Set it up

1. Check that contacts in your HubSpot account have the property hs_email_optout under Settings, Properties. The flow reads it to respect people who opted out of email.
2. In HubSpot create five contact properties: lead_fit_score and lead_interest_score (number), lead_tier (single-line text), lead_score_reasons (multi-line text) and lead_scored_at (date and time).
3. Create a private app with read and write access to contacts, and connect it in n8n.
4. Create a Google Sheet with two tabs. Companies: domain, checkedAt, status, employees, industry, country. History: loggedAt, contactId, email, outcome.
5. Create a header credential named X-Api-Key with your People Data Labs key.
6. Describe your ideal customer in Settings. Industry names must match the People Data Labs list, in lower case.
7. Fill in the sheet ID, HubSpot portal ID and Slack channels. Run it once on pinned data, then on ten real leads, before you activate it.
8. In HubSpot under Settings, Properties, check the internal names of the activity properties that the flow reads (engagements_last_meeting_booked, hs_sales_email_last_replied, recent_conversion_date, recent_conversion_event_name, hs_analytics_last_visit_timestamp, hs_email_last_click_date). HubSpot's documentation does not list them all, and a wrong name reads as no activity.

### n8n

The workflow has 37 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every hour | scheduleTrigger | no |
| Settings | set | no |
| Read company facts | googleSheets | yes |
| Read history | googleSheets | yes |
| Find new leads | httpRequest | yes |
| Find leads to rescore | httpRequest | yes |
| Wait for all reads | merge | no |
| Plan the run | code | no |
| Any leads? | if | no |
| Unknown companies? | if | no |
| One item per domain | splitOut | no |
| Check mail server | httpRequest | yes |
| Choose paid lookups | code | no |
| Anything to buy? | if | no |
| One item per lookup | splitOut | no |
| Enrich company | httpRequest | yes |
| New company facts | code | no |
| One item per fact | splitOut | no |
| Save company facts | googleSheets | yes |
| Build input | code | no |
| Score leads | code (logic.js) | no |
| Write scores | httpRequest | yes |
| Too many at once? | if | no |
| Ask revenue operations | slack | yes |
| Release them? | if | no |
| Ready leads | code | no |
| Create call task | httpRequest | yes |
| Tell sales | slack | yes |
| Log handover | googleSheets | yes |
| Held leads | code | no |
| Log refusal | googleSheets | yes |
| Too little known? | if | no |
| Ask for research | slack | yes |
| Leads to research | code | no |
| Log research | googleSheets | yes |
| Lookups failed? | if | no |
| Report failed lookups | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_TOKEN`, `PDL_API_KEY`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BATCH_SIZE`, `CACHE_DAYS`, `COUNTRY_ALIASES`, `FREE_DOMAINS`, `MIN_LIKELIHOOD`, `MONTHLY_LOOKUPS`, `OPS_CHANNEL`, `RESCORE_HOURS`, `SALES_CHANNEL`, `SCORING`, `SHEET_ID`.

```bash
python3 automations/sales-crm/lead-scoring-enrichment/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin lead-scoring-enrichment -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/lead-scoring-enrichment` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Pick leads | Scheduler and HubSpot CRM | Schedule by Zapier and HubSpot |
| Check the mail server | HTTP | Webhooks by Zapier |
| Enrich the company | HTTP | Webhooks by Zapier |
| Score fit | HTTP to serve.py | Webhooks to serve.py |
| Score interest | HTTP to serve.py | Webhooks to serve.py |
| Write scores | HubSpot CRM | HubSpot |
| Stop a flood | Slack | Slack |
| Hand over | HubSpot CRM, Slack, Google Sheets | HubSpot, Slack, Google Sheets |
| Ask for research | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Company lookup fails or the credit runs out | The lead is scored without company data, operations is told, and the lookup is tried again the next day |
| The monthly limit is reached | Leads are scored on what is known. Interested ones appear in the research list |
| HubSpot search lags behind | Search can miss a record that changed moments ago, so a lead may be scored one run later or twice. The history stops a second handover |
| The run stops after the scores are written but before the handover | The lead is rescored a day later and handed over then because the history has no entry |
| Nobody answers the flood question | The run waits in n8n. Scores are already saved, and the leads can be found in HubSpot by tier |

**Running it twice.** Scores are overwritten, never added up. Handovers and research requests are checked against the History tab, so repeating a run sends nothing twice unless it stopped between a Slack message and its log entry.

**Security and privacy.** Only the company domain leaves your systems, for DNS and for enrichment. Names and email addresses stay in HubSpot, Slack and your sheet. Check that your privacy notice covers scoring.

**Limits.** The weights are a starting point, not a trained model. Compare the tiers with won and lost deals after a quarter and adjust. HubSpot keeps only the latest date of each activity, so ten visits count the same as one. A country must be written out or listed among the aliases. More than about 2,400 open leads cannot all be rescored in a day with these batch sizes. The HubSpot v3 paths used here become unsupported in September 2027, so move to the date-based versions before then.

## Measure it

- Share of handed-over leads that sales accepts
- Win rate by tier
- Hours from ready to first call
- Paid lookups per handed-over lead

## Sources

- [HubSpot: build lead scores](https://knowledge.hubspot.com/scoring/build-lead-scores). How teams do this today, with separate fit and engagement groups, caps and score decay. Its example halves scores every three months; this flow defaults to 30 days for shorter sales cycles.
- [HubSpot: search the CRM](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm). Filters, sorting, the limit of five searches a second and the delay before new records appear.
- [People Data Labs: company enrichment](https://docs.peopledatalabs.com/docs/reference-company-enrichment-api). Lookup by website, minimum likelihood and one charge per match.
- [People Data Labs: errors](https://docs.peopledatalabs.com/docs/errors). Status 404 means that no profile matched.
