# Security and IT

Phishing, secrets, access and vulnerabilities, with people approving anything destructive.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [CVE to asset matching](cve-asset-matcher/) | Checks every morning which newly changed CVEs affect the software you run, sets a deadline from exploitation and exposure, and gives each owner one ticket per product. | schedule |
| [DMARC report analyzer and policy rollout](dmarc-report-analyzer/) | Reads each DMARC aggregate report, names broken senders and likely spoofing, and proposes the next DMARC policy stage only after a clean period. | webhook |
| [Disable accounts that have stopped signing in, with warning and approval](dormant-account-disable/) | Finds idle Entra ID users each week, warns them and their manager, disables after a grace period once approved, and refuses to act when the data looks wrong. | schedule |
| [Offboard a leaver and prove the accounts are closed](employee-offboarding/) | Takes a leaver from HR, lists what they hold, gets the plan approved, acts at the leaving time, then re-reads every system to confirm the access is gone. | webhook |
| [Check impossible travel sign-ins and end sessions when warranted](impossible-travel-login/) | Compares each Okta session start with the person's last trusted place, asks the owner about doubtful ones and ends sessions for the worst, with a circuit breaker for mass false alarms. | schedule |
| [Joiner account provisioning](joiner-account-provisioning/) | Turns the HR joiner list into staged Okta accounts with role groups, asks approval for privileged roles, and activates each account on its start day. | schedule |
| [Respond to a leaked secret before someone else uses it](leaked-secret-response/) | Takes a GitHub secret scanning alert, grades it by validity and exposure, revokes or assigns rotation, then checks at the deadline that the credential is really dead. | webhook |
| [Lost or stolen device response](lost-device-response/) | Turns a lost device report into an exposure rating, approved lock and sign-out, a privacy review when the disk was not encrypted, and data removal only if the device stays missing. | webhook |
| [Triage a reported phishing email across every mailbox](phishing-report-triage/) | Takes one user report, finds every copy and click across the company, weighs the evidence, and removes the mail only after an analyst approves. | webhook |
| [Public Cloud Storage bucket detector](public-bucket-detector/) | Every six hours finds Cloud Storage buckets that outsiders can reach, rates them by what is at risk, asks before blocking the critical ones, and tracks the rest until closed. | schedule |
| [Run the quarterly access review as a tracked campaign](quarterly-access-review/) | Opens a review each quarter from live Okta data, asks each application owner about each account, removes what they reject, confirms it is gone and sends the evidence. | schedule |
| [SIEM alert enrichment and triage](siem-alert-enrichment/) | Adds asset, identity, history and reputation context to each SIEM alert, scores it, and routes it to a page, a ticket, a review queue or a logged close. | webhook |
| [Vendor security risk review](vendor-risk-review/) | Each week tiers vendors by what they can touch, finds missing or stale evidence, checks public signals, and routes each due vendor to a request, a chase, a risk decision or a clean record. | schedule |
