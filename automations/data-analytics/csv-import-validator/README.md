# CSV import validator with row quarantine

Checks an uploaded CSV against a column contract before it touches the database, loads the good rows, holds back the bad ones with line numbers, and asks the data owner when the file looks wrong as a whole.

![Flow of CSV import validator with row quarantine: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Data engineering and analytics](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** csv, data-import, validation, postgres, google-drive

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/data-analytics/csv-import-validator/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin csv-import-validator` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

CSV files arrive from partners, vendors and colleagues, and an import script either fails on the first bad line or loads everything. Semicolons, byte-order marks, day-first dates, doubled uploads, formulas in name fields and exports cut off halfway all get through, and someone finds out weeks later.

**Who it helps:** Operations teams that receive data files, Analysts who own a database table, Anyone who maintains an import script.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| One bad line stops the whole import | Good rows load and bad rows are listed with line and reason |
| The same file is uploaded twice | The content hash is checked and the second upload changes nothing |
| A half-finished export replaces a full one | A file far smaller than usual waits for the data owner |
| The sender hears nothing until something breaks | The sender gets a report of exactly what to fix |

## How it works

**Trigger.** An upload form or script sends the Drive file ID, the dataset name and the uploader's address.

1. **Receive the upload** (trigger). Takes the file ID and dataset. Refuses files over the size limit.
2. **Skip repeats** (decision). Compares the Drive content hash with loaded files.
3. **Gather rules and history** (fetch). Reads the column contract, recent row counts, the file itself and keys already loaded.
4. **Check the file** (logic). Parses quoted CSV, maps headers, checks every value and every key, and grades the file.
5. **Ask the data owner** (human). Shows the problems when a file is doubtful as a whole.
6. **Load good rows** (action). Inserts in one statement and compares the count with what was sent.
7. **Quarantine and report** (action). Writes rejected rows to a sheet and emails the sender.
8. **Log the import** (store). Records loaded, rejected, refused and duplicate files.

### Decision rules

- The delimiter is the comma, semicolon or tab seen most often outside quotes in the header line.
- Headers match the contract by name or alias, ignoring case and punctuation. A missing required column, or two headers for one column, rejects the file.
- Dates must be YYYY-MM-DD and real. Numbers must be plain, with no thousands separators. In semicolon files 12,5 means 12.5.
- Free text and email values that start with =, +, - or @ are held back, because a spreadsheet would run them as formulas. Phone and number columns are checked by their own shape.
- Exact copies of a row keep the first one. Rows that share a key but differ are all held back. Keys already in the table are held back.
- Above 10% bad rows a person decides. Above 40% nothing loads.
- With at least three earlier loads, a file with fewer than half the median rows waits for a person.
- A file that is not valid UTF-8, has an unclosed quote, no data rows or too many rows is rejected.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `file` | {id, name, md5, dataset, uploader} | Webhook and Drive metadata | yes |  |
| `text` | text | Drive download | yes |  |
| `contract` | array of {column, aliases, type, required, unique, allowed, min, max} | Contracts tab | yes |  |
| `existingKeys` | array of text | Target table | no | Keys already loaded that appear in the file |
| `previousRows` | array of numbers | Import log | no | Row counts of the last five loads |
| `settings` | object | Settings | yes | maxRows, maxBadPct, rejectBadPct, sizeDropPct |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | clean, partial, approve or reject | Routing |  |
| `rows` | array | Target table |  |
| `rejected` | array | Rejected sheet and email | Line, column, value and problem |
| `reasons` | array | Data owner and uploader |  |

### Example

recorded run: one bad date is held back, the rest load.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "file": {
    "id": "1AbCdEfGhIj",
    "name": "contacts.csv",
    "md5": "9e107d9d372bb6826bd81d3542a419d6",
    "dataset": "contacts",
    "uploader": "ops@example.com"
  },
  "text": "﻿Email,Full Name,Signup Date,Plan,Seats\nuser1@example.com,User 1,2026-12-01,pro,2\nuser2@example.com,User 2,2026-12-01,pro,2\nuser3@example.com,User 3,2026-12-01,pro,2\nuser4@example.com,User 4,2026-12-01,pro,2\nuser5@example.com,User 5,2026-12-01,pro,2\nuser6@example.com,User 6,2026-12-01,pro,2\nuser7@example.com,User 7,2026-12-01,pro,2\nuser8@example.com,User 8,2026-12-01,pro,2\nuser9@example.com,\"Ng, Dee\",2026-12-02,PRO,4\nuser10@example.com,User 10,01/12/2026,pro,2\nuser11@example.com,User 11,2026-12-01,pro,2\nuser12@example.com,User 12,2026-12-01,pro,2\n",
  "contract": [
    {
      "column": "email",
      "aliases": [
        "e-mail",
        "email address"
      ],
      "type": "email",
      "required": true,
      "unique": true,
      "allowed": [],
      "min": null,
      "max": null
    },
    {
      "column": "name",
      "aliases": [
        "full name"
      ],
      "type": "text",
      "required": true,
      "unique": false,
      "allowed": [],
      "min": null,
      "max": null
    },
    {
      "column": "signup_date",
      "aliases": [
        "signup date"
      ],
      "type": "date",
      "required": true,
      "unique": false,
      "allowed": [],
      "min": null,
      "max": null
    },
    {
      "column": "plan",
      "aliases": [],
      "type": "text",
      "required": true,
      "unique": false,
      "allowed": [
        "free",
        "pro",
        "team"
      ],
      "min": null,
      "max": null
    },
    {
      "column": "seats",
      "aliases": [],
      "type": "integer",
      "required": false,
      "unique": false,
      "allowed": [],
      "min": 1,
... 16 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "partial",
  "route": "load",
  "totalRows": 12,
  "badRows": 1,
  "badPct": 8.3,
  "reasons": [],
  "rows": [
    {
      "key": "user1@example.com",
      "data": {
        "email": "user1@example.com",
        "name": "User 1",
        "signup_date": "2026-12-01",
        "plan": "pro",
        "seats": 2
      }
    },
    {
      "key": "user2@example.com",
      "data": {
        "email": "user2@example.com",
        "name": "User 2",
        "signup_date": "2026-12-01",
        "plan": "pro",
        "seats": 2
      }
    },
    {
      "key": "user3@example.com",
      "data": {
        "email": "user3@example.com",
        "name": "User 3",
        "signup_date": "2026-12-01",
        "plan": "pro",
        "seats": 2
      }
    },
    {
      "key": "user4@example.com",
      "data": {
        "email": "user4@example.com",
        "name": "User 4",
        "signup_date": "2026-12-01",
        "plan": "pro",
        "seats": 2
      }
    },
    {
      "key": "user5@example.com",
... 83 more lines in cases.json
```

</details>

## Set it up

1. Create the tables: csv_imports(file_id text, dataset text, md5 text, file_name text, status text, total_rows int, loaded_rows int, reasons text, created_at timestamptz) and imported_records(dataset text, record_key text, data jsonb, file_id text, primary key (dataset, record_key)).
2. Create a sheet with a Contracts tab: dataset, column, aliases, type, required, unique, allowed, min, max. Types are text, email, integer, decimal, date and phone. Separate lists with |. Add a Rejected tab: fileId, fileName, line, column, value, problem.
3. Put the sheet ID and Slack channel in Settings and connect Google Drive, Google Sheets, Postgres, Slack and Gmail.
4. Set a secret on the webhook and have your upload step call it.
5. Build a view over imported_records that casts the JSON fields into the columns your reports need.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Upload webhook | webhook | yes |
| Settings | set | no |
| Check request | code | no |
| Get file details | httpRequest | yes |
| Small enough? | if | no |
| Refuse large file | gmail | yes |
| Find earlier import | postgres | yes |
| New content? | if | no |
| Record duplicate | postgres | yes |
| Tell uploader duplicate | gmail | yes |
| Read contract | googleSheets | yes |
| Read recent sizes | postgres | yes |
| Download file | httpRequest | yes |
| Find existing keys | postgres | yes |
| Wait for rules and data | merge | no |
| Build input | code | no |
| Check file | code (logic.js) | no |
| Route by outcome | switch | no |
| Ask data owner | slack | yes |
| Approved? | if | no |
| Record refusal | postgres | yes |
| Email refusal | gmail | yes |
| Load rows | postgres | yes |
| Count inserted | code | no |
| Record import | postgres | yes |
| Count mismatch? | if | no |
| Alert count mismatch | slack | yes |
| Post summary | slack | yes |
| Email import report | gmail | yes |
| Record rejection | postgres | yes |
| Email rejection | gmail | yes |
| One row per problem | splitOut | no |
| Append rejected rows | googleSheets | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `DRIVE_API`, `MAX_BAD_PCT`, `MAX_BYTES`, `MAX_ROWS`, `REJECT_BAD_PCT`, `SHEET_ID`, `SIZE_DROP_PCT`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/data-analytics/csv-import-validator/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin csv-import-validator -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/csv-import-validator` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the upload | Webhooks | Webhooks by Zapier |
| Skip repeats | PostgreSQL | PostgreSQL |
| Gather rules and history | Google Sheets, Google Drive, PostgreSQL | Google Sheets, Google Drive, PostgreSQL |
| Check the file | HTTP to serve.py | Webhooks to serve.py |
| Ask the data owner | Slack | Slack |
| Load good rows | PostgreSQL | PostgreSQL |
| Quarantine and report | Google Sheets, Gmail | Google Sheets, Gmail |
| Log the import | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Another load adds the same keys between the check and the insert | The insert leaves existing rows alone, and a difference between sent and inserted counts raises an alert |
| The run stops after the insert but before the log entry | Sending the webhook again finds the keys already loaded and rejects the rows, so nothing is doubled. Add the log entry by hand |
| The file uses another text encoding | It is rejected with that reason rather than loaded with broken names |
| Nobody answers the approval | Nothing loads and the run waits. Set a time limit on the Slack node |

**Running it twice.** The content hash of the file is checked against loaded imports, and the target table has a unique key per dataset. A repeat upload changes nothing.

**Security and privacy.** The webhook needs a header token. The file ID is checked before it is put in a URL. Values go to Postgres as parameters. Rejected values are cut to 80 characters and written as raw text, so sheets do not run them. Both the sheet and the emails can hold personal data, so restrict who sees them.

**Limits.** Checks one file against one contract. It does not repair values, convert encodings or check references to other tables. Keys are compared without case, and very large tables need the key lookup replaced by a staging table and a join.

## Measure it

- Share of rows held back per sender
- Files rejected per month
- Time from upload to load
- Problems found after loading

## Sources

- [RFC 4180: Common Format and MIME Type for CSV Files](https://www.rfc-editor.org/rfc/rfc4180). Quoting rules the parser follows.
- [OWASP: CSV Injection](https://community.owasp.org/attacks/CSV_Injection). Which leading characters spreadsheets treat as formulas.
- [Google Drive API: download files](https://developers.google.com/workspace/drive/api/guides/manage-downloads). The alt=media request used to read the file.
- [csvbase: how people handle a messy published CSV](https://csvbase.com/blog/5). A real file with a trailing comma on every line, and the manual cleanup it forces.
- [PostgreSQL INSERT and ON CONFLICT](https://www.postgresql.org/docs/current/sql-insert.html). Why returned rows show what was really inserted.
