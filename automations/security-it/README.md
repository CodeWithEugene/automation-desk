# Security and IT

Phishing, secrets, access and vulnerabilities, with people approving anything destructive.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [CVE to asset matching](cve-asset-matcher/) | Checks every morning which newly changed CVEs affect the software you run, sets a deadline from exploitation and exposure, and gives each owner one ticket per product. | schedule |
| [DMARC report analyzer and policy rollout](dmarc-report-analyzer/) | Reads each DMARC aggregate report, names broken senders and likely spoofing, and proposes the next DMARC policy stage only after a clean period. | webhook |
| [Triage a reported phishing email across every mailbox](phishing-report-triage/) | Takes one user report, finds every copy and click across the company, weighs the evidence, and removes the mail only after an analyst approves. | webhook |
