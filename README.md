# automation-desk

[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
![Python 3.11+](https://img.shields.io/badge/python-3.11%2B-3776AB.svg)
![Rust](https://img.shields.io/badge/rust-stable-B7410E.svg)
![n8n](https://img.shields.io/badge/n8n-tested%20on%202.50-EA4B71.svg)

A library of <!-- count -->105 business and engineering automations, each built to solve one specific problem. Every automation is provided as an n8n workflow, a Python program and a Rust program that make the same decisions on the same test cases.

Use them as they are, adapt them, or call only the decision logic from Make, Zapier or your own code.

**[Quick start](#quick-start)** · **[Catalogue](#catalogue)** · **[Integration guide](docs/integrations.md)** · **[Contributing](CONTRIBUTING.md)**

## Highlights

- **Complete workflows.** Each one covers collecting data, validation, decision rules, approvals, actions, logging and failure handling.
- **Three equivalent versions.** The n8n, Python and Rust versions are compared with each other in every recorded scenario.
- **Safe to try.** Everything runs on recorded data by default. The programs contact real services only with `--live`.
- **People stay in control.** Steps that move money, delete data or remove access wait for a person's decision.
- **Fully documented.** Each folder explains the problem, inputs, outputs, decision rules, failure modes, setup and limits.

## How it works

Every automation has the same three stages, so you can replace the first or last one with your own tools and keep the logic.

| Stage | What happens |
| --- | --- |
| **1. Collect** | A schedule or webhook starts the run, which reads the data it needs from APIs, spreadsheets and databases. |
| **2. Decide** | The data is validated and the rules are applied. This stage has no side effects, so it can be tested and reused on its own. |
| **3. Act** | Systems are updated, people are notified and the result is logged. Sensitive steps wait for approval first. |

## Quick start

Clone the repository:

```bash
git clone https://github.com/CodeWithEugene/automation-desk.git
cd automation-desk
```

### n8n

1. Open the `n8n/workflow.json` file of an automation and copy its contents.
2. Paste them onto an empty n8n canvas and select **Execute workflow**. Nodes that call outside services carry sample data, so no accounts are needed.
3. To use it for real, fill in the **Settings** node, add your credentials and unpin the sample data.

### Python

Requires Python 3.11 or later. There are no packages to install.

```bash
python3 automations/water-gis-climate/groundwater-recharge-mean/python/main.py
```

### Rust

Requires a current stable Rust toolchain.

```bash
cargo run --manifest-path automations/_shared/Cargo.toml --bin groundwater-recharge-mean
```

Both programs replay recorded data and print what they would send.

### Make, Zapier or your own code

Start the local server, which exposes the decision logic of every automation over HTTP:

```bash
python3 automations/_shared/tools/serve.py
```

In a second terminal, send it an input:

```bash
jq '.[0].input' automations/water-gis-climate/groundwater-recharge-mean/cases.json | curl -s http://127.0.0.1:8080/run/groundwater-recharge-mean -d @-
```

The [integration guide](docs/integrations.md) covers live runs, credentials, scheduling and hosting.

## Catalogue

<!-- categories:start -->

| Category | Automations | Covers |
| --- | --- | --- |
| [Water, GIS and climate](automations/water-gis-climate/) | 13 | Rasters, sensors, satellites and field surveys turned into figures and alerts people can act on. |
| [Finance and accounting](automations/finance-accounting/) | 13 | Invoices, reconciliation, collections and close, with controls that stop money going to the wrong place. |
| [Sales and CRM](automations/sales-crm/) | 13 | Lead handling, pipeline hygiene and handoffs, so follow-up does not depend on memory. |
| [Customer support](automations/customer-support/) | 13 | Triage, service levels, refunds and feedback loops for support teams. |
| [DevOps and SRE](automations/devops-sre/) | 13 | Alerting, incidents, backups, certificates and cloud cost. |
| [Software engineering](automations/software-engineering/) | 13 | Pull requests, releases, tests and repository upkeep. |
| [Security and IT](automations/security-it/) | 13 | Phishing, secrets, access and vulnerabilities, with people approving anything destructive. |
| [People and HR](automations/people-hr/) | 10 | Hiring, onboarding, leave and payroll checks that keep decisions with people. |
| [Data engineering and analytics](automations/data-analytics/) | 4 | Imports, freshness, quality and syncs that keep numbers trustworthy. |

<!-- categories:end -->

Expand a category to see its automations. A machine-readable list is available in [`catalog.json`](automations/_shared/catalog.json).

<!-- catalogue:start -->

<details>
<summary><b>Water, GIS and climate</b> (13)</summary>

| Automation | What it does |
| --- | --- |
| [Address list cleanup and geocoding](automations/water-gis-climate/address-geocode-cleanup/) | Finds coordinates for every address in a sheet each night, checks each match against the number, street, town and postcode, and queues the doubtful ones for a person instead of storing a wrong point. |
| [Air quality alerts per site, with persistence and a model cross-check](automations/water-gis-climate/air-quality-alert/) | Every hour it computes a PM2.5 NowCast for each school, clinic or work site from a nearby monitor or the CAMS model, warns when it matters for that site, stands down only after calm persists, and asks before texting families or crews. |
| [Crop stress alerts from each field's own NDVI history](automations/water-gis-climate/crop-ndvi-stress-alert/) | Compares every field's satellite greenness with the same field and crop at the same age in earlier seasons, sends a scout when two clear images in a row are low, and follows up until somebody has looked. |
| [Drought monitor with the standardised precipitation index](automations/water-gis-climate/drought-spi-monitor/) | Each month, works out the 3, 6 and 12-month SPI for every area from two rainfall records, checks it against monitoring wells, and moves drought stages with a person's approval. |
| [Field survey quality checks](automations/water-gis-climate/field-survey-qa/) | Checks every new KoboToolbox interview each evening for duplicates, wrong places, impossible answers and copied forms, puts the bad ones on hold, asks the enumerators, and proposes the clean ones for approval. |
| [Weather go or no-go for field crews](automations/water-gis-climate/field-weather-go-no-go/) | Checks every planned outdoor job against its own weather limits in two forecasts, tells crews to go, wait or hold, and asks a dispatcher before it moves a job to a better slot. |
| [Flood gauge early warning](automations/water-gis-climate/flood-gauge-early-warning/) | Every 15 minutes, reads river gauges and official forecasts, turns stage, rate of rise and expected crest into one flood level per site, and tells the right people when that level changes. |
| [Mean groundwater recharge from climate and soil layers](automations/water-gis-climate/groundwater-recharge-mean/) | Produces the area-weighted mean annual recharge for a set of zones each month, checks it against a second rainfall source and the last published figure, and asks a hydrologist before a doubtful number goes out. |
| [Daily irrigation plan from a soil water balance](automations/water-gis-climate/irrigation-scheduler/) | Works out each morning how dry every block is, checks yesterday's water against the meter, shares limited pump hours and permit volume between the blocks that need it, and starts the valves. |
| [Quality check of delivered rasters](automations/water-gis-climate/raster-delivery-qa/) | Compares the gdalinfo report of every delivered raster with the order, then accepts the delivery, asks the GIS lead, or returns it with a numbered list of faults and fixes. |
| [New Sentinel-2 scenes that are clear over your own area](automations/water-gis-climate/satellite-scene-watcher/) | Checks every new Sentinel-2 pass for cloud over the area itself, starts processing for clear ones, asks an analyst about doubtful ones, and warns when an area has gone too long without a usable image. |
| [Water quality exceedance response from lab results](automations/water-gis-climate/water-quality-exceedance/) | When a lab report arrives, it checks every result against your limits, pages on-call for microbial or acute failures, opens incidents with resample deadlines, asks the lab about results it cannot trust, and sends a public notice or closes an incident only after a person agrees. |
| [Wildfire alerts for sites from NASA satellites](automations/water-gis-climate/wildfire-hotspot-alert/) | Every 30 minutes, reads fire detections from four satellite feeds, works out how far each fire is from your sites and whether the wind drives it there, and pages, emails or posts only when the threat changes. |

</details>

<details>
<summary><b>Finance and accounting</b> (13)</summary>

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
| [Sales tax threshold monitor for US states](automations/finance-accounting/sales-tax-threshold-monitor/) | Each month it totals sales by state from Shopify and other channels, applies each state's own threshold and measuring period, and tells finance which states are near, crossed or charging tax without a registration. |
| [Stripe payout reconciliation to QuickBooks](automations/finance-accounting/stripe-payout-reconciliation/) | Opens every Stripe payout into its payments, refunds, disputes and fees, proves that they add up, finds the payout on the bank statement, checks the sales ledger and books one journal per payout. |
| [Verification of supplier bank changes](automations/finance-accounting/vendor-bank-change-verification/) | Stops payments to a supplier the moment a new bank account is saved in ERPNext, gathers the evidence, and releases the money only after a call to a number already on file and a second person's approval. |

</details>

<details>
<summary><b>Sales and CRM</b> (13)</summary>

| Automation | What it does |
| --- | --- |
| [Call notes to CRM, applying only what the notes say](automations/sales-crm/call-notes-to-crm/) | When a call ends it writes a note and follow-up task to HubSpot, updates the deal only where a quote from the notes supports the value, and asks the representative before changing money, skipping stages or closing. |
| [Closed-lost deal reactivation](automations/sales-crm/closed-lost-reactivation/) | Finds the lost deals whose reason for the loss no longer holds, and gives the rep an email draft that says what has changed. |
| [Closed-won to onboarding handoff](automations/sales-crm/closed-won-handoff/) | Checks that a won deal has everything onboarding needs, finds promises in the sales notes, lets the rep confirm them, and then sets up the project, tasks and channel. |
| [Sales commission calculator](automations/sales-crm/commission-calculator/) | Fixes the commission of each won deal, releases it as the customer pays, takes it back when an invoice is credited, and emails statements after finance agrees. |
| [CRM duplicate review and merge](automations/sales-crm/crm-duplicate-merge-review/) | Finds likely duplicate HubSpot contacts, puts each pair in a review list with the evidence, and merges only the pairs that a person approved and that have not changed since. |
| [CRM field hygiene](automations/sales-crm/crm-field-hygiene/) | Cleans the contact and company fields that changed today, asks people about the doubtful ones, and notices when another tool undoes its work. |
| [Inbound lead routing with follow-up](automations/sales-crm/inbound-lead-routing/) | Sends each website lead to the person who already owns the account or to the least loaded rep who is at work, sets a deadline in working hours, and asks a manager to move the lead when nobody has called. |
| [Lead scoring with company enrichment](automations/sales-crm/lead-scoring-enrichment/) | Scores every open HubSpot lead on fit and on recent interest, buys company data only when it is needed, and hands a lead to sales once both scores are high. |
| [Pre-meeting brief with every suggestion traced to a source](automations/sales-crm/meeting-prep-brief/) | Before each external meeting it gathers the CRM record, open deals and tickets, notes and recent email, flags risks, and sends the organiser a brief in which every suggestion cites the fact behind it. |
| [Product qualified lead alerts with follow-up](automations/sales-crm/product-qualified-lead-alert/) | Scores each customer domain on real product use each weekday, gives the right person a task with the reasons, stays quiet about accounts already raised, and escalates follow-ups nobody did. |
| [Quote discount approval](automations/sales-crm/quote-discount-approval/) | Works out the real discount and margin of a HubSpot quote, asks the right one or two people in Slack, and releases the quote only if its prices did not change in the meantime. |
| [Customer renewal radar](automations/sales-crm/renewal-radar/) | Watches the last day on which each customer can still leave, scores the risk from usage, tickets and unpaid invoices, and starts the renewal work on time. |
| [Stale deal reminders](automations/sales-crm/stale-deal-nudger/) | Finds open Pipedrive deals without real customer contact, reminds the rep, then the manager, and closes a deal as lost only when the manager agrees. |

</details>

<details>
<summary><b>Customer support</b> (13)</summary>

| Automation | What it does |
| --- | --- |
| [Churn risk from support tickets](automations/customer-support/churn-risk-from-support/) | Scores every account weekly from its ticket history, quotes the words that show intent to leave, alerts the owner and tells the lead when nobody acts. |
| [Reply drafts that quote the help centre](automations/customer-support/grounded-reply-draft/) | Drafts an answer to each customer message using only published help centre articles, checks the quote behind every sentence, and leaves the draft as a private note for the agent. |
| [Knowledge gap finder](automations/customer-support/knowledge-gap-finder/) | Groups last week's solved Zendesk tickets into questions, compares what agents answered with what the help centre says, and proposes the few articles worth writing, correcting or renaming. |
| [Cluster new tickets into known issues](automations/customer-support/known-issue-clustering/) | Every 15 minutes, matches fresh tickets to open problem tickets, spots new groups of the same complaint, and links them after a lead approves. |
| [Low CSAT recovery with a proven cause, an owner and a deadline](automations/customer-support/low-csat-recovery/) | Turns a bad survey rating into a personal follow-up with the reason in the customer's own words, then checks that somebody really made contact. |
| [Two-way ticket translation with checks](automations/customer-support/multilingual-ticket-translation/) | Translates customer messages into a private note and agent replies back to the customer, and holds anything that fails its checks. |
| [Refund eligibility check with the evidence and the exact amount](automations/customer-support/refund-eligibility/) | Compares a refund request with the order, delivery, policy, refund history and open disputes, then gives a person one question with the amount already worked out by Shopify. |
| [Early warning for support deadlines that will be missed](automations/customer-support/sla-breach-early-warning/) | Forecasts every agent's queue each 10 minutes, warns the right person about tickets that will miss their Zendesk SLA, and offers the lead a move to somebody with room. |
| [Stale ticket closer](automations/customer-support/stale-ticket-closer/) | Works through Freshdesk tickets that wait for the customer, reminds with the exact thing you asked for, reopens the ones where you owe the answer, and resolves the rest after two unanswered reminders. |
| [Support ticket to engineering bug](automations/customer-support/support-to-engineering-bug/) | Turns a flagged Zendesk ticket into one well-described Jira bug, or links it to the bug that already exists, and sends it back to the agent when the facts are missing or the fix has shipped. |
| [Support ticket triage with checked evidence](automations/customer-support/ticket-triage/) | Reads each new Zendesk ticket, picks the team and priority, proves every reason with a quote from the ticket, and asks a person whenever the proof is missing. |
| [VIP ticket escalation with reply deadlines](automations/customer-support/vip-escalation/) | Grades tickets from key accounts, pages when it must, and keeps checking for a real reply, going to the lead and then the director. |
| [WhatsApp order status answers with a safe handover](automations/customer-support/whatsapp-order-status/) | Answers "where is my order" on WhatsApp from Shopify, only to the phone on the order, and hands late parcels and everything else to a person with a ticket. |

</details>

<details>
<summary><b>DevOps and SRE</b> (13)</summary>

| Automation | What it does |
| --- | --- |
| [Alert deduplication and routing](automations/devops-sre/alert-dedup-routing/) | Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres. |
| [Backup restore verification](automations/devops-sre/backup-restore-verification/) | Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy. |
| [Canary gate that rolls back on evidence](automations/devops-sre/canary-rollback-gate/) | After each canary step, compares the new version with the running one route by route, answers promote, hold or rollback, aborts a bad Argo Rollout and asks a person when the data cannot decide. |
| [Cloud cost anomaly with the cause](automations/devops-sre/cloud-cost-anomaly/) | Reads the Google Cloud billing export every morning, finds projects and services that cost more or much less than usual, and tells the owner which SKU caused it and who changed something that day. |
| [Cron heartbeat monitor that notices silent failures](automations/devops-sre/cron-heartbeat-monitor/) | Jobs report start, success and failure; a sweep compares that with each job's cron schedule and finds runs that are missed, stuck, failed or finished far too fast. |
| [Disk-full forecast with one ticket per volume](automations/devops-sre/disk-full-forecast/) | Works out every hour how long each volume has before it runs out of space or inodes, pages only for the urgent ones, keeps one Jira ticket per volume and says when monitoring itself is blind. |
| [Idle cloud resource finder with snapshot-first cleanup](automations/devops-sre/idle-cloud-resource-finder/) | Scans a Google Cloud project each week for unattached disks, unused static IPs and idle VMs, waits out a grace period, asks before removing anything, and snapshots every disk before deleting it. |
| [Incident channel bootstrap for PagerDuty and Slack](automations/devops-sre/incident-channel-bootstrap/) | Opens one Slack channel for each serious PagerDuty incident, invites the people who are on call, posts the facts they need, and sends related incidents to the channel that is already open. |
| [Kubernetes crash loop triage with approved rollback](automations/devops-sre/kubernetes-crashloop-triage/) | Takes a crash loop alert, gathers pod state, the crashed run's log, events and rollout history, names a likely cause, tells the owning team, and offers a rollback when a fresh release is to blame. |
| [Error-spike watch with checked explanations](automations/devops-sre/log-error-spike/) | Counts errors per service every 5 minutes against its own recent level and yesterday, groups and masks sample lines, has Claude explain the spike with quotes that are verified, and alerts once. |
| [Terraform drift report with secrets removed](automations/devops-sre/terraform-drift-report/) | Takes each workspace's plan from CI, removes sensitive values, sorts real drift from noise and unapplied code, keeps one GitHub issue per workspace and offers a revert only when applying is safe. |
| [TLS certificate expiry with the reason](automations/devops-sre/tls-certificate-expiry/) | Checks every morning which certificates your servers really serve, compares them with the public issuance logs, and tells the owner what to do before one expires. |
| [Uptime flap filter for Uptime Kuma](automations/devops-sre/uptime-flap-filter/) | Takes every up and down message from Uptime Kuma, waits, checks from outside, and alerts people only for outages that last, flapping services and repeated short failures. |

</details>

<details>
<summary><b>Software engineering</b> (13)</summary>

| Automation | What it does |
| --- | --- |
| [CI failure classifier](automations/software-engineering/ci-failure-classifier/) | Reads each failed GitLab pipeline, says whether every job failed because of the code, the runner, memory or a dependency, retries only what a retry can fix, and tells the right people. |
| [CODEOWNERS gap check](automations/software-engineering/codeowners-gap-check/) | Each week, measures which files have no code owner, which CODEOWNERS lines GitHub silently skips and which teams are too small, then proposes one new owner as a pull request. |
| [Database migration safety check](automations/software-engineering/db-migration-safety-check/) | Reads the SQL migrations in a pull request, flags statements that lock or destroy, grades them by the real size of each table and holds the merge until a database reviewer approves. |
| [Risk gate for dependency update pull requests](automations/software-engineering/dependency-update-risk-gate/) | Grades each update from Renovate or Dependabot using version change, release age, publisher, install scripts, known vulnerabilities and checks, then approves the safe ones, asks about the doubtful and blocks the dangerous. |
| [Documentation drift check for pull requests](automations/software-engineering/docs-drift-detector/) | Finds documentation lines that still mention a setting, option, route or file a pull request removes, has Claude judge each one with a quoted proof, and sets a commit status. |
| [Flaky test quarantine with a way back](automations/software-engineering/flaky-test-quarantine/) | Finds tests that both pass and fail on the same commit, keeps real breakage out, quarantines the flaky ones after a yes, releases them when stable and chases the ones left to rot. |
| [New issue triage with duplicate and security checks](automations/software-engineering/issue-triage-labeler/) | Classifies each new GitHub issue, checks the answer against the repository's labels and search results, keeps possible vulnerabilities private and asks for missing details. |
| [Pull request reviewer assignment by ownership and load](automations/software-engineering/pr-reviewer-assignment/) | Picks reviewers for a new pull request from CODEOWNERS, open review load, holidays and risk, explains the choice, and tells a lead when nobody suitable is free. |
| [Preview environment cleanup](automations/software-engineering/preview-environment-cleanup/) | Each morning, finds preview environments whose pull request is finished or idle, warns the author, scales idle ones to zero and deletes finished ones, with their database branches, after a person approves. |
| [Release notes from merged pull requests, checked and approved](automations/software-engineering/release-notes-builder/) | When a version tag is pushed, collects the pull requests in that range, has Claude write user-facing sentences, checks them, saves a draft release and publishes it after a yes. |
| [Next semantic version and release pull request](automations/software-engineering/semantic-version-bump/) | On every push to main, works out the next version from the commits since the last tag, questions it when public files disappeared, and keeps one release pull request up to date. |
| [Stale feature flag cleanup](automations/software-engineering/stale-feature-flag-cleanup/) | Each week, sorts temporary LaunchDarkly flags into those to remove from code, those safe to archive and those to look into, opens issues and archives only after approval. |
| [Stale pull request reminders that find who has the next move](automations/software-engineering/stale-pr-nudger/) | Each weekday, works out whether a quiet pull request waits on the reviewer, the author or a merge, reminds only that person, escalates when reminders fail, and closes abandoned work only after a lead agrees. |

</details>

<details>
<summary><b>Security and IT</b> (13)</summary>

| Automation | What it does |
| --- | --- |
| [CVE to asset matching](automations/security-it/cve-asset-matcher/) | Checks every morning which newly changed CVEs affect the software you run, sets a deadline from exploitation and exposure, and gives each owner one ticket per product. |
| [DMARC report analyzer and policy rollout](automations/security-it/dmarc-report-analyzer/) | Reads each DMARC aggregate report, names broken senders and likely spoofing, and proposes the next DMARC policy stage only after a clean period. |
| [Disable accounts that have stopped signing in, with warning and approval](automations/security-it/dormant-account-disable/) | Finds idle Entra ID users each week, warns them and their manager, disables after a grace period once approved, and refuses to act when the data looks wrong. |
| [Offboard a leaver and prove the accounts are closed](automations/security-it/employee-offboarding/) | Takes a leaver from HR, lists what they hold, gets the plan approved, acts at the leaving time, then re-reads every system to confirm the access is gone. |
| [Check impossible travel sign-ins and end sessions when warranted](automations/security-it/impossible-travel-login/) | Compares each Okta session start with the person's last trusted place, asks the owner about doubtful ones and ends sessions for the worst, with a circuit breaker for mass false alarms. |
| [Joiner account provisioning](automations/security-it/joiner-account-provisioning/) | Turns the HR joiner list into staged Okta accounts with role groups, asks approval for privileged roles, and activates each account on its start day. |
| [Respond to a leaked secret before someone else uses it](automations/security-it/leaked-secret-response/) | Takes a GitHub secret scanning alert, grades it by validity and exposure, revokes or assigns rotation, then checks at the deadline that the credential is really dead. |
| [Lost or stolen device response](automations/security-it/lost-device-response/) | Turns a lost device report into an exposure rating, approved lock and sign-out, a privacy review when the disk was not encrypted, and data removal only if the device stays missing. |
| [Triage a reported phishing email across every mailbox](automations/security-it/phishing-report-triage/) | Takes one user report, finds every copy and click across the company, weighs the evidence, and removes the mail only after an analyst approves. |
| [Public Cloud Storage bucket detector](automations/security-it/public-bucket-detector/) | Every six hours finds Cloud Storage buckets that outsiders can reach, rates them by what is at risk, asks before blocking the critical ones, and tracks the rest until closed. |
| [Run the quarterly access review as a tracked campaign](automations/security-it/quarterly-access-review/) | Opens a review each quarter from live Okta data, asks each application owner about each account, removes what they reject, confirms it is gone and sends the evidence. |
| [SIEM alert enrichment and triage](automations/security-it/siem-alert-enrichment/) | Adds asset, identity, history and reputation context to each SIEM alert, scores it, and routes it to a page, a ticket, a review queue or a logged close. |
| [Vendor security risk review](automations/security-it/vendor-risk-review/) | Each week tiers vendors by what they can touch, finds missing or stale evidence, checks public signals, and routes each due vendor to a request, a chase, a risk decision or a clean record. |

</details>

<details>
<summary><b>People and HR</b> (10)</summary>

| Automation | What it does |
| --- | --- |
| [Certificate expiry reminders that protect the roster](automations/people-hr/certification-expiry-reminder/) | Reminds people at 90, 60, 30, 14 and 7 days, has new uploads verified and, with approval, marks shifts that nobody is certified to work. |
| [Panel interview scheduling with a calendar re-check](automations/people-hr/interview-scheduling/) | Picks interviewers by skill and load, finds times that work in every time zone, asks the recruiter, checks the calendars again and only then sends the invitation. |
| [Leave request checks and approval](automations/people-hr/leave-request-approval/) | Checks a leave request for balance, notice, team cover and blackout dates, sends it to the right approver, checks again before booking, and never declines on its own. |
| [New hire onboarding tasks with approvals and chasing](automations/people-hr/new-hire-onboarding/) | Every working morning, plans each new hire's tasks against working days, opens them in order, asks before granting access, chases late work and unwinds it when an offer is withdrawn. |
| [Payroll variance check before approval](automations/people-hr/payroll-variance-check/) | Compares the next payroll draft with the last run and with approved changes, blocks leavers, unexplained hires and swapped bank accounts, and asks a second reviewer about the rest. |
| [Probation review reminders with decision deadlines](automations/people-hr/probation-review-reminder/) | Works out each new starter's probation end and the last safe day to decide, chases the manager on a rising scale, and tells HR when a date is about to be missed or has passed. |
| [Pulse survey digest that protects small groups](automations/people-hr/pulse-survey-digest/) | Turns pulse survey answers into department and team results without exposing small groups, checks the comment themes against the real comments, and releases nothing until HR approves. |
| [Resume evidence sheet for a human reviewer](automations/people-hr/resume-screening-assist/) | Marks where each resume speaks to the published criteria, checks every quote, and leaves the decision to a person, with no score, ranking or rejection. |
| [Shift swap matching with rest and overtime rules](automations/people-hr/shift-swap-matching/) | When someone asks to give up a shift, finds colleagues who can legally and fairly take it, asks them in order, gets the manager's approval and moves the shift only if the roster has not changed. |
| [Weekly timesheet anomaly check before payroll](automations/people-hr/timesheet-anomaly-check/) | Checks last week's time entries for overlaps, very long days, missing breaks, unapproved overtime and gaps, asks the employee to fix them and lets payroll decide what to release. |

</details>

<details>
<summary><b>Data engineering and analytics</b> (4)</summary>

| Automation | What it does |
| --- | --- |
| [CSV import validator with row quarantine](automations/data-analytics/csv-import-validator/) | Checks an uploaded CSV against a column contract before it touches the database, loads the good rows, holds back the bad ones with line numbers, and asks the data owner when the file looks wrong as a whole. |
| [Match customer records across systems](automations/data-analytics/customer-record-matching/) | Links each new source record to one customer, sends doubtful pairs to a data steward and never merges two people on a shared phone or surname alone. |
| [Incremental API extract with a safe checkpoint](automations/data-analytics/incremental-api-extract/) | Copies only changed Zendesk tickets and users into Postgres, and moves the saved cursor only after the rows are confirmed in the table. |
| [Database schema drift detector with consumer impact](automations/data-analytics/schema-drift-detector/) | Compares the live database schema with an accepted baseline every hour, grades each change by who reads the column, accepts harmless ones, and opens an issue for the rest. |

</details>

<!-- catalogue:end -->

## What each automation contains

```text
automations/<category>/<automation>/
├── README.md            Problem, inputs, outputs, rules, setup, failure modes and limits
├── flow.svg             Overview: inputs, steps, outputs and bottlenecks removed
├── spec.yaml            Source of the README and the overview
├── cases.json           Test inputs with the expected decisions
├── fixtures.json        Recorded service responses for running without accounts
├── n8n/
│   ├── workflow.json    The workflow to import
│   ├── workflow.yaml    Source of the workflow
│   ├── logic.js         Decision logic, with no dependencies
│   ├── scenarios.json   Alternative responses used in tests
│   └── graph.svg        Every node and branch
├── python/main.py
└── rust/main.rs
```

For a complete example, see [Mean groundwater recharge](automations/water-gis-climate/groundwater-recharge-mean/), with its [overview](automations/water-gis-climate/groundwater-recharge-mean/flow.svg) and [n8n graph](automations/water-gis-climate/groundwater-recharge-mean/n8n/graph.svg).

## Testing

Compare all three versions of every automation (requires Python with PyYAML, Node.js and Rust):

```bash
python3 automations/_shared/tools/test.py
```

Run every workflow on a real n8n instance (requires Docker):

```bash
python3 automations/_shared/tools/n8n_real.py run
```

Add one or more automation names to either command to test only those.

## Before production use

These are reference implementations. The tests use recorded or sample responses, and the automations have not been run against live accounts.

- Start with test accounts, and check the endpoints against each vendor's current documentation.
- Treat thresholds as starting points. Each README explains where they come from and what is not covered.
- Give every credential the smallest scope that works.
- Keep the approval steps. One automation acts on access without asking first: [impossible-travel-login](automations/security-it/impossible-travel-login/) ends a user's sessions at once, because waiting could leave a stolen session open.

## Contributing

Corrections, improvements and new automations are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) describes the structure, the rules and the tests a change must pass.

## License

Licensed under the [Apache License 2.0](LICENSE). n8n is a separate product with [its own license](https://docs.n8n.io/sustainable-use-license/) and is not included in this repository.
