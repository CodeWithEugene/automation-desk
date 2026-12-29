# automation-desk

<!-- count -->53 automations that each solve one specific problem. Every one comes as a full n8n workflow, a Python program and a Rust program that make the same decisions.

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
<summary><b>Water, GIS and climate</b> (11). Rasters, sensors, satellites and field surveys turned into figures and alerts people can act on.</summary>

| Automation | What it does |
| --- | --- |
| [Address list cleanup and geocoding](automations/water-gis-climate/address-geocode-cleanup/) | Finds coordinates for every address in a sheet each night, checks each match against the number, street, town and postcode, and queues the doubtful ones for a person instead of storing a wrong point. |
| [Crop stress alerts from each field's own NDVI history](automations/water-gis-climate/crop-ndvi-stress-alert/) | Compares every field's satellite greenness with the same field and crop at the same age in earlier seasons, sends a scout when two clear images in a row are low, and follows up until somebody has looked. |
| [Drought monitor with the standardised precipitation index](automations/water-gis-climate/drought-spi-monitor/) | Each month, works out the 3, 6 and 12-month SPI for every area from two rainfall records, checks it against monitoring wells, and moves drought stages with a person's approval. |
| [Field survey quality checks](automations/water-gis-climate/field-survey-qa/) | Checks every new KoboToolbox interview each evening for duplicates, wrong places, impossible answers and copied forms, puts the bad ones on hold, asks the enumerators, and proposes the clean ones for approval. |
| [Weather go or no-go for field crews](automations/water-gis-climate/field-weather-go-no-go/) | Checks every planned outdoor job against its own weather limits in two forecasts, tells crews to go, wait or hold, and asks a dispatcher before it moves a job to a better slot. |
| [Flood gauge early warning](automations/water-gis-climate/flood-gauge-early-warning/) | Every 15 minutes, reads river gauges and official forecasts, turns stage, rate of rise and expected crest into one flood level per site, and tells the right people when that level changes. |
| [Mean groundwater recharge from climate and soil layers](automations/water-gis-climate/groundwater-recharge-mean/) | Produces the area-weighted mean annual recharge for a set of zones each month, checks it against a second rainfall source and the last published figure, and asks a hydrologist before a doubtful number goes out. |
| [Daily irrigation plan from a soil water balance](automations/water-gis-climate/irrigation-scheduler/) | Works out each morning how dry every block is, checks yesterday's water against the meter, shares limited pump hours and permit volume between the blocks that need it, and starts the valves. |
| [Quality check of delivered rasters](automations/water-gis-climate/raster-delivery-qa/) | Compares the gdalinfo report of every delivered raster with the order, then accepts the delivery, asks the GIS lead, or returns it with a numbered list of faults and fixes. |
| [New Sentinel-2 scenes that are clear over your own area](automations/water-gis-climate/satellite-scene-watcher/) | Checks every new Sentinel-2 pass for cloud over the area itself, starts processing for clear ones, asks an analyst about doubtful ones, and warns when an area has gone too long without a usable image. |
| [Wildfire alerts for sites from NASA satellites](automations/water-gis-climate/wildfire-hotspot-alert/) | Every 30 minutes, reads fire detections from four satellite feeds, works out how far each fire is from your sites and whether the wind drives it there, and pages, emails or posts only when the threat changes. |

</details>

<details>
<summary><b>Finance and accounting</b> (12). Invoices, reconciliation, collections and close, with controls that stop money going to the wrong place.</summary>

| Automation | What it does |
| --- | --- |
| [Rolling 13-week cash forecast from Xero](automations/finance-accounting/cash-flow-forecast-13-week/) | Rebuilds the cash forecast every Monday from bank balances, open invoices, bills and planned items, compares it with last week's, and proposes which payments could wait when cash runs short. |
| [Duplicate supplier bill detector for Xero](automations/finance-accounting/duplicate-invoice-detector/) | Compares open and recently paid bills with a year of history before each payment run, warns inside Xero, asks before it voids a copy, and prepares the letter when money has already left twice. |
| [Expense report check against policy, receipts and earlier claims](automations/finance-accounting/expense-policy-check/) | Checks every line of an expense report when it is submitted, returns simple mistakes to the employee, sends doubts to finance, and gives the manager one clear question. |
| [Failed payment recovery for Stripe subscriptions](automations/finance-accounting/failed-payment-recovery/) | Finds out why a subscription payment failed, writes to the customer only when that helps, follows the invoice until it is settled, and lets a person decide before a subscription ends. |
| [Exchange rates into QuickBooks for every calendar day](automations/finance-accounting/fx-rate-sync/) | Writes the central bank rate your policy names into QuickBooks for every day since the last run, fills weekends and holidays, and asks the controller before a doubtful rate is used. |
| [Three-way match of supplier invoices](automations/finance-accounting/invoice-three-way-match/) | Compares every draft supplier invoice in ERPNext with its purchase order and goods receipt each hour, posts the ones that agree, and sends each mismatch to the person who can fix it. |
| [Month-end close tracker that checks the ledger](automations/finance-accounting/month-end-close-tracker/) | Works out each morning which close tasks can be done now, checks finished tasks against Xero, forecasts the closing day, and follows the period until it is really locked. |
| [M-PESA paybill payments matched to invoices](automations/finance-accounting/mpesa-payment-reconciliation/) | Checks each paybill payment against M-PESA's own transaction list, matches it to open QuickBooks invoices even when the account number is mistyped, books the sure ones and asks an accountant about the rest. |
| [Overdue invoice reminders that check the ledger first](automations/finance-accounting/overdue-invoice-dunning/) | Reads overdue Xero invoices every weekday, sends each customer one message for everything they owe, and hands disputes, unallocated credit, key accounts and final notices to people. |
| [SaaS spend audit](automations/finance-accounting/saas-spend-audit/) | Compares card payments, contracts, sign-ins and staff accounts once a month, and reports unused seats, overlapping tools, cancelled tools that still charge, unknown tools and notice dates. |
| [Stripe payout reconciliation to QuickBooks](automations/finance-accounting/stripe-payout-reconciliation/) | Opens every Stripe payout into its payments, refunds, disputes and fees, proves that they add up, finds the payout on the bank statement, checks the sales ledger and books one journal per payout. |
| [Verification of supplier bank changes](automations/finance-accounting/vendor-bank-change-verification/) | Stops payments to a supplier the moment a new bank account is saved in ERPNext, gathers the evidence, and releases the money only after a call to a number already on file and a second person's approval. |

</details>

<details>
<summary><b>Sales and CRM</b> (10). Lead handling, pipeline hygiene and handoffs, so follow-up does not depend on memory.</summary>

| Automation | What it does |
| --- | --- |
| [Closed-lost deal reactivation](automations/sales-crm/closed-lost-reactivation/) | Finds the lost deals whose reason for the loss no longer holds, and gives the rep an email draft that says what has changed. |
| [Closed-won to onboarding handoff](automations/sales-crm/closed-won-handoff/) | Checks that a won deal has everything onboarding needs, finds promises in the sales notes, lets the rep confirm them, and then sets up the project, tasks and channel. |
| [Sales commission calculator](automations/sales-crm/commission-calculator/) | Fixes the commission of each won deal, releases it as the customer pays, takes it back when an invoice is credited, and emails statements after finance agrees. |
| [CRM duplicate review and merge](automations/sales-crm/crm-duplicate-merge-review/) | Finds likely duplicate HubSpot contacts, puts each pair in a review list with the evidence, and merges only the pairs that a person approved and that have not changed since. |
| [CRM field hygiene](automations/sales-crm/crm-field-hygiene/) | Cleans the contact and company fields that changed today, asks people about the doubtful ones, and notices when another tool undoes its work. |
| [Inbound lead routing with follow-up](automations/sales-crm/inbound-lead-routing/) | Sends each website lead to the person who already owns the account or to the least loaded rep who is at work, sets a deadline in working hours, and asks a manager to move the lead when nobody has called. |
| [Lead scoring with company enrichment](automations/sales-crm/lead-scoring-enrichment/) | Scores every open HubSpot lead on fit and on recent interest, buys company data only when it is needed, and hands a lead to sales once both scores are high. |
| [Quote discount approval](automations/sales-crm/quote-discount-approval/) | Works out the real discount and margin of a HubSpot quote, asks the right one or two people in Slack, and releases the quote only if its prices did not change in the meantime. |
| [Customer renewal radar](automations/sales-crm/renewal-radar/) | Watches the last day on which each customer can still leave, scores the risk from usage, tickets and unpaid invoices, and starts the renewal work on time. |
| [Stale deal reminders](automations/sales-crm/stale-deal-nudger/) | Finds open Pipedrive deals without real customer contact, reminds the rep, then the manager, and closes a deal as lost only when the manager agrees. |

</details>

<details>
<summary><b>Customer support</b> (8). Triage, service levels, refunds and feedback loops for support teams.</summary>

| Automation | What it does |
| --- | --- |
| [Reply drafts that quote the help centre](automations/customer-support/grounded-reply-draft/) | Drafts an answer to each customer message using only published help centre articles, checks the quote behind every sentence, and leaves the draft as a private note for the agent. |
| [Knowledge gap finder](automations/customer-support/knowledge-gap-finder/) | Groups last week's solved Zendesk tickets into questions, compares what agents answered with what the help centre says, and proposes the few articles worth writing, correcting or renaming. |
| [Low CSAT recovery with a proven cause, an owner and a deadline](automations/customer-support/low-csat-recovery/) | Turns a bad survey rating into a personal follow-up with the reason in the customer's own words, then checks that somebody really made contact. |
| [Refund eligibility check with the evidence and the exact amount](automations/customer-support/refund-eligibility/) | Compares a refund request with the order, delivery, policy, refund history and open disputes, then gives a person one question with the amount already worked out by Shopify. |
| [Early warning for support deadlines that will be missed](automations/customer-support/sla-breach-early-warning/) | Forecasts every agent's queue each 10 minutes, warns the right person about tickets that will miss their Zendesk SLA, and offers the lead a move to somebody with room. |
| [Stale ticket closer](automations/customer-support/stale-ticket-closer/) | Works through Freshdesk tickets that wait for the customer, reminds with the exact thing you asked for, reopens the ones where you owe the answer, and resolves the rest after two unanswered reminders. |
| [Support ticket to engineering bug](automations/customer-support/support-to-engineering-bug/) | Turns a flagged Zendesk ticket into one well-described Jira bug, or links it to the bug that already exists, and sends it back to the agent when the facts are missing or the fix has shipped. |
| [Support ticket triage with checked evidence](automations/customer-support/ticket-triage/) | Reads each new Zendesk ticket, picks the team and priority, proves every reason with a quote from the ticket, and asks a person whenever the proof is missing. |

</details>

<details>
<summary><b>DevOps and SRE</b> (7). Alerting, incidents, backups, certificates and cloud cost.</summary>

| Automation | What it does |
| --- | --- |
| [Alert deduplication and routing](automations/devops-sre/alert-dedup-routing/) | Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres. |
| [Backup restore verification](automations/devops-sre/backup-restore-verification/) | Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy. |
| [Cloud cost anomaly with the cause](automations/devops-sre/cloud-cost-anomaly/) | Reads the Google Cloud billing export every morning, finds projects and services that cost more or much less than usual, and tells the owner which SKU caused it and who changed something that day. |
| [Disk-full forecast with one ticket per volume](automations/devops-sre/disk-full-forecast/) | Works out every hour how long each volume has before it runs out of space or inodes, pages only for the urgent ones, keeps one Jira ticket per volume and says when monitoring itself is blind. |
| [Incident channel bootstrap for PagerDuty and Slack](automations/devops-sre/incident-channel-bootstrap/) | Opens one Slack channel for each serious PagerDuty incident, invites the people who are on call, posts the facts they need, and sends related incidents to the channel that is already open. |
| [TLS certificate expiry with the reason](automations/devops-sre/tls-certificate-expiry/) | Checks every morning which certificates your servers really serve, compares them with the public issuance logs, and tells the owner what to do before one expires. |
| [Uptime flap filter for Uptime Kuma](automations/devops-sre/uptime-flap-filter/) | Takes every up and down message from Uptime Kuma, waits, checks from outside, and alerts people only for outages that last, flapping services and repeated short failures. |

</details>

<details>
<summary><b>Software engineering</b> (2). Pull requests, releases, tests and repository upkeep.</summary>

| Automation | What it does |
| --- | --- |
| [Pull request reviewer assignment by ownership and load](automations/software-engineering/pr-reviewer-assignment/) | Picks reviewers for a new pull request from CODEOWNERS, open review load, holidays and risk, explains the choice, and tells a lead when nobody suitable is free. |
| [Preview environment cleanup](automations/software-engineering/preview-environment-cleanup/) | Each morning, finds preview environments whose pull request is finished or idle, warns the author, scales idle ones to zero and deletes finished ones, with their database branches, after a person approves. |

</details>

<details>
<summary><b>Security and IT</b> (3). Phishing, secrets, access and vulnerabilities, with people approving anything destructive.</summary>

| Automation | What it does |
| --- | --- |
| [CVE to asset matching](automations/security-it/cve-asset-matcher/) | Checks every morning which newly changed CVEs affect the software you run, sets a deadline from exploitation and exposure, and gives each owner one ticket per product. |
| [DMARC report analyzer and policy rollout](automations/security-it/dmarc-report-analyzer/) | Reads each DMARC aggregate report, names broken senders and likely spoofing, and proposes the next DMARC policy stage only after a clean period. |
| [Triage a reported phishing email across every mailbox](automations/security-it/phishing-report-triage/) | Takes one user report, finds every copy and click across the company, weighs the evidence, and removes the mail only after an analyst approves. |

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
