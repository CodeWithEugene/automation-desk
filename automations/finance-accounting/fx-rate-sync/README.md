# Exchange rates into QuickBooks for every calendar day

Writes the central bank rate your policy names into QuickBooks for every day since the last run, fills weekends and holidays, and asks the controller before a doubtful rate is used.

![Flow of Exchange rates into QuickBooks for every calendar day: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** fx, quickbooks, ecb, month-end, multicurrency

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/fx-rate-sync/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin fx-rate-sync` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Companies that trade in several currencies must translate at the rate their accounting policy names, often the ECB or a national bank. QuickBooks fills in rates of its own, so somebody types the official rates over them. Central banks publish nothing at weekends and on holidays, and quote in the opposite direction to the ledger. The usual accidents are a missing month-end rate, a rate typed upside down, and a gap nobody saw until revaluation.

**Who it helps:** Controllers with foreign currency ledgers, Bookkeepers for multi-entity groups, Finance operations teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone copies rates from a central bank page into QuickBooks | The run finds every missing day per currency and writes it, also after a week offline |
| Saturday, Sunday and holidays keep whatever rate QuickBooks had | Those days carry the last published rate, up to 4 days, and the publication date is stored beside it |
| An inverted or mistyped rate is found at revaluation | Each rate is compared with the previous one, its peg and a second source before it is posted |
| Auditors ask where a rate came from | Every row names the bank, the publication date and whether a person approved it |

## How it works

**Trigger.** At 15:30, 18:30 and 21:30 UTC every day. The ECB publishes around 16:00 CET on working days. A run with nothing to do stops early.

1. **Plan missing days** (logic). Reads the currency policy, the last synced day and the date the books are closed through. Builds one window per currency.
2. **Stop if complete** (decision). Logs an idle run when every currency is up to date or multicurrency is off.
3. **Collect published rates** (fetch). One Frankfurter call returns what each named central bank published on each day. A second source is read for comparison only.
4. **Check every rate** (decision). Inverts the quote, carries it over days without publication, and tests age, movement, direction, peg and source gap.
5. **Write to QuickBooks** (action). Reads the current rate and SyncToken for each day, skips days that already match, and updates the rest.
6. **Remember and report** (store). Stores the rates with their origin, posts a summary and appends month-end rates to the closing table.
7. **Ask the controller** (human). Shows each doubtful rate with the reason. The answer is stored, and the next run writes approved rates.
8. **Raise unusable rates** (action). Warns finance and opens one issue per day when a source is silent or a rate looks inverted.

### Decision rules

- Rate for QuickBooks = 1 / published quote, rounded to 8 decimals. The published quote is foreign units per 1 home unit.
- A day without publication uses the last earlier one if it is at most 4 days old. That covers Good Friday to Easter Monday, the longest regular ECB pause.
- Days on or before the QuickBooks closing date are never touched.
- A move above the currency's own limit since the previous rate needs approval. In December 2025 to December 2026 the largest daily ECB move against the dollar was 1.3% for EUR and 2.5% for JPY, so 2% and 3% are workable starts.
- A gap above 1% to the second source needs approval. On 29 December 2026, 15 major currencies differed by 0.3% or less.
- A pegged currency more than 0.5% from its peg needs approval.
- If new rate x old rate is within 5% of 1 and the two are more than 25% apart, the quote is treated as inverted. Nobody can approve it.
- An answer counts only for the publication it was given for.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `today` | date | Clock | yes |  |
| `homeCurrency` | text | QuickBooks preferences | yes |  |
| `currencies` | array of {code, provider, maxMovePct, pegRate, from, lastRate, answer, published, secondRate} | Currencies tab, Postgres, Frankfurter, ExchangeRate-API | yes | published and secondRate are foreign units per 1 home unit. lastRate is the reverse, as QuickBooks stores it |
| `settings` | object | Settings | yes | Maximum age 4 days, source gap 1%, peg drift 0.5% |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `ready` | array of {asOf, currency, rate, publishedOn, provider, monthEnd} | QuickBooks and Postgres |  |
| `closing` | array | Closing rates tab | Rows for the last day of a month |
| `review` | array of {currency, publishedOn, rate, reasons} | Controller in Slack |  |
| `blocked` | array of {currency, problem} | Slack and Jira |  |
| `waiting` | array of currency codes | Nothing | Already asked or refused for this publication |

### Example

month end with a weekend, a jump in GBP and a silent KES source.

<details><summary>Input</summary>

```json
{
  "now": "2026-11-30T18:30:00.000Z",
  "today": "2026-11-30",
  "homeCurrency": "USD",
  "currencies": [
    {
      "code": "EUR",
      "provider": "ECB",
      "maxMovePct": 2,
      "pegRate": null,
      "from": "2026-11-28",
      "lastRate": 1.09569829,
      "answer": null,
      "published": [
        {
          "date": "2026-11-25",
          "rate": 0.91449
        },
        {
          "date": "2026-11-26",
          "rate": 0.91116
        },
        {
          "date": "2026-11-27",
          "rate": 0.91266
        },
        {
          "date": "2026-11-30",
          "rate": 0.91794
        }
      ],
      "secondRate": 0.9169
    },
    {
      "code": "GBP",
      "provider": "ECB",
      "maxMovePct": 2.5,
      "pegRate": null,
      "from": "2026-11-30",
      "lastRate": 1.25,
      "answer": {
        "publishedOn": "2026-09-14",
        "decision": "approved"
      },
      "published": [
        {
          "date": "2026-11-25",
          "rate": 0.76571
        },
        {
          "date": "2026-11-26",
          "rate": 0.76314
        },
        {
          "date": "2026-11-27",
          "rate": 0.76211
        },
        {
          "date": "2026-11-30",
          "rate": 0.76639
        }
      ],
      "secondRate": 0.7655
    },
    {
      "code": "JPY",
      "provider": "ECB",
      "maxMovePct": 3,
      "pegRate": null,
      "from": "2026-11-30",
... 46 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "ready": [
    {
      "asOf": "2026-11-28",
      "currency": "EUR",
      "rate": 1.09569829,
      "publishedOn": "2026-11-27",
      "provider": "ECB",
      "monthEnd": false
    },
    {
      "asOf": "2026-11-29",
      "currency": "EUR",
      "rate": 1.09569829,
      "publishedOn": "2026-11-27",
      "provider": "ECB",
      "monthEnd": false
    },
    {
      "asOf": "2026-11-30",
      "currency": "EUR",
      "rate": 1.08939582,
      "publishedOn": "2026-11-30",
      "provider": "ECB",
      "monthEnd": true
    },
    {
      "asOf": "2026-11-30",
      "currency": "JPY",
      "rate": 0.00626409,
      "publishedOn": "2026-11-30",
      "provider": "ECB",
      "monthEnd": true
    }
  ],
  "review": [
    {
      "currency": "GBP",
      "publishedOn": "2026-11-30",
      "rate": 1.3048187,
      "reasons": "moved 4.4% on 2026-11-30 (limit 2.5%)"
    }
  ],
  "blocked": [
    {
      "currency": "KES",
      "problem": "the last CBK rate is from 2026-11-25, 5 days before 2026-11-30 (limit 4)"
    }
  ],
  "waiting": [],
... 22 more lines in cases.json
```

</details>

## Set it up

1. Create a sheet with two tabs. Currencies: code, provider, maxMovePct, pegRate. Closing rates: asOf, currency, rate, publishedOn, provider. Provider is a key from https://api.frankfurter.dev/v2/providers, for example ECB or CBK. pegRate is foreign units per 1 home unit.
2. Create the tables. fx_rates: currency text, as_of date, rate numeric, published_on date, provider text, primary key (currency, as_of). fx_reviews: currency text, published_on date, rate numeric, reasons text, decision text, decided_at timestamptz, primary key (currency, published_on). fx_problems: currency text, day date, problem text, primary key (currency, day). fx_runs: id bigserial, ran_at timestamptz, written int, note text.
3. Turn on multicurrency in QuickBooks, then connect QuickBooks, Postgres, Google Sheets, Slack and Jira. Put the company ID and channel in Settings.
4. Test in a sandbox company with a currency far from 1, such as JPY, and compare one day with the bank's page.

### n8n

The workflow has 39 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Three times each evening | scheduleTrigger | no |
| Settings | set | no |
| Read currency policy | googleSheets | yes |
| Read QuickBooks preferences | httpRequest | yes |
| Read last synced rates | postgres | yes |
| Read earlier answers | postgres | yes |
| Wait for records | merge | no |
| Plan missing days | code | no |
| Days to fill? | if | no |
| Log idle run | postgres | yes |
| Fetch central bank rates | httpRequest | yes |
| Fetch second source | httpRequest | yes |
| Wait for both sources | merge | no |
| Build input | code | no |
| Check every rate | code (logic.js) | no |
| Rates to write? | if | no |
| Rates in doubt? | if | no |
| Rates unusable? | if | no |
| One item per day | splitOut | no |
| Read QuickBooks rate | httpRequest | yes |
| Compare with QuickBooks | code | no |
| Already the same? | if | no |
| Update QuickBooks rate | httpRequest | yes |
| Wait for all days | merge | no |
| Rates now in place | code | no |
| Remember synced rates | postgres | yes |
| Tell finance | slack | yes |
| Log this run | postgres | yes |
| Month end included? | if | no |
| One closing rate each | splitOut | no |
| Append closing rates | googleSheets | yes |
| Record the question | postgres | yes |
| Ask the controller | slack | yes |
| Save the answer | postgres | yes |
| Claim new problems | postgres | yes |
| Gather claims | code | no |
| New today? | if | no |
| Warn finance | slack | yes |
| Open rate issue | jira | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `QUICKBOOKS_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BACKFILL_DAYS`, `FINANCE_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LOOKBACK_DAYS`, `MAX_AGE_DAYS`, `MAX_PEG_DRIFT_PCT`, `MAX_SOURCE_GAP_PCT`, `QUICKBOOKS_COMPANY_ID`, `SHEET_ID`.

```bash
python3 automations/finance-accounting/fx-rate-sync/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin fx-rate-sync -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/fx-rate-sync` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Plan missing days | Google Sheets, QuickBooks, PostgreSQL | Google Sheets, QuickBooks, Code |
| Stop if complete | Router | Filter |
| Collect published rates | HTTP | Webhooks by Zapier |
| Check every rate | HTTP to serve.py | Webhooks to serve.py |
| Write to QuickBooks | HTTP | Webhooks by Zapier |
| Remember and report | PostgreSQL, Slack, Google Sheets | PostgreSQL, Slack, Google Sheets |
| Ask the controller | Slack | Slack |
| Raise unusable rates | Slack, Jira | Slack, Jira |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| QuickBooks fails halfway | Rates are remembered only after all writes. The next run repeats the days and skips those that already match |
| Frankfurter is down | Three tries and then the run fails. The next of the three daily runs covers the same days |
| The second source is down | Rates go to the controller as having no second source |
| A person changed a rate in QuickBooks by hand | Days already synced are not checked again. Delete the row in fx_rates to have it rewritten |
| The bank publishes a day late | The day keeps the carried rate. The new publication is used from its own date onwards, if that date is not synced yet |

**Running it twice.** The primary key of fx_rates is currency and day. Updates that match QuickBooks are skipped. Questions are stored per publication and problems per day, so three runs an evening do not repeat messages in n8n.

**Security and privacy.** Needs the QuickBooks accounting scope and write access to four tables. No customer data leaves your systems. The rate sources see only currency codes.

**Limits.** Changing a rate does not revalue transactions already posted. ECB rates are published for information, so do not use them to price trades. One yes or no covers all rates in a message. In Python and Rust a live run repeats the question until it is answered with --approve or --reject. The QuickBooks fields were taken from a third-party copy of the reference, because Intuit's own page needs a browser.

## Measure it

- Days without a policy rate at month end
- Rates held and share approved
- Days between publication and posting
- Largest gap to the second source

## Sources

- [Frankfurter API](https://frankfurter.dev/). Central bank rates by provider with the publication date of each.
- [ECB euro foreign exchange reference rates](https://www.ecb.europa.eu/stats/policy_and_exchange_rates/euro_reference_exchange_rates/html/index.en.html). Publication time, closing days and the note that the rates are for information.
- [ERP exchange rate integration](https://allratestoday.com/blog/erp-exchange-rate-integration/). How teams load rates today, and the direction and weekend mistakes they meet.
- [QuickBooks update exchange rate, third-party reference](https://www.withone.ai/knowledge/quickbooks/conn_mod_def%3A%3AGJ6MhAvdnAY%3A%3ALzQAORxRQbe7Pr-zUYXA9g/md). Required fields, the SyncToken rule and the home currency default.
- [ExchangeRate-API open access](https://www.exchangerate-api.com/docs/free). Second source. Free, daily, and asks for attribution where rates are shown.
