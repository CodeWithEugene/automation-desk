# Backup restore verification

Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy.

![Flow of Backup restore verification: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** backup, disaster-recovery, postgres, digitalocean

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/backup-restore-verification/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin backup-restore-verification` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A backup job that reports success can still leave nothing to restore. In 2017 GitLab found an empty backup bucket in the middle of an outage. The dump tool had the wrong version, and the failure emails had been rejected. Restore tests catch this, but they are slow and dull, so they are skipped. A quick look at a restored copy also misleads. The source has moved on since the backup, so plain row counts never match, and people get used to ignoring the gap.

**Who it helps:** Database owners, Platform and SRE teams, Teams that need restore evidence for an audit.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Restore tests happen once a year or after a scare | One runs every week without anybody starting it |
| Row counts never match because the source keeps changing | The source is counted only up to the backup time, so a gap means something |
| Test copies with production data are forgotten and keep costing money | The copy accepts connections only from the runner and is deleted after the check. Any leftover is named in the next report |
| Nobody can prove when a restore last worked | Each drill stores backup age, restore time, row counts and findings |

## How it works

**Trigger.** Weekly, on Tuesday at 06:00. A backup that was already tested is skipped while it is still fresh.

1. **Weekly schedule** (trigger). Starts a drill for one cluster.
2. **Pick a backup** (decision). Reads the backups, the cluster, earlier drills and old copies. A fresh backup that was already tested ends the run.
3. **Restore into a new cluster** (action). Creates a one-node copy that only the runner can reach. Checks it after 20 minutes and, if needed, after another 40.
4. **Measure both sides** (fetch). Runs one query on the source and on the copy: rows up to the backup time, newest row, and counts of database objects.
5. **Judge the backup** (logic). Checks age, size, restore time, rows, newest row and missing objects. Sorts findings into problems and warnings.
6. **Save the evidence** (store). Writes the drill to restore_drills before anyone is asked anything.
7. **Tell people** (action). Posts each result. Warnings open a ticket. Failures also email the owner, and a second failure in a row goes to the leads.
8. **Decide about a failed copy** (human). A person chooses whether to delete it or keep it to investigate.
9. **Clean up** (action). Deletes the copy, then lists copies again and warns if it is still there.

### Decision rules

- No backup, or a newest backup older than 26 hours, is a failure. DigitalOcean takes one a day, so this allows 2 hours of delay.
- Source rows are counted only up to the backup time. A table that lacks more than 0.5% of them, is empty or is missing is a failure.
- The newest row in the copy may be at most 60 minutes older than the newest source row before the backup.
- A copy that is not online at the second check is a failure. A copy that is ready later than the target of 60 minutes is a warning.
- Fewer tables, indexes, constraints or functions than the source is a warning, because a migration after the backup looks the same.
- A backup below 70% of the size of the one before is a warning. Set this limit from your own history.
- Problems make the drill fail. Warnings alone make it degraded. Two failures in a row go to the leads.
- A copy from a passed or degraded drill is deleted. A person decides about a failed one.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `backup` | {createdAt, sizeGb, previousSizeGb, alreadyTested} or null | DigitalOcean API | no | Null means that there is no backup, which is a failure |
| `restore` | {copyId, online, minutes} or null | DigitalOcean API | no | Minutes from the create request to the check that found it online |
| `source` | array of {kind, name, count, newest} | Source database | yes | Rows up to the backup time, plus counts of tables, indexes, constraints and functions |
| `restored` | array of {kind, name, count, newest} | Restored copy | yes | The same query |
| `earlier` | array of {startedAt, status} | Postgres restore_drills | yes | Newest first |
| `leftovers` | array of {name, createdAt} | DigitalOcean API | yes | Copies from earlier drills that still exist |
| `settings` | object | Settings | yes | Limits and the list of critical tables |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | pass, degraded or fail | Routing |  |
| `findings` | array of {level, text} | Slack, Jira and Postgres |  |
| `tables` | array of {name, sourceRows, restoredRows, gapPct} | Postgres restore_drills |  |
| `backupAgeHours and restoreMinutes` | number | Postgres restore_drills | Measured against the recovery targets |
| `failuresInRow and escalate` | number and true or false | Slack |  |
| `copyId` | text or null | Clean up |  |
| `message` | text | Slack, Jira and Gmail |  |

### Example

Data is complete, but the restore took longer than the target.

<details><summary>Input</summary>

```json
{
  "now": "2026-06-02T06:00:00.000Z",
  "cluster": {
    "id": "9cc10173-e9ea-4176-9dbc-a4cee4c4ff30",
    "name": "shop-db"
  },
  "backup": {
    "createdAt": "2026-06-02T00:40:12Z",
    "sizeGb": 12.4,
    "previousSizeGb": 12.3,
    "alreadyTested": false
  },
  "earlier": [
    {
      "startedAt": "2026-05-26T06:00:00Z",
      "status": "fail"
    },
    {
      "startedAt": "2026-05-19T06:00:00Z",
      "status": "pass"
    }
  ],
  "leftovers": [
    {
      "name": "restore-drill-shop-db-20260526",
      "createdAt": "2026-05-26T06:00:04Z"
    }
  ],
  "restore": {
    "copyId": "3f2b7c1e-5d94-4a0b-8a77-2c6f1d0e9b55",
    "online": true,
    "minutes": 65
  },
  "source": [
    {
      "kind": "table",
      "name": "public.orders",
      "count": 250000,
      "newest": "2026-06-02T00:39:58Z"
    },
    {
      "kind": "table",
      "name": "public.customers",
      "count": 31200,
      "newest": "2026-06-02T00:31:07Z"
    },
    {
      "kind": "table",
      "name": "public.payments",
      "count": 18400,
      "newest": "2026-06-02T00:38:44Z"
    },
    {
      "kind": "objects",
      "name": "tables",
      "count": 18,
      "newest": null
    },
    {
      "kind": "objects",
      "name": "indexes",
      "count": 42,
      "newest": null
    },
    {
      "kind": "objects",
      "name": "constraints",
      "count": 61,
      "newest": null
    },
... 86 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "degraded",
  "backupAgeHours": 5.3,
  "restoreMinutes": 65,
  "failuresInRow": 0,
  "escalate": false,
  "copyId": "3f2b7c1e-5d94-4a0b-8a77-2c6f1d0e9b55",
  "findings": [
    {
      "level": "warn",
      "text": "The copy was seen ready after 65 min (target 60 min)"
    }
  ],
  "tables": [
    {
      "name": "public.orders",
      "sourceRows": 250000,
      "restoredRows": 250000,
      "gapPct": 0
    },
    {
      "name": "public.customers",
      "sourceRows": 31200,
      "restoredRows": 31200,
      "gapPct": 0
    },
    {
      "name": "public.payments",
      "sourceRows": 18400,
      "restoredRows": 18398,
      "gapPct": 0.01
    }
  ],
  "message": "Restore drill for shop-db passed with warnings.\nBackup from 2026-06-02T00:40:12Z, 5.3 h old, 12.4 GB.\nCopy ready within 65 min. 3 table(s) compared.\n- Warning: The copy was seen ready after 65 min (target 60 min)\nOld test copies still cost money: restore-drill-shop-db-20260526 (since 2026-05-26). Delete them by hand."
}
```

</details>

## Set it up

1. Run [schema.sql](schema.sql) in a database that is not on the tested cluster, and connect it to the three restore_drills nodes.
2. Create a DigitalOcean token that can read, create and delete databases, view database credentials and create tags. Store it as a Header Auth credential: name Authorization, value Bearer and the token.
3. In Settings enter the cluster ID, database name, the public IPv4 address of the runner, channels and limits. List your critical tables, each with a timestamp column that is set once when a row is added.
4. Create a read-only user on the source for Measure source.
5. For Measure copy, create a Postgres credential whose host, port, user and password are expressions: {{ $json.host }}, {{ $json.port }}, {{ $json.user }} and {{ $json.password }}. Enter the database name and turn SSL on.
6. The Python and Rust versions read DIGITALOCEAN_TOKEN, DATABASE_URL and SOURCE_DATABASE_URL, and take the settings from environment variables.
7. Run it once by hand. Compare the restore time with your recovery target, then set the waits and limits.
8. After the first drill, open the test copy's trusted sources and check that only the runner address is listed. DigitalOcean accepts rules in the create request but does not say that they apply to a restore.

### n8n

The workflow has 42 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every week | scheduleTrigger | no |
| Settings | set | no |
| Read earlier drills | postgres | yes |
| List backups | httpRequest | yes |
| Read source cluster | httpRequest | yes |
| Find old copies | httpRequest | yes |
| Wait for facts | merge | no |
| Plan drill | code | no |
| Something to test? | if | no |
| Log skipped drill | postgres | yes |
| Untested backup? | if | no |
| Create test copy | httpRequest | yes |
| Wait for restore | wait | no |
| Check copy | httpRequest | yes |
| Online? | if | no |
| Wait longer | wait | no |
| Check copy again | httpRequest | yes |
| Copy details | code | no |
| Copy usable? | if | no |
| Measure source | postgres | yes |
| Measure copy | postgres | yes |
| Wait for both | merge | no |
| Build input | code | no |
| Judge the backup | code (logic.js) | no |
| Save drill | postgres | yes |
| Route by result | switch | no |
| Post result | slack | yes |
| Open ticket | jira | yes |
| Email data owner | gmail | yes |
| Failing repeatedly? | if | no |
| Escalate | slack | yes |
| Failed copy to keep? | if | no |
| Ask to delete copy | slack | yes |
| Delete it? | if | no |
| Say it stays | slack | yes |
| Copy made? | if | no |
| Confirm target | code | no |
| Delete copy | httpRequest | yes |
| Let deletion finish | wait | no |
| List remaining copies | httpRequest | yes |
| Still there? | if | no |
| Warn about copy | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `DIGITALOCEAN_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN`, `SOURCE_DATABASE_URL` in the environment.
Optional settings: `CLUSTER_ID`, `DATABASE_NAME`, `ESCALATE_AFTER`, `ESCALATION_CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MAX_LAG_MINUTES`, `MAX_ROW_GAP_PCT`, `MIN_SIZE_PCT`, `OWNER_EMAIL`, `RPO_HOURS`, `RTO_MINUTES`, `RUNNER_IP`, `SLACK_CHANNEL`, `TABLES`.

```bash
python3 automations/devops-sre/backup-restore-verification/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin backup-restore-verification -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/backup-restore-verification` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekly schedule | Scheduler | Schedule by Zapier |
| Pick a backup | HTTP, PostgreSQL and Router | Webhooks by Zapier, PostgreSQL and Filter |
| Restore into a new cluster | HTTP and Sleep | Webhooks by Zapier and Delay |
| Measure both sides | PostgreSQL | PostgreSQL |
| Judge the backup | HTTP to serve.py | Webhooks to serve.py |
| Save the evidence | PostgreSQL | PostgreSQL |
| Tell people | Slack, Jira, Gmail | Slack, Jira, Gmail |
| Decide about a failed copy | Slack | Slack |
| Clean up | HTTP | Webhooks by Zapier |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The run crashes after the copy was made | The copy keeps running. The next drill finds it by its tag and names it in the report |
| The delete step is given the wrong cluster | It deletes only the ID that this run created, and refuses if the name lacks the restore-drill prefix or the ID is the source |
| Restores take longer than an hour | Raise the two waits and the restore target. The measured time is an upper bound because it is read only at the checks |
| Old rows are edited or deleted after the backup | Deletions show up as extra rows in the copy and raise a warning. Edits are not detected |
| The account has reached its cluster limit | The create request fails and so does the run. Set an error workflow so that somebody hears about it |
| Nobody answers about a failed copy | It stays after two days and the next report lists it |

**Running it twice.** Each backup is tested once. The drill is saved under the backup time, and a second run for the same fresh backup only logs a skip. If a run fails before that, the next one makes a new copy, and the unfinished one is listed as a leftover.

**Security and privacy.** The copy holds production data. It is created with a firewall rule for the runner's address only and removed after the check. The API answers contain its password, so turn off saved execution data in n8n and limit who can open the workflow. Use a read-only user on the source.

**Limits.** This proves that one provider backup restores and that chosen tables are complete. It does not check every page, compare values row by row, or test the application on top. It covers one PostgreSQL cluster per copy of the workflow. Exact counts read whole tables, so point the source query at a replica if tables are very large.

## Measure it

- Days since the last restore that worked
- Backup age at the drill
- Minutes until the copy is usable
- Failed drills by cause
- Test copies older than a day

## Sources

- [GitLab: postmortem of the database outage of January 31, 2017](https://about.gitlab.com/blog/postmortem-of-database-outage-of-january-31/). Backups had failed unnoticed, and nobody was responsible for testing them.
- [GitLab runbook: CustomersDot backups](https://runbooks.gitlab.com/customersdot/backups/). How one team does this today: a pipeline restores the newest backup, and a verify job queries it.
- [DigitalOcean: restore PostgreSQL from backups](https://docs.digitalocean.com/products/databases/postgresql/how-to/restore-from-backups/). Daily backups kept for seven days. A restore makes a new cluster.
- [DigitalOcean OpenAPI: create a database cluster](https://raw.githubusercontent.com/digitalocean/openapi/main/specification/resources/databases/databases_create_cluster.yml). The backup_restore, rules and tags fields.
- [n8n community: credentials set by expression](https://community.n8n.io/t/credentials-dynamically/292945). How one Postgres node can reach a new host in each run.
