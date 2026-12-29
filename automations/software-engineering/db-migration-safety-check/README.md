# Database migration safety check

Reads the SQL migrations in a pull request, flags statements that lock or destroy, grades them by the real size of each table and holds the merge until a database reviewer approves.

![Flow of Database migration safety check: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** postgres, migrations, github, database, code-review

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/db-migration-safety-check/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin db-migration-safety-check` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A migration that is instant on a laptop can block every query on a table with millions of rows. Reviewers who are not database specialists cannot tell which ALTER TABLE rewrites the table. Generic linters flag the same things on a ten-row table and a ten-million-row table, so people stop reading them.

**Who it helps:** Backend developers, Database administrators, SRE teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Risky SQL is spotted only if the right reviewer looks | Every migration is checked before merge |
| Warnings ignore table size | Row estimates from production decide what blocks |
| Exceptions are agreed in chat and forgotten | A reviewer's approval is tied to the commit and recorded |

## How it works

**Trigger.** GitHub pull_request events (opened, synchronize, reopened, ready_for_review).

1. **Receive the pull request** (trigger). Skips drafts and passes pull requests with no migration.
2. **Fetch the SQL** (fetch). Reads each migration at the head commit.
3. **Read production statistics** (fetch). Row estimates and which table each index belongs to.
4. **Lint** (logic). Splits the SQL into statements and applies the rules.
5. **Report** (action). Sets a commit status and comments the findings.
6. **Database review** (human). Blocking findings go to a reviewer who can allow them.
7. **Record** (store). Keeps every verdict and approval by commit.

### Decision rules

- Comments, string literals and dollar-quoted bodies are not read as SQL.
- Dropping or truncating data, renames, a required column without a default, editing an existing migration and CONCURRENTLY inside a transaction always block.
- Index builds and drops without CONCURRENTLY, type changes, SET NOT NULL, volatile defaults, constraints without NOT VALID, unique constraints without a prepared index, writes without WHERE and full rewrites block from 10000 rows and warn below.
- A table with no estimate is treated as large. A table created in the same pull request is ignored.
- ALTER TABLE on a table that is not small, with no lock_timeout earlier in the file, is a warning.
- Blocking findings fail the status until a reviewer approves that commit.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `files` | array of {path, status, sql} | Pull request files under the migrations folder | yes |  |
| `tables` | array of {name, rows} | pg_class in production | yes | rows is the planner estimate and -1 when never analysed |
| `indexes` | array of {index, table} | pg_indexes | yes |  |
| `approved` | boolean | Checks tab | yes |  |
| `settings` | object | Settings | yes | smallRows is 10000 |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `verdict` | clean, warn, blocked or approved | Routing |  |
| `findings` | array | Pull request comment | File, line, rule, table size and the safer way |
| `state` | success or failure | Commit status |  |

### Example

recorded run: large table locks block, a small table warns, a new table is free.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T11:00:00.000Z",
  "pr": {
    "repo": "acme/shop",
    "number": 88,
    "sha": "d00d88"
  },
  "settings": {
    "smallRows": 10000
  },
  "files": [
    {
      "path": "db/migrations/0042_orders_search.sql",
      "status": "added",
      "sql": "-- speed up order search; DROP TABLE orders; is only a comment\nCREATE INDEX idx_orders_email ON public.orders (email);\nALTER TABLE orders\n  ADD COLUMN source text NOT NULL DEFAULT 'web; truncate orders',\n  ALTER COLUMN total TYPE numeric(12,2);\n"
    },
    {
      "path": "db/migrations/0043_coupons.sql",
      "status": "added",
      "sql": "CREATE TABLE coupon_uses (id bigint primary key);\nCREATE INDEX ON coupon_uses (id);\nALTER TABLE \"Coupons\" ADD CONSTRAINT coupons_code_key UNIQUE (code);\n"
    }
  ],
  "tables": [
    {
      "name": "coupons",
      "rows": 420
    },
    {
      "name": "orders",
      "rows": 2400000
    }
  ],
  "indexes": [
    {
      "index": "idx_orders_old",
      "table": "orders"
    }
  ],
  "approved": false
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "repo": "acme/shop",
  "number": 88,
  "sha": "d00d88",
  "verdict": "blocked",
  "state": "failure",
  "description": "2 blocking and 2 other finding(s). A database reviewer must approve.",
  "findings": [
    {
      "file": "db/migrations/0042_orders_search.sql",
      "line": 2,
      "rule": "index-not-concurrent",
      "table": "orders",
      "rows": 2400000,
      "level": "blocking",
      "why": "building an index blocks writes until it finishes",
      "fix": "use CREATE INDEX CONCURRENTLY"
    },
    {
      "file": "db/migrations/0042_orders_search.sql",
      "line": 3,
      "rule": "type-change",
      "table": "orders",
      "rows": 2400000,
      "level": "blocking",
      "why": "changing a type usually rewrites the table and its indexes under an exclusive lock",
      "fix": "add a new column and backfill"
    },
    {
      "file": "db/migrations/0042_orders_search.sql",
      "line": 3,
      "rule": "no-lock-timeout",
      "table": "orders",
      "rows": 2400000,
      "level": "warning",
      "why": "waiting for the lock makes every later query on the table queue behind it",
      "fix": "start with SET lock_timeout = '5s'"
    },
    {
      "file": "db/migrations/0043_coupons.sql",
      "line": 3,
      "rule": "unique-without-index",
      "table": "coupons",
      "rows": 420,
      "level": "warning",
      "why": "the index is built while the table is locked",
      "fix": "CREATE UNIQUE INDEX CONCURRENTLY, then ADD CONSTRAINT USING INDEX"
    }
  ],
  "blocking": 2,
... 3 more lines in cases.json
```

</details>

## Set it up

1. Create a read-only database role and set it as the Postgres credential.
2. Create a Google Sheet with a Checks tab: at, pr, sha, decision, rules.
3. Add a pull_request webhook, set the migrations folder in Settings and connect GitHub, Slack and Google Sheets.
4. Make migration-safety a required status once the team trusts it.

### n8n

The workflow has 28 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Pull request webhook | webhook | yes |
| Settings | set | no |
| Read the event | code | no |
| Worth checking? | if | no |
| List changed files | httpRequest | yes |
| Keep migration files | code | no |
| Any migrations? | if | no |
| Pass pull requests without migrations | httpRequest | yes |
| One item per migration | splitOut | no |
| Fetch migration | httpRequest | yes |
| Collect the SQL | code | no |
| Read table sizes | postgres | yes |
| Keep sizes | code | no |
| Read index owners | postgres | yes |
| Keep indexes | code | no |
| Read earlier decisions | googleSheets | yes |
| Build input | code | no |
| Lint the migrations | code (logic.js) | no |
| Set commit status | httpRequest | yes |
| Anything to say? | if | no |
| Comment findings | httpRequest | yes |
| Log check | googleSheets | yes |
| Blocked? | if | no |
| Ask a database reviewer | slack | yes |
| Approved? | if | no |
| Mark approved | httpRequest | yes |
| Remember the approval | googleSheets | yes |
| Tell the author | httpRequest | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DBA_CHANNEL`, `GITHUB_API`, `MIGRATIONS_PATH`, `SHEET_ID`, `SMALL_ROWS`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/software-engineering/db-migration-safety-check/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin db-migration-safety-check -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/db-migration-safety-check` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the pull request | GitHub webhook | GitHub trigger |
| Fetch the SQL | GitHub | GitHub |
| Read production statistics | PostgreSQL | PostgreSQL |
| Lint | HTTP to serve.py | Webhooks to serve.py |
| Report | GitHub | GitHub |
| Database review | Slack | Slack |
| Record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Migrations written in an ORM language | Only .sql files are read. Generate the SQL in CI and commit it |
| SQL built inside a DO block or function | It is not inspected |
| The database is unreachable | The run fails and no status is set, so a required check keeps the merge waiting |
| A file cannot be read | The run fails rather than passing unread SQL |
| A valid CHECK constraint already proves NOT NULL | It is still flagged. The reviewer can approve it |

**Running it twice.** An approval is stored with the commit, so a redelivered event passes without asking again. A new commit is judged afresh. A redelivery can post the comment twice.

**Security and privacy.** Use a database role that can only read the catalog views. The SQL stays in your systems and GitHub. Put a gateway in front of the webhook that checks X-Hub-Signature-256.

**Limits.** This is a set of pattern rules over tokens, not a SQL parser. It knows PostgreSQL only and reads 100 changed files. Names are compared in lower case. A linter such as Squawk covers more statements.

## Measure it

- Blocking findings fixed before merge
- Approvals against fixes
- Lock incidents caused by migrations

## Sources

- [PostgreSQL: ALTER TABLE](https://www.postgresql.org/docs/current/sql-altertable.html). Lock levels, rewrites, NOT VALID and SET NOT NULL.
- [Squawk rules](https://squawkhq.com/docs/rules). An established Postgres migration linter and its rule list.
- [GitHub REST: pull request files](https://docs.github.com/en/rest/pulls/pulls). Changed files and their status.
- [GitHub REST: commit statuses](https://docs.github.com/en/rest/commits/statuses). Status states and context.
