# Cloud cost anomaly with the cause

Reads the Google Cloud billing export every morning, finds projects and services that cost more or much less than usual, and tells the owner which SKU caused it and who changed something that day.

![Flow of Cloud cost anomaly with the cause: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** finops, google-cloud, bigquery, anomaly-detection

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/cloud-cost-anomaly/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin cloud-cost-anomaly` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A forgotten test cluster or a loop that calls a paid API can run for weeks before anybody reads the bill. A monthly budget alert fires late, and it does not say what happened. Simple daily checks have the opposite fault. They compare with yesterday, so every Monday looks like a spike. They read a bill that is still incomplete and report savings that do not exist. They also repeat the same alert every day until people ignore it.

**Who it helps:** Platform teams, FinOps and finance teams, Startups on Google Cloud.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The increase is found on the monthly invoice | It is reported the morning after, as soon as the day's cost passes the usual range |
| Somebody searches billing reports for the reason | The message names the SKUs, says whether usage or price changed, and lists who changed resources that day |
| Planned increases raise the same alert every day | The owner accepts the increase in Slack and it stays silent for 14 days |
| Nobody knows what an incident cost in the end | The closing message states the days and the total extra cost |

## How it works

**Trigger.** Every day at 08:00. It judges the last three days again, because costs can arrive late.

1. **Every morning** (trigger). Runs after most costs of the day before have arrived.
2. **Read owners and earlier decisions** (fetch). Reads who owns each project, what was accepted and which days were reported.
3. **Read the bill** (fetch). Two BigQuery queries: nine weeks of daily cost, and SKU changes for the last three days.
4. **Find anomalies** (decision). Compares each day with the same weekday in earlier weeks, sorts out monthly charges and accepted increases, and joins high days into episodes.
5. **Add evidence** (fetch). Reads the admin activity log of the project for that day and names the most frequent changes.
6. **Tell the team** (action). Posts each smaller case and each closed episode in the channel of the owner.
7. **Remember** (store). Saves the unusual days so that they are not reported twice.
8. **Ask the owner** (human). Asks one question for the most expensive case: is this expected? No answer in 24 hours counts as no.
9. **Follow the answer** (action). Yes is saved for 14 days. No opens a Jira ticket and emails the owner and finance.

### Decision rules

- The usual cost is the median of the same weekday in up to 8 earlier weeks. With fewer than 4 weeks it is the median of the 14 days before.
- A day is high if it exceeds the usual cost by more than 3.5 times the spread and by at least 25. The spread is 1.4826 times the median absolute deviation, but never below 5% of the usual cost or 1.
- A service with less than 14 days of history is reported when a day costs 50 or more.
- A high day is ignored as a monthly charge if the same date one month earlier was high too and cost at least 80% of it.
- Increases are judged on all three days, because an incomplete day can only show too little. A drop is reported only for the oldest of the three: below half of the usual cost and at least 100 less.
- High days with gaps of at most one day form an episode. The team hears about it on the first day, on the third, when the extra cost doubles, and when it has ended.
- The most expensive increase is put to the owner as a question if it is 200 a day or more, or has lasted three days.
- If no service has any cost for two days, the export is broken. The run reports that and judges nothing.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `series` | array of {project, service, currency, costs} | BigQuery billing export | yes | 63 daily costs for each project and service, starting at start. Days without cost are 0 |
| `start` | date | Clock | yes | Date of the first cost in each series |
| `skus` | array | BigQuery billing export | yes | SKUs that cost at least 5 more than a week earlier, with cost and units for both days |
| `owners` | array of {project, team, channel, email} | Owners tab | yes | The project * is the fallback |
| `expected` | array of {project, service, until} | Accepted tab | yes | Increases that an owner accepted |
| `history` | array of {day, project, service, kind, excess} | Alerts tab | yes | Unusual days that were already recorded |
| `settings` | object | Settings | yes | Limits in the currency of the bill |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | report, quiet or stale | Routing |  |
| `alerts` | array | Slack, Jira and Gmail | Most expensive first. At most one has ask set to true |
| `closings` | array | Slack | Episodes that ended, with their total |
| `rows` | array | Alerts tab | Every new unusual day |
| `message` | text | Runs tab |  |

### Example

one big spike, one new service, one recovery, one monthly charge.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-15T08:00:00.000Z",
  "start": "2026-02-11",
  "series": [
    {
      "project": "data-lab",
      "service": "BigQuery",
      "currency": "USD",
      "costs": [
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        40,
        140,
        40,
... 345 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "report",
  "message": "5 series checked: 2 alert(s), 1 back to normal, 1 monthly charge(s), 0 accepted.",
  "alerts": [
    {
      "project": "shop-prod",
      "service": "Compute Engine",
      "team": "Shop team",
      "channel": "#shop-costs",
      "email": "shop@example.com",
      "day": "2026-04-14",
      "kind": "spike",
      "excess": 340,
      "days": 1,
      "ask": true,
      "text": ":chart_with_upwards_trend: *Compute Engine* in *shop-prod* cost 520.00 USD on 2026-04-14, usually about 180.00 USD.\nUsage of N2 Instance Core running in EMEA changed by +300%.\n- N2 Instance Core running in EMEA: 100.00 USD a week earlier, now 400.00 USD\n- SSD backed PD Capacity: 40.00 USD a week earlier, now 80.00 USD"
    },
    {
      "project": "shop-prod",
      "service": "Vertex AI",
      "team": "Shop team",
      "channel": "#shop-costs",
      "email": "shop@example.com",
      "day": "2026-04-13",
      "kind": "new",
      "excess": 60,
      "days": 1,
      "ask": false,
      "text": ":new: *Vertex AI* in *shop-prod* is new and cost 60.00 USD on 2026-04-13.\nGemini Flash Text Input was not used a week earlier.\n- Gemini Flash Text Input: 0.00 USD a week earlier, now 60.00 USD"
    }
  ],
  "closings": [
    {
      "channel": "#cloud-costs",
      "text": ":white_check_mark: *BigQuery* in *data-lab* is back to normal. The extra cost was 100.00 USD over 1 day(s), the last on 2026-04-11."
    }
  ],
  "rows": [
    {
      "day": "2026-04-14",
      "project": "shop-prod",
      "service": "Compute Engine",
      "kind": "spike",
      "cost": 520,
      "expected": 180,
      "excess": 340,
      "alertedOn": "2026-04-15"
    },
    {
      "day": "2026-04-13",
... 10 more lines in cases.json
```

</details>

## Set it up

1. Turn on the standard usage cost export to BigQuery. The check gets better as history grows and has its full baseline after nine weeks.
2. Create a Google Sheet with four tabs and format all cells as plain text. Owners: project, team, channel, email. Accepted: project, service, until, reason. Alerts: day, project, service, kind, cost, expected, excess, alertedOn. Runs: ranAt, status, summary.
3. Add one row for each important project to Owners, and a row with project * for the rest.
4. Set the billing project, table name, dataset location, sheet ID and Jira project in Settings.
5. Connect BigQuery, Google Sheets, Slack, Jira and Gmail, and an OAuth2 credential with the scope logging.read for the audit log.
6. Check the first messages against the billing report, then adjust minExcess and askLimit to the size of your bill.

### n8n

The workflow has 30 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Read owners | googleSheets | yes |
| Read accepted increases | googleSheets | yes |
| Read earlier alerts | googleSheets | yes |
| Wait for sheets | merge | no |
| Write queries | code | no |
| Query daily costs | httpRequest | yes |
| Query SKU changes | httpRequest | yes |
| Wait for both queries | merge | no |
| Build input | code | no |
| Find anomalies | code (logic.js) | no |
| Log run | googleSheets | yes |
| Route by status | switch | no |
| Warn about missing data | slack | yes |
| One item per alert | splitOut | no |
| Read admin activity | httpRequest | yes |
| Add activity | code | no |
| Only for information? | if | no |
| Post to team | slack | yes |
| One item per closed episode | splitOut | no |
| Post all clear | slack | yes |
| One item per day | splitOut | no |
| Save high days | googleSheets | yes |
| Ask the owner | slack | yes |
| Case in question | code | no |
| Accepted? | if | no |
| Accept for two weeks | googleSheets | yes |
| Open cost ticket | jira | yes |
| Email owner and finance | gmail | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `GOOGLE_CLOUD_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ACCEPT_DAYS`, `ASK_LIMIT`, `BIGQUERY_LOCATION`, `BILLING_PROJECT`, `BILLING_TABLE`, `DEFAULT_CHANNEL`, `DROP_LIMIT`, `FINANCE_EMAIL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MIN_EXCESS`, `NEW_SERVICE_LIMIT`, `PLATFORM_CHANNEL`, `SENSITIVITY`, `SHEET_ID`.

```bash
python3 automations/devops-sre/cloud-cost-anomaly/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin cloud-cost-anomaly -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/cloud-cost-anomaly` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every morning | Scheduler | Schedule by Zapier |
| Read owners and earlier decisions | Google Sheets | Google Sheets |
| Read the bill | Google BigQuery | Google BigQuery |
| Find anomalies | HTTP to serve.py and Router | Webhooks to serve.py and Paths |
| Add evidence | HTTP | Webhooks by Zapier |
| Tell the team | Slack | Slack |
| Remember | Google Sheets | Google Sheets |
| Ask the owner | Slack | Slack |
| Follow the answer | Google Sheets, Jira and Gmail | Google Sheets, Jira and Gmail |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Costs arrive later than usual | The day is judged again on the next two mornings. What arrives after that is missed |
| The billing export stops | The platform channel is told that nothing was checked |
| BigQuery needs longer than 60 seconds or returns only part of the rows | The run stops with an error instead of judging half a bill. Set an error workflow |
| The audit log cannot be read | The alert is sent and says so |
| Nobody answers the question | After 24 hours it counts as not expected and a ticket is opened |
| One run is missed | High days are still found, because three days are judged. A closing message can be lost |

**Running it twice.** Each unusual day is saved with project and service, and a saved day is not reported again. If a run stops after posting and before saving, the next run repeats the message.

**Security and privacy.** It needs BigQuery Job User and read access to the billing dataset, and Logs Viewer in the projects. It changes nothing in Google Cloud. Messages contain email addresses of people who changed resources, so use channels that are limited to your staff.

**Limits.** It uses cost before credits. If free credits or a discount end, the amount you pay rises and this check stays silent. Tax and adjustments are left out. The list of changes shows what happened on that day in the project, which is a hint and not proof. Slow growth of a few percent a week is not detected. All limits assume one billing currency.

## Measure it

- Days from the start of an increase to the first message
- Extra cost for each episode
- Share of alerts accepted as expected
- Alerts without an owner

## Sources

- [Robert Sahlin: Easy GCP cost anomaly detection](https://robertsahlin.substack.com/p/easy-gcp-cost-anomaly-detection). How one team does it with BigQuery ML and dbt, by project and service, with a minimum amount.
- [Google Cloud: structure of the standard data export](https://docs.cloud.google.com/billing/docs/how-to/export-data-bigquery-tables/standard-usage). Fields, late usage and corrections.
- [BigQuery REST API: jobs.query](https://docs.cloud.google.com/bigquery/docs/reference/rest/v2/jobs/query). Request, answer and the jobComplete flag.
- [Cloud Logging API: entries.list](https://docs.cloud.google.com/logging/docs/reference/v2/rest/v2/entries/list). Reads the admin activity log.
- [NIST handbook: detection of outliers](https://www.itl.nist.gov/div898/handbook/eda/section3/eda35h.htm). The limit of 3.5 for scores based on the median absolute deviation.
