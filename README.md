# automation-desk

<!-- count -->14 automations that each solve one specific problem. Every one comes as a full n8n workflow, a Python program and a Rust program that make the same decisions.

![Flow of one automation: inputs, steps, outputs and the bottlenecks it removes](automations/water-gis-climate/groundwater-recharge-mean/flow.svg)

## What is in each folder

| File | What it is |
| --- | --- |
| `README.md` | The problem, inputs, outputs, decision rules, failure modes, setup, limits and sources |
| `flow.svg` | One picture: inputs, steps, outputs, bottlenecks before and after |
| `n8n/graph.svg` | Every node and branch of the n8n workflow |
| `n8n/workflow.json` | Import this into n8n |
| `python/main.py`, `rust/main.rs` | The same automation as code |
| `cases.json` | Inputs with the decisions they must lead to |
| `fixtures.json` | Recorded API responses, so everything runs without accounts |

## Try one

**In n8n.** Copy the contents of a `workflow.json`, paste it onto an empty canvas and choose *Execute workflow*. The nodes that call outside services carry sample data, so it runs before you connect anything. When you are ready, fill in the Settings node, add your credentials and unpin the data.

**In Python** (3.11 or later, standard library only):

```bash
python3 automations/water-gis-climate/groundwater-recharge-mean/python/main.py
```

**In Rust:**

```bash
cargo run --manifest-path automations/_shared/Cargo.toml --bin groundwater-recharge-mean
```

Both programs replay the recorded data and list what they would send. They contact real services only with `--live`.

**From Make, Zapier or your own code.** Run `python3 automations/_shared/tools/serve.py` and post JSON to `/run/<automation>`. The [integration guide](docs/integrations.md) shows how.

## The automations

<!-- catalogue:start -->

<details>
<summary><b>Water, GIS and climate</b> (4). Rasters, sensors, satellites and field surveys turned into figures and alerts people can act on.</summary>

| Automation | What it does |
| --- | --- |
| [Drought monitor with the standardised precipitation index](automations/water-gis-climate/drought-spi-monitor/) | Each month, works out the 3, 6 and 12-month SPI for every area from two rainfall records, checks it against monitoring wells, and moves drought stages with a person's approval. |
| [Flood gauge early warning](automations/water-gis-climate/flood-gauge-early-warning/) | Every 15 minutes, reads river gauges and official forecasts, turns stage, rate of rise and expected crest into one flood level per site, and tells the right people when that level changes. |
| [Mean groundwater recharge from climate and soil layers](automations/water-gis-climate/groundwater-recharge-mean/) | Produces the area-weighted mean annual recharge for a set of zones each month, checks it against a second rainfall source and the last published figure, and asks a hydrologist before a doubtful number goes out. |
| [Quality check of delivered rasters](automations/water-gis-climate/raster-delivery-qa/) | Compares the gdalinfo report of every delivered raster with the order, then accepts the delivery, asks the GIS lead, or returns it with a numbered list of faults and fixes. |

</details>

<details>
<summary><b>Finance and accounting</b> (4). Invoices, reconciliation, collections and close, with controls that stop money going to the wrong place.</summary>

| Automation | What it does |
| --- | --- |
| [Exchange rates into QuickBooks for every calendar day](automations/finance-accounting/fx-rate-sync/) | Writes the central bank rate your policy names into QuickBooks for every day since the last run, fills weekends and holidays, and asks the controller before a doubtful rate is used. |
| [Three-way match of supplier invoices](automations/finance-accounting/invoice-three-way-match/) | Compares every draft supplier invoice in ERPNext with its purchase order and goods receipt each hour, posts the ones that agree, and sends each mismatch to the person who can fix it. |
| [M-PESA paybill payments matched to invoices](automations/finance-accounting/mpesa-payment-reconciliation/) | Checks each paybill payment against M-PESA's own transaction list, matches it to open QuickBooks invoices even when the account number is mistyped, books the sure ones and asks an accountant about the rest. |
| [Verification of supplier bank changes](automations/finance-accounting/vendor-bank-change-verification/) | Stops payments to a supplier the moment a new bank account is saved in ERPNext, gathers the evidence, and releases the money only after a call to a number already on file and a second person's approval. |

</details>

<details>
<summary><b>Sales and CRM</b> (1). Lead handling, pipeline hygiene and handoffs, so follow-up does not depend on memory.</summary>

| Automation | What it does |
| --- | --- |
| [Inbound lead routing with follow-up](automations/sales-crm/inbound-lead-routing/) | Sends each website lead to the person who already owns the account or to the least loaded rep who is at work, sets a deadline in working hours, and asks a manager to move the lead when nobody has called. |

</details>

<details>
<summary><b>Customer support</b> (2). Triage, service levels, refunds and feedback loops for support teams.</summary>

| Automation | What it does |
| --- | --- |
| [Reply drafts that quote the help centre](automations/customer-support/grounded-reply-draft/) | Drafts an answer to each customer message using only published help centre articles, checks the quote behind every sentence, and leaves the draft as a private note for the agent. |
| [Support ticket triage with checked evidence](automations/customer-support/ticket-triage/) | Reads each new Zendesk ticket, picks the team and priority, proves every reason with a quote from the ticket, and asks a person whenever the proof is missing. |

</details>

<details>
<summary><b>DevOps and SRE</b> (2). Alerting, incidents, backups, certificates and cloud cost.</summary>

| Automation | What it does |
| --- | --- |
| [Alert deduplication and routing](automations/devops-sre/alert-dedup-routing/) | Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres. |
| [Backup restore verification](automations/devops-sre/backup-restore-verification/) | Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy. |

</details>

<details>
<summary><b>Security and IT</b> (1). Phishing, secrets, access and vulnerabilities, with people approving anything destructive.</summary>

| Automation | What it does |
| --- | --- |
| [CVE to asset matching](automations/security-it/cve-asset-matcher/) | Checks every morning which newly changed CVEs affect the software you run, sets a deadline from exploitation and exposure, and gives each owner one ticket per product. |

</details>

<!-- catalogue:end -->

A machine-readable list is in [`catalog.json`](automations/_shared/catalog.json).

## What is tested, and what is not

The tests run on your own machine:

```bash
python3 automations/_shared/tools/test.py
```

```bash
python3 automations/_shared/tools/n8n_real.py run
```

- The first replays each automation in all three versions, in every scenario, and compares the input they build, their decisions, and the requests, rows, messages and prompts they would send. It also checks every n8n parameter against n8n's published node definitions.
- The second needs Docker. It executes every workflow on a real n8n and compares the decisions.
- Calls to outside services are replaced by recorded or sample responses in these tests. Nobody has run all of them against live accounts. Try each one with test accounts first, and check the endpoints against the vendor's current documentation.
- Thresholds are starting points. The README of each automation says where they come from and what the automation does not cover.
- Anything that moves money, deletes data, or affects a person's job, health or access waits for a person's approval. Keep it that way.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Licensed under [Apache-2.0](LICENSE). n8n itself has [its own licence](https://docs.n8n.io/sustainable-use-license/) and is not included.
