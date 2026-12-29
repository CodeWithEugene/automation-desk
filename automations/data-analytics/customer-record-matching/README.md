# Match customer records across systems

Links each new source record to one customer, sends doubtful pairs to a data steward and never merges two people on a shared phone or surname alone.

![Flow of Match customer records across systems: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Data engineering and analytics](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** entity-resolution, record-linkage, postgres, data-stewardship

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/data-analytics/customer-record-matching/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin customer-record-matching` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

The same customer arrives from the shop, the billing system and the support desk with different spellings, formats and missing fields. Exact joins miss them, so reports count one person three times. Loose fuzzy joins do the opposite and glue a household or two namesakes into one record, which is much harder to undo.

**Who it helps:** Data engineers, Analytics leads, Data stewards, CRM administrators.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Analysts join on email and lose everyone who used a second address | Six fields are weighed together, so one mismatch does not break a match |
| Fuzzy matching merges parents and children at one address | Different first names or birth dates always go to a person |
| Doubtful pairs sit in a spreadsheet and are asked again next month | Decisions are stored, applied on the next run and never asked twice |

## How it works

**Trigger.** Every morning, for up to 200 records that have no link and no open review.

1. **Daily schedule** (trigger). Starts before the morning reports.
2. **Read and block** (fetch). Reads unlinked records and only the customers that share an email, phone, birth date, or postcode and initial.
3. **Read memory** (fetch). Reads refused pairs, new steward decisions and reviews still open.
4. **Score pairs** (logic). Adds points for agreement and takes them away for conflict, then links, queues, creates or holds.
5. **Write results** (store). Writes links, new customers and closed reviews.
6. **Ask stewards** (human). Queues doubtful pairs and posts IDs and reasons. A steward sets decision to approved or rejected.
7. **Raise duplicates** (action). Opens a task when a record matches two customers strongly. Nothing is merged.
8. **Chase and log** (action). Emails the data lead about old reviews and records the counts.

### Decision rules

- Points: email 10 or -2, phone 7 or -1, family name 5, typo 3, else -4, first name 3, typo or initial 2, else -5, birth date 8, mistyped 3, else -8, postcode 3 or -1. A blank field scores 0.
- 18 or more links automatically. That needs, for example, email plus both names. From 9 to 17 a steward decides.
- Never link automatically when first names or birth dates conflict, or when no email, phone or birth date agrees.
- An email or phone held by 3 or more candidate customers is a shared one and is ignored.
- If the second-best customer is fewer than 4 points behind, a person chooses. If both reach 18, a duplicate task is opened.
- A refused pair is never scored again. An approved pair is linked on the next run.
- A record with no family name, or with no email, phone and birth date, is held.
- Two records in one run that look alike create one customer. The second waits and links next time.
- A review open for 3 days or more is emailed to the data lead.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `records` | array of {id, given, family, email, phone, birthDate, postcode} | Postgres source_customers | yes |  |
| `candidates` | array of customers in the same shape | Postgres customers | yes | Only rows that share a blocking key with a record |
| `rejected` | array of {recordId, masterId} | Postgres match_reviews | no | Pairs a steward refused |
| `decisions` | array of {reviewId, recordId, masterId, score, approved} | Postgres match_reviews | no |  |
| `waiting` | array of {reviewId, recordId, createdAt} | Postgres match_reviews | no |  |
| `settings` | object | Settings | yes | Link at 18 points, review from 9, margin 4, shared at 3, remind after 3 days |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `links` | array | customer_links |  |
| `created` | array | customers and customer_links |  |
| `reviews` | array | match_reviews and Slack |  |
| `held` | array | Slack | Records left for a later run |
| `duplicates` | array | Jira | Two existing customers that look like one |
| `overdue` | array | Email to the data lead |  |

### Example

recorded run: one link, a household review, a duplicate pair and a new customer.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T05:00:00.000Z",
  "records": [
    {
      "id": "S-1",
      "given": "Amina",
      "family": "Otieno",
      "email": "amina@example.com",
      "phone": "+254 700 111 222",
      "birthDate": "1990-04-07",
      "postcode": "00100",
      "source": "shop"
    },
    {
      "id": "S-2",
      "given": "Kevin",
      "family": "Mwangi",
      "email": "",
      "phone": "0711000333",
      "birthDate": "",
      "postcode": "00200",
      "source": "shop"
    },
    {
      "id": "S-3",
      "given": "Carol",
      "family": "Njeri",
      "email": "carol.n@example.com",
      "phone": "",
      "birthDate": "1985-02-11",
      "postcode": "00300",
      "source": "billing"
    },
    {
      "id": "S-4",
      "given": "Grace",
      "family": "Wambui",
      "email": "grace@example.com",
      "phone": "0722000444",
      "birthDate": "1995-09-09",
      "postcode": "00400",
      "source": "support"
    }
  ],
  "candidates": [
    {
      "id": "C-1",
      "given": "Amina",
      "family": "Otieno",
      "email": "amina@example.com",
      "phone": "0700111222",
      "birthDate": "1990-04-07",
      "postcode": "00100"
    },
    {
      "id": "C-2",
      "given": "Brian",
      "family": "Mwangi",
      "email": "",
      "phone": "0711000333",
      "birthDate": "",
      "postcode": "00200"
    },
    {
      "id": "C-3",
      "given": "Carol",
      "family": "Njeri",
      "email": "carol.n@example.com",
      "phone": "",
      "birthDate": "1985-02-11",
... 42 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "links": [
    {
      "recordId": "S-9",
      "masterId": "C-2",
      "score": 12,
      "method": "steward"
    },
    {
      "recordId": "S-1",
      "masterId": "C-1",
      "score": 36,
      "method": "auto"
    }
  ],
  "created": [
    {
      "recordId": "S-4",
      "given": "Grace",
      "family": "Wambui",
      "email": "grace@example.com",
      "phone": "0722000444",
      "birthDate": "1995-09-09",
      "postcode": "00400"
    }
  ],
  "reviews": [
    {
      "recordId": "S-2",
      "masterId": "C-2",
      "score": 10,
      "why": "score 10 is below 18; first names differ"
    },
    {
      "recordId": "S-3",
      "masterId": "C-3",
      "score": 29,
      "why": "C-4 scores almost as high (29)"
    }
  ],
  "held": [],
  "duplicates": [
    {
      "first": "C-3",
      "second": "C-4",
      "recordId": "S-3"
    }
  ],
  "closed": [
    {
... 21 more lines in cases.json
```

</details>

## Set it up

1. Create the tables source_customers, customers, customer_links (record_id unique), match_reviews (review_id, record_id, customer_id, score, why, created_at default now(), decision, closed_at, outcome) and match_runs, and enable the unaccent extension.
2. Set the Slack channel, lead address and Jira project in Settings, then connect Postgres, Slack, Gmail and Jira.
3. Give stewards a way to set match_reviews.decision to approved or rejected, such as a small admin view.
4. Run on a labelled sample first and check every automatic link before trusting the threshold.

### n8n

The workflow has 25 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every morning | scheduleTrigger | no |
| Settings | set | no |
| Read new records | postgres | yes |
| Find candidates | postgres | yes |
| Read rejected pairs | postgres | yes |
| Read steward decisions | postgres | yes |
| Read open reviews | postgres | yes |
| Build input | code | no |
| Score and decide | code (logic.js) | no |
| One link each | splitOut | no |
| Write link | postgres | yes |
| One new customer each | splitOut | no |
| Create customer and link | postgres | yes |
| Link new customer | postgres | yes |
| One closed decision each | splitOut | no |
| Close applied review | postgres | yes |
| One review each | splitOut | no |
| Queue for review | postgres | yes |
| Anything for stewards? | if | no |
| Tell stewards | slack | yes |
| One duplicate pair each | splitOut | no |
| Open duplicate task | jira | yes |
| Reviews overdue? | if | no |
| Email data lead | gmail | yes |
| Log run | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `AUTO_SCORE`, `BATCH_SIZE`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LEAD_EMAIL`, `MARGIN`, `REMIND_DAYS`, `REVIEW_SCORE`, `SHARED_AT`, `STEWARD_CHANNEL`.

```bash
python3 automations/data-analytics/customer-record-matching/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin customer-record-matching -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/customer-record-matching` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Daily schedule | Scheduler | Schedule by Zapier |
| Read and block | Postgres | PostgreSQL |
| Read memory | Postgres | PostgreSQL |
| Score pairs | HTTP to serve.py | Webhooks to serve.py |
| Write results | Postgres | PostgreSQL |
| Ask stewards | Slack | Slack |
| Raise duplicates | Jira | Jira |
| Chase and log | Gmail and Postgres | Gmail and PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A wrong automatic link | Each link stores its score and method. Delete the row and add a rejected review so it is not repeated |
| Blocking misses a true match | A record with a changed email, phone and address creates a second customer. Add blocking keys that suit your data |
| Accented or non-Latin names | The query applies unaccent. Names written in two scripts are not matched |
| A run fails halfway | Inserts skip existing keys. Run it again and unlinked records are picked up |

**Running it twice.** Linked and queued records are excluded by the query, links are unique per record and a new customer ID is derived from the record ID. A repeated run can repeat the Slack summary and the Jira task.

**Security and privacy.** Personal data stays in your database. Slack and Jira get record IDs and reasons only. Give the database role write access to the four matching tables and read access to the source table.

**Limits.** The weights are a sensible start, not trained on your data. Measure precision on a labelled sample and adjust, or estimate them with a tool such as Splink. Nicknames are not recognised. The flow links records and never merges customers.

## Measure it

- Share of records linked automatically
- Share of reviews approved
- Wrong links found later
- Median days a review waits

## Sources

- [Splink: the Fellegi-Sunter model](https://moj-analytical-services.github.io/splink/topic_guides/theory/fellegi_sunter.html). Why field weights are log ratios of m and u and add up. The weights here are hand set, not estimated.
- [Splink: blocking rules](https://moj-analytical-services.github.io/splink/topic_guides/blocking/blocking_rules.html). Why candidates are limited with several blocking keys.
