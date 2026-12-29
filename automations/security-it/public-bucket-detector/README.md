# Public Cloud Storage bucket detector

Every six hours finds Cloud Storage buckets that outsiders can reach, rates them by what is at risk, asks before blocking the critical ones, and tracks the rest until closed.

![Flow of Public Cloud Storage bucket detector: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** cloud-security, google-cloud, storage, data-exposure

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/public-bucket-detector/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin public-bucket-detector` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A bucket is opened to the internet for a quick share and never closed. Listing public buckets is easy; the hard part is knowing which are meant to be public, which hold data, whether a grant is actually in force, and not raising the same alarm every run.

**Who it helps:** Cloud and platform engineers, Security teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Websites and leaks look the same in a scan | Approved buckets have an exception with an expiry date |
| Grants that are already blocked create noise | Public access prevention is taken into account |
| The same finding is posted every run | Each finding is reported once a day until closed, and sooner if it gets worse |

## How it works

**Trigger.** Every six hours across the listed projects.

1. **Load memory** (trigger). Exceptions and open findings.
2. **Inventory** (fetch). Lists buckets in each project with their ACLs.
3. **Read each bucket** (fetch). IAM policy, up to 200 object names and one request without a credential.
4. **Judge** (logic). Rates exposure and decides what is due.
5. **Approve a block** (human). Critical findings wait 30 minutes for a decision.
6. **Block** (action). Sets public access prevention to enforced.
7. **Follow up** (action). Ticket for new findings, reminders, and closure notes.
8. **Remember** (store). Saves open findings and removes closed ones.

### Decision rules

- allUsers and allAuthenticatedUsers are public. IAM grants always count; ACLs only when uniform access is off.
- Public access prevention set to enforced overrides every grant.
- Public write access, or a sensitive object name, is critical even with an exception.
- Otherwise an exception in date is allowed, an expired one is medium, none is high.
- A finding is raised again after 24 hours, or at once if it gets worse.
- A vanished bucket is closed only when every project was listed. An unreadable policy is never treated as private.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `buckets` | array | Cloud Storage JSON API | yes | Settings, ACLs, IAM policy, object names and an anonymous probe |
| `exceptions` | array | Exceptions tab | no | bucket, expires, reason |
| `open` | array | Postgres | no | Findings not yet closed |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `actions` | array | Slack, Jira and Cloud Storage | lock, ticket, remind or resolved |
| `state` | array | Postgres |  |

### Example

A website by exception, a new exposure, a public database dump and a fixed bucket.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-06T06:00:00.000Z",
  "failedProjects": [],
  "buckets": [
    {
      "name": "example-site",
      "project": "example-prod",
      "owner": "web",
      "pap": "inherited",
      "uniform": true,
      "website": true,
      "acl": [],
      "defaultAcl": [],
      "iam": [
        {
          "role": "roles/storage.objectViewer",
          "members": [
            "allUsers"
          ]
        }
      ],
      "objects": [
        "index.html",
        "app.js"
      ],
      "anonymous": true
    },
    {
      "name": "example-exports",
      "project": "example-prod",
      "owner": "",
      "pap": "inherited",
      "uniform": true,
      "website": false,
      "acl": [],
      "defaultAcl": [],
      "iam": [
        {
          "role": "roles/storage.objectViewer",
          "members": [
            "allUsers"
          ]
        }
      ],
      "objects": [
        "report.pdf"
      ],
      "anonymous": true
    },
    {
      "name": "example-dumps",
      "project": "example-data",
      "owner": "data",
      "pap": "inherited",
      "uniform": true,
      "website": false,
      "acl": [],
      "defaultAcl": [],
      "iam": [
        {
          "role": "roles/storage.objectViewer",
          "members": [
            "allUsers"
          ]
        }
      ],
      "objects": [
        "2026/db.sql.gz"
      ],
      "anonymous": true
... 39 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "actions": [
    {
      "action": "ticket",
      "bucket": "example-exports",
      "title": "HIGH: gs://example-exports is public (example-prod, owner unlabelled)",
      "detail": "HIGH: gs://example-exports is public (example-prod, owner unlabelled)\nGrants: allUsers via roles/storage.objectViewer\nNo sensitive names in the first 200 objects\nConfirmed: listing works without a credential",
      "question": ""
    },
    {
      "action": "lock",
      "bucket": "example-dumps",
      "title": "CRITICAL: gs://example-dumps is public (example-data, owner data)",
      "detail": "CRITICAL: gs://example-dumps is public (example-data, owner data)\nGrants: allUsers via roles/storage.objectViewer\nSensitive names: 2026/db.sql.gz\nConfirmed: listing works without a credential",
      "question": "CRITICAL: gs://example-dumps is public (example-data, owner data)\nGrants: allUsers via roles/storage.objectViewer\nSensitive names: 2026/db.sql.gz\nConfirmed: listing works without a credential\n\nEnforce public access prevention on this bucket now?"
    },
    {
      "action": "resolved",
      "bucket": "example-old",
      "title": "example-old is no longer an open finding",
      "detail": "",
      "question": ""
    }
  ],
  "state": [
    {
      "bucket": "example-exports",
      "severity": "high",
      "lastAlerted": "2026-01-06T06:00:00.000Z"
    },
    {
      "bucket": "example-dumps",
      "severity": "critical",
      "lastAlerted": "2026-01-06T06:00:00.000Z"
    }
  ],
  "closed": [
    "example-old"
  ],
  "summary": "Bucket check of 4: 1 critical, 1 new, 0 reminders, 1 closed, 1 allowed by exception, 0 blocked by prevention, 0 already reported."
}
```

</details>

## Set it up

1. Create table bucket_findings(bucket text primary key, severity text, first_seen timestamptz, last_alerted timestamptz).
2. Add an Exceptions tab with bucket, expires (YYYY-MM-DD as text) and reason.
3. Create an OAuth2 credential for Google Cloud with storage read access, plus storage.buckets.update for blocking.
4. List your projects in Settings and connect Slack and Jira.

### n8n

The workflow has 31 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every six hours | scheduleTrigger | no |
| Settings | set | no |
| Read exceptions | googleSheets | yes |
| Read open findings | postgres | yes |
| Wait for memory | merge | no |
| Project list | code | no |
| One item per project | splitOut | no |
| List buckets | httpRequest | yes |
| Collect buckets | code | no |
| Any buckets? | if | no |
| One item per bucket | splitOut | no |
| Read IAM policy | httpRequest | yes |
| Sample object names | httpRequest | yes |
| Try it anonymously | httpRequest | yes |
| Build input | code | no |
| Judge exposure | code (logic.js) | no |
| Anything to say? | if | no |
| Post summary | slack | yes |
| One item per action | splitOut | no |
| Route by action | switch | no |
| Ask to block public access | slack | yes |
| Block approved? | if | no |
| Enforce public access prevention | httpRequest | yes |
| Confirm blocked | slack | yes |
| Warn still exposed | slack | yes |
| Open exposure ticket | jira | yes |
| Tell channel about ticket | slack | yes |
| Remind owner | slack | yes |
| Report closed finding | slack | yes |
| Save open findings | postgres | yes |
| Forget closed findings | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CHANNEL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `PROJECTS`, `SHEET_ID`.

```bash
python3 automations/security-it/public-bucket-detector/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin public-bucket-detector -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/public-bucket-detector` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Load memory | Google Sheets, PostgreSQL | Google Sheets, PostgreSQL |
| Inventory | HTTP | Webhooks by Zapier |
| Read each bucket | HTTP | Webhooks by Zapier |
| Judge | HTTP to serve.py | Webhooks to serve.py |
| Approve a block | Slack | Slack |
| Block | HTTP | Webhooks by Zapier |
| Follow up | Jira, Slack | Jira, Slack |
| Remember | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A project cannot be listed | The summary names it and no finding is closed for vanishing |
| An IAM policy cannot be read | The bucket is named as not judged and its finding stays open |
| Nobody approves the block | After 30 minutes the channel is told the bucket is still public |
| Enforcing breaks a real website | Set the bucket back to inherited, then add an exception. Write access stays critical |

**Running it twice.** Findings are keyed by bucket. A run inside 24 hours of the last alert says nothing new about it.

**Security and privacy.** Use a service account that can read buckets and policies; give update rights only if you want the block step. Object contents are never downloaded.

**Limits.** Sees bucket level grants, not single object ACLs, signed URLs or load balancer backends. Organisation policy that already blocks access is not read, so an inherited bucket may be reported although it is protected. Only the first 1,000 buckets per project and 200 names per bucket are read.

## Measure it

- Open findings by severity
- Hours from exposure to closure
- Exceptions past expiry
- Buckets with prevention enforced

## Sources

- [Cloud Storage: public access prevention](https://docs.cloud.google.com/storage/docs/public-access-prevention). What enforced blocks, and inheritance from organisation policy.
- [Cloud Storage JSON API: buckets](https://docs.cloud.google.com/storage/docs/json_api/v1/buckets). Bucket fields used.
- [Cloud Storage JSON API: buckets.getIamPolicy](https://docs.cloud.google.com/storage/docs/json_api/v1/buckets/getIamPolicy). IAM bindings.
- [Amazon S3 Block Public Access](https://docs.aws.amazon.com/AmazonS3/latest/userguide/access-control-block-public-access.html). The same idea on AWS, where turning it on account-wide is the usual advice.
