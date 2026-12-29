# Database schema drift detector with consumer impact

Compares the live database schema with an accepted baseline every hour, grades each change by who reads the column, accepts harmless ones, and opens an issue for the rest.

![Flow of Database schema drift detector with consumer impact: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Data engineering and analytics](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** postgres, schema-drift, data-contracts, github

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/data-analytics/schema-drift-detector/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin schema-drift-detector` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Someone renames a column or shortens a type in an application database. Nothing fails at once. The export, the dashboard and the nightly sync that read it break later, or quietly load nulls, and the person who finds out is the one reading the report. A raw diff of two schemas does not say which change matters.

**Who it helps:** Data engineers, Analytics teams that read application databases, Backend teams with downstream consumers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A broken dashboard is the first sign of a change | The change is reported within the hour with the readers it affects |
| Every difference looks equally alarming, so alerts get muted | Widenings and optional columns are accepted and noted; only risky and breaking changes open issues |
| The same difference is reported on every run | One issue per change, a daily reminder, and a comment when it is reverted |
| A lost permission looks like every table was dropped | The check says it cannot see and leaves the baseline alone |

## How it works

**Trigger.** Every hour.

1. **Hourly schedule** (trigger). Starts the check.
2. **Read schema and history** (fetch). Reads columns, the accepted baseline, open findings and the consumer list.
3. **Compare and grade** (logic). Finds removed, renamed, retyped and added columns and grades them by who reads them.
4. **Accept safe changes** (store). Saves the new baseline for tables with only harmless changes.
5. **Report drift** (action). Opens an issue per table and tells the owners.
6. **Follow up** (action). Reminds about open findings and comments on reverted ones.
7. **Accept the new baseline** (human). A person confirms that readers are ready.
8. **Audit** (store). Logs every check with its result.

### Decision rules

- A removed or renamed column, a dropped table, or a type change that can lose or reinterpret values is breaking.
- A rename is assumed when a column disappears and a new one has the same type in the same position.
- Wider integers, float4 to float8, longer or unbounded text, and numeric changes that keep both whole and decimal digits are safe.
- Nullability changes, and new required columns without a default, are risky.
- A breaking change to a column that no listed consumer reads becomes risky, only when the table has a consumer list.
- A table with only safe changes, and every new table, is accepted automatically. Any other table waits for a person.
- An open finding is reminded after 24 hours. If a person refuses the new baseline, there are no reminders.
- If nothing is visible, or at least two tables and more than 30% of known tables are missing, the check stops without touching the baseline.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `live` | array of {table, columns} | information_schema | yes | Columns carry name, type, nullable, position and hasDefault |
| `baseline` | array of {table, columns} | schema_baseline table | yes | Empty on the first run |
| `drift` | array | schema_drift table | no | Findings that are still open or deliberately kept |
| `consumers` | array of {table, column, consumer, owner} | Consumers tab | no | Column * means the whole table |
| `settings` | object | Settings | yes | remindHours, maxMissingPct |
| `now` | text | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | blind, first-run, unchanged or drift | Routing and audit |  |
| `findings` | array | GitHub issues and Slack |  |
| `autoAccept` | array | schema_baseline table |  |
| `reminders and resolved` | array | Slack and GitHub |  |
| `blocking` | array | Approval | Tables whose new shape a person must accept |

### Example

recorded run: a rename breaks a reader, widenings are accepted.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "live": [
    {
      "table": "public.customers",
      "columns": [
        {
          "name": "id",
          "type": "int8",
          "nullable": false,
          "position": 1,
          "hasDefault": false
        },
        {
          "name": "email_address",
          "type": "text",
          "nullable": false,
          "position": 2,
          "hasDefault": false
        },
        {
          "name": "country",
          "type": "varchar(64)",
          "nullable": true,
          "position": 3,
          "hasDefault": false
        }
      ]
    },
    {
      "table": "public.orders",
      "columns": [
        {
          "name": "id",
          "type": "int8",
          "nullable": false,
          "position": 1,
          "hasDefault": false
        },
        {
          "name": "total",
          "type": "numeric(12,2)",
          "nullable": false,
          "position": 2,
          "hasDefault": false
        },
        {
          "name": "note",
          "type": "text",
          "nullable": true,
          "position": 3,
          "hasDefault": false
        }
      ]
    },
    {
      "table": "public.refunds",
      "columns": [
        {
          "name": "id",
          "type": "int8",
          "nullable": false,
          "position": 1,
          "hasDefault": false
        }
      ]
    }
  ],
  "baseline": [
    {
... 83 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "drift",
  "reason": "",
  "autoAccept": [
    {
      "table": "public.orders",
      "columns": [
        {
          "name": "id",
          "type": "int8",
          "nullable": false,
          "position": 1,
          "hasDefault": false
        },
        {
          "name": "total",
          "type": "numeric(12,2)",
          "nullable": false,
          "position": 2,
          "hasDefault": false
        },
        {
          "name": "note",
          "type": "text",
          "nullable": true,
          "position": 3,
          "hasDefault": false
        }
      ]
    },
    {
      "table": "public.refunds",
      "columns": [
        {
          "name": "id",
          "type": "int8",
          "nullable": false,
          "position": 1,
          "hasDefault": false
        }
      ]
    }
  ],
  "findings": [
    {
      "table": "public.customers",
      "fingerprint": "public.customers|renamed:email:email>email_address;type:country:varchar(2)>varchar(64)",
      "severity": "breaking",
      "title": "Schema drift (breaking): public.customers",
      "body": "- [breaking] email looks renamed to email_address. Read by newsletter sync\n- [safe] country changed from varchar(2) to varchar(64). Read by tax report\n\nOwners to tell: priya@example.com, sam@example.com\nSeen at 2026-12-29T09:00:00.000Z.",
... 40 more lines in cases.json
```

</details>

## Set it up

1. Create the tables: schema_baseline(table_name text primary key, columns jsonb, accepted_at timestamptz), schema_drift(fingerprint text primary key, table_name text, issue_number int, status text, last_notified_at timestamptz), schema_checks(checked_at timestamptz, status text, summary text).
2. Create a sheet with a Consumers tab: table, column, consumer, owner. Write tables as schema.table.
3. Set the schemas, repository, sheet ID and Slack channel in Settings, and connect Postgres, Google Sheets, GitHub and Slack.
4. Run it once to save the baseline.

### n8n

The workflow has 34 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every hour | scheduleTrigger | no |
| Settings | set | no |
| Read live columns | postgres | yes |
| Read baseline | postgres | yes |
| Read open findings | postgres | yes |
| Read consumers | googleSheets | yes |
| Wait for all readings | merge | no |
| Build input | code | no |
| Compare schemas | code (logic.js) | no |
| Usable reading? | if | no |
| Alert cannot see database | slack | yes |
| One safe table | splitOut | no |
| Save safe baseline | postgres | yes |
| Safe changes to note? | if | no |
| Note safe changes | slack | yes |
| One finding | splitOut | no |
| Open issue | github | yes |
| Record finding | postgres | yes |
| Tell owners | slack | yes |
| One reminder | splitOut | no |
| Remind owners | slack | yes |
| Note reminder | postgres | yes |
| One resolved finding | splitOut | no |
| Comment on resolved issue | github | yes |
| Close finding | postgres | yes |
| Needs a decision? | if | no |
| Ask to accept | slack | yes |
| Accepted? | if | no |
| Tables to accept | code | no |
| Save accepted baseline | postgres | yes |
| Mark accepted | postgres | yes |
| Tables to keep | code | no |
| Mark kept | postgres | yes |
| Log check | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `GITHUB_API`, `GITHUB_REPO`, `MAX_MISSING_PCT`, `REMIND_HOURS`, `SCHEMAS`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/data-analytics/schema-drift-detector/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin schema-drift-detector -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/schema-drift-detector` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Hourly schedule | Scheduler | Schedule by Zapier |
| Read schema and history | PostgreSQL, Google Sheets | PostgreSQL, Google Sheets |
| Compare and grade | HTTP to serve.py | Webhooks to serve.py |
| Accept safe changes | PostgreSQL | PostgreSQL |
| Report drift | GitHub, Slack | GitHub, Slack |
| Follow up | GitHub, Slack | GitHub, Slack |
| Accept the new baseline | Slack | Slack |
| Audit | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The connection loses a privilege on one table | information_schema hides it, so it is reported as dropped. Grant the checking role the same access every time |
| A column is renamed and moved or retyped at once | It shows as one removal and one addition |
| GitHub fails after the baseline step | The finding is not recorded and the next run reports it again |
| Nobody answers the approval | The run waits and the baseline keeps the old shape. Later runs remind instead of opening more issues |

**Running it twice.** A finding is keyed by table and exact set of changes. The same drift opens one issue. Baseline writes are upserts.

**Security and privacy.** Reads only column metadata, never row data. Use a read-only role for the source and a separate one for the three state tables.

**Limits.** Watches columns and types, not constraints, indexes, views, functions or the meaning of values. Consumers are only as complete as the list you keep. In the Python and Rust versions the run stops at the approval question after the findings are recorded, so rerunning with --approve does not accept them; update schema_baseline by hand, or use the n8n version, which waits for the answer.

## Measure it

- Changes caught before a consumer failed
- Hours from change to issue
- Findings reverted versus accepted
- Share of findings with no listed consumer

## Sources

- [PostgreSQL information_schema.columns](https://www.postgresql.org/docs/current/infoschema-columns.html). The fields read, and the rule that only accessible columns are shown.
- [Airbyte: schema change management](https://docs.airbyte.com/platform/using-airbyte/schema-change-management). How a data movement tool separates breaking from other changes and offers approval.
- [GitHub REST API: create an issue](https://docs.github.com/en/rest/issues/issues). The request that opens a finding and the number and link it returns.
- [GitHub REST API: issue comments](https://docs.github.com/en/rest/issues/comments). The comment added when a change is reverted or replaced.
