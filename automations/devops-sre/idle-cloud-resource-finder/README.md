# Idle cloud resource finder with snapshot-first cleanup

Scans a Google Cloud project each week for unattached disks, unused static IPs and idle VMs, waits out a grace period, asks before removing anything, and snapshots every disk before deleting it.

![Flow of Idle cloud resource finder with snapshot-first cleanup: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [DevOps and SRE](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** gcp, cloud-cost, cleanup, finops

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/devops-sre/idle-cloud-resource-finder/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin idle-cloud-resource-finder` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Disks and static IPs outlive the machines they were made for, and keep billing. Listing them is easy. Removing them is the hard part: nobody knows whether a disk still matters, a released IP may still be in DNS, a disk may be reattached while someone is reading the report, and Kubernetes owns some of them. So the list is read, argued about and left alone.

**Who it helps:** Platform and DevOps teams, FinOps leads, Small companies with one shared cloud project.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone runs a list command now and then and pastes it into chat | A weekly scan reports only what is new and remembers what it already said |
| Nobody dares delete a disk | Each disk is snapshotted, the snapshot is checked, and only then is the disk deleted |
| A released IP turns out to be in DNS | Addresses that a DNS record points to are never released |
| The list is stale by the time it is approved | Each resource is read again after approval and skipped if it changed |

## How it works

**Trigger.** Every Monday morning.

1. **Weekly schedule** (trigger). Starts the scan.
2. **Take inventory** (fetch). Lists disks, addresses, VMs, DNS records and daily CPU peaks, and reads the price list and ledger.
3. **Judge resources** (logic). Applies the idle rules and the grace period.
4. **Report new findings** (action). Posts them with owner and cost and records them. Idle VMs get one ticket.
5. **Ask for approval** (human). Lists what would be removed. A refusal is remembered for 90 days.
6. **Check again** (decision). Reads each approved resource again and drops any that changed.
7. **Snapshot and verify** (action). Snapshots each disk and waits until the snapshot is ready and belongs to that disk.
8. **Remove and record** (action). Deletes verified disks, releases free addresses and writes both to the ledger.

### Decision rules

- A disk is a candidate when it is READY, has no users and has been unattached for at least 15 days. That is the window Google's idle recommender uses.
- A static IP is a candidate when it is external, RESERVED, has no users and was created at least 15 days ago.
- A keep-until label dated today or later protects any resource.
- Disks named pvc- or gke-, or described as made by Kubernetes, are reported and never removed.
- An address that a DNS record points to, or that could not be checked against DNS, is never released.
- A resource is offered for removal only when it was first reported at least 7 days ago. A report from before the disk was last detached does not count.
- A refusal keeps a resource off the list for 90 days.
- A VM stopped for 30 days or more, or with every daily CPU peak under 5% over at least 14 days, is reported once in 90 days and never touched.
- If any location or page was not read, nothing is removed in that run.
- At most 20 removals are asked for in one run, the most expensive first.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `disks` | array of {key, sizeGb, type, users, createdAt, lastDetachAt, labels} | Compute Engine aggregated disk list | yes |  |
| `addresses` | array of {key, address, status, addressType, createdAt} | Compute Engine aggregated address list | yes |  |
| `vms` | array of {key, status, lastStopAt, diskKeys, cpuPeaks} | Compute Engine and Cloud Monitoring | yes |  |
| `dns` | array of {ip, name} | One Cloud DNS managed zone | no | If it cannot be read, no address is released |
| `prices` | map of disk type or 'address' to monthly USD | Google Sheet | no | Per GB for disks. A missing price is shown as not estimated |
| `ledger` | array of {resource, status, at} | Google Sheet | yes | What earlier runs reported, removed or were told to keep |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `findings` | array | Slack, ledger and Jira | Resources reported for the first time |
| `remove` | array | Approver | Resources past the grace period, most expensive first |
| `status` | ok or partial | Slack | A partial scan removes nothing |

### Example

recorded run: two ready, five new.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-28T07:00:00.000Z",
  "project": "YOUR_PROJECT_ID",
  "disks": [
    {
      "key": "disk/us-central1-a/orders-db-old",
      "id": "5001",
      "name": "orders-db-old",
      "zone": "us-central1-a",
      "sizeGb": 500,
      "type": "pd-ssd",
      "status": "READY",
      "users": 0,
      "createdAt": "2026-02-01T07:00:00.000Z",
      "lastDetachAt": "2026-11-01T07:00:00.000Z",
      "description": "",
      "labels": {
        "owner": "amara"
      }
    },
    {
      "key": "disk/us-central1-b/etl-scratch",
      "id": "5002",
      "name": "etl-scratch",
      "zone": "us-central1-b",
      "sizeGb": 200,
      "type": "pd-standard",
      "status": "READY",
      "users": 0,
      "createdAt": "2026-09-01T07:00:00.000Z",
      "lastDetachAt": "2026-12-01T07:00:00.000Z",
      "description": "",
      "labels": {}
    },
    {
      "key": "disk/us-central1-a/pvc-7f3a",
      "id": "5003",
      "name": "pvc-7f3a",
      "zone": "us-central1-a",
      "sizeGb": 100,
      "type": "pd-balanced",
      "status": "READY",
      "users": 0,
      "createdAt": "2026-06-01T07:00:00.000Z",
      "lastDetachAt": "2026-10-01T07:00:00.000Z",
      "description": "",
      "labels": {}
    },
    {
      "key": "disk/us-central1-a/build-runner",
      "id": "5004",
      "name": "build-runner",
      "zone": "us-central1-a",
      "sizeGb": 100,
      "type": "pd-balanced",
      "status": "READY",
      "users": 1,
      "createdAt": "2026-01-10T07:00:00.000Z",
      "lastDetachAt": null,
      "description": "",
      "labels": {}
    },
    {
      "key": "disk/us-central1-a/api-1",
      "id": "5005",
      "name": "api-1",
      "zone": "us-central1-a",
      "sizeGb": 50,
      "type": "pd-balanced",
      "status": "READY",
... 145 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "ok",
  "report": true,
  "findings": [
    {
      "kind": "disk",
      "key": "disk/us-central1-b/etl-scratch",
      "name": "etl-scratch",
      "place": "us-central1-b",
      "why": "unattached for 27 days",
      "monthlyUsd": 8,
      "owner": "no owner label"
    },
    {
      "kind": "disk",
      "key": "disk/us-central1-a/pvc-7f3a",
      "name": "pvc-7f3a",
      "place": "us-central1-a",
      "why": "unattached for 88 days; made by Kubernetes, so the cluster owner must remove it",
      "monthlyUsd": 10,
      "owner": "no owner label"
    },
    {
      "kind": "address",
      "key": "address/us-central1/promo-ip",
      "name": "promo-ip",
      "place": "us-central1",
      "why": "reserved and unused, created 606 days ago; DNS name promo.example.com. still points to it",
      "monthlyUsd": 7.3,
      "owner": "wei"
    },
    {
      "kind": "vm",
      "key": "vm/us-central1-a/build-runner",
      "name": "build-runner",
      "place": "us-central1-a",
      "why": "stopped for 69 days; its disks still bill",
      "monthlyUsd": 10,
      "owner": "priya"
    },
    {
      "kind": "vm",
      "key": "vm/us-central1-a/reporting",
      "name": "reporting",
      "place": "us-central1-a",
      "why": "CPU peak 2% over 14 days",
      "monthlyUsd": null,
      "owner": "no owner label"
    }
  ],
... 94 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with two tabs. Prices: key, monthlyUsd (disk type per GB, and one row named address). Ledger: resource, kind, name, status, monthlyUsd, at.
2. Copy the prices for your region from Google's price list. Without them, costs show as not estimated.
3. Create a service account with the permissions under Security. In n8n, add it as a Google Service Account credential, turn on Set up for use in HTTP Request node, and enter the scopes https://www.googleapis.com/auth/compute, https://www.googleapis.com/auth/monitoring.read and https://www.googleapis.com/auth/ndev.clouddns.readonly. Then connect Sheets, Slack and Jira.
4. Set the project ID, sheet ID, DNS zone name, Slack channel and Jira project in Settings.
5. Run it for two weeks and add keep-until labels before approving anything. The label value is a date such as 2027-03-31.

### n8n

The workflow has 43 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| List disks | httpRequest | yes |
| List addresses | httpRequest | yes |
| List instances | httpRequest | yes |
| List DNS records | httpRequest | yes |
| Read CPU peaks | httpRequest | yes |
| Read price list | googleSheets | yes |
| Read ledger | googleSheets | yes |
| Wait for the scan | merge | no |
| Build input | code | no |
| Judge resources | code (logic.js) | no |
| Anything to report? | if | no |
| Post findings | slack | yes |
| One row per finding | splitOut | no |
| Record findings | googleSheets | yes |
| VM to review? | if | no |
| Open rightsizing ticket | jira | yes |
| Anything to remove? | if | no |
| Ask for approval | slack | yes |
| Approved? | if | no |
| Declined rows | code | no |
| Record declined | googleSheets | yes |
| Disks to remove | code | no |
| Recheck disks | httpRequest | yes |
| Still unattached | code | no |
| Snapshot disks | httpRequest | yes |
| Wait for snapshots | wait | no |
| Snapshot names | code | no |
| Read snapshots | httpRequest | yes |
| Verify snapshots | code | no |
| Snapshot ready? | if | no |
| Delete disk | httpRequest | yes |
| Removed disk rows | code | no |
| Record removed disks | googleSheets | yes |
| Announce removal | slack | yes |
| Report kept disk | slack | yes |
| Addresses to remove | code | no |
| Recheck addresses | httpRequest | yes |
| Still reserved | code | no |
| Release address | httpRequest | yes |
| Released rows | code | no |
| Record released addresses | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `CPU_MIN_DAYS`, `CPU_PEAK_PCT`, `DECLINE_DAYS`, `DNS_ZONE`, `GRACE_DAYS`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `MAX_PER_RUN`, `MIN_IDLE_DAYS`, `PROJECT_ID`, `SHEET_ID`, `SLACK_CHANNEL`, `STOPPED_DAYS`.

```bash
python3 automations/devops-sre/idle-cloud-resource-finder/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin idle-cloud-resource-finder -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/idle-cloud-resource-finder` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekly schedule | Scheduler | Schedule by Zapier |
| Take inventory | HTTP, Google Sheets | Webhooks by Zapier, Google Sheets |
| Judge resources | HTTP to serve.py | Webhooks to serve.py |
| Report new findings | Slack, Jira | Slack, Jira |
| Ask for approval | Slack | Slack |
| Check again | HTTP and Filter | Webhooks and Filter |
| Snapshot and verify | HTTP | Webhooks by Zapier |
| Remove and record | HTTP, Google Sheets | Webhooks by Zapier, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A disk is attached again between the report and the approval | It is read again after approval and skipped if it has users or a new detach time |
| The snapshot is slow or fails | The disk is kept and the channel is told. A later run finds the same snapshot name and deletes once it is ready |
| The DNS zone cannot be read | Addresses are reported but none is released |
| Nobody answers the approval message | Nothing is removed. Set a time limit on the Slack node so the run does not wait for ever |
| A delete call fails | The run stops with an error and the resource stays listed for the next run |

**Running it twice.** The ledger holds what was reported, declined and removed, so a second run in the same week reports nothing twice. Snapshot names come from the disk ID and detach date.

**Security and privacy.** The service account needs read access to Compute, Monitoring and one DNS zone, plus permission to create snapshots, delete disks and delete addresses. Give the delete permissions to this account only, and keep the approval channel private.

**Limits.** One project and one DNS zone. It reads one page of each list and removes nothing if there are more. DNS records at other providers and IPs written into firewall allow lists are not seen. The API gives no detach date for an address, so its age is counted from creation. Low CPU does not prove a VM is idle. Snapshots cost money and are never cleaned up here. Delete calls start an operation that is not polled; a resource that survives is offered again.

## Measure it

- Monthly cost removed
- Days from first report to removal
- Share of findings declined
- Disks restored from a snapshot

## Sources

- [Google Cloud: view and apply idle resources recommendations](https://docs.cloud.google.com/compute/docs/viewing-and-applying-idle-resources-recommendations). The 15-day window for disks and addresses, and the built-in alternative.
- [DEV: orphaned disks left behind by deleted VMs](https://dev.to/suhas_mallesh/your-deleted-vms-in-gcp-left-behind-500gb-of-orphaned-disks-theyre-still-on-your-bill-5875). How teams do it today: list, report to Slack, review, snapshot or delete.
- [Compute Engine disks.aggregatedList](https://docs.cloud.google.com/compute/docs/reference/rest/v1/disks/aggregatedList). Users, detach time and unreachable locations.
- [Compute Engine addresses.aggregatedList](https://docs.cloud.google.com/compute/docs/reference/rest/v1/addresses/aggregatedList). Status and address type.
- [Compute Engine disks.createSnapshot](https://docs.cloud.google.com/compute/docs/reference/rest/v1/disks/createSnapshot). Snapshot before delete.
- [Cloud DNS resourceRecordSets.list](https://docs.cloud.google.com/dns/docs/reference/rest/v1/resourceRecordSets/list). Records that may still point to an address.
- [Cloud Monitoring timeSeries.list](https://docs.cloud.google.com/monitoring/api/ref_v3/rest/v3/projects.timeSeries/list). Daily CPU peaks.
