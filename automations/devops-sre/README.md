# DevOps and SRE

Alerting, incidents, backups, certificates and cloud cost.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Alert deduplication and routing](alert-dedup-routing/) | Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres. | webhook |
| [Backup restore verification](backup-restore-verification/) | Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy. | schedule |
| [Cloud cost anomaly with the cause](cloud-cost-anomaly/) | Reads the Google Cloud billing export every morning, finds projects and services that cost more or much less than usual, and tells the owner which SKU caused it and who changed something that day. | schedule |
| [Disk-full forecast with one ticket per volume](disk-full-forecast/) | Works out every hour how long each volume has before it runs out of space or inodes, pages only for the urgent ones, keeps one Jira ticket per volume and says when monitoring itself is blind. | schedule |
| [Incident channel bootstrap for PagerDuty and Slack](incident-channel-bootstrap/) | Opens one Slack channel for each serious PagerDuty incident, invites the people who are on call, posts the facts they need, and sends related incidents to the channel that is already open. | webhook |
| [TLS certificate expiry with the reason](tls-certificate-expiry/) | Checks every morning which certificates your servers really serve, compares them with the public issuance logs, and tells the owner what to do before one expires. | schedule |
| [Uptime flap filter for Uptime Kuma](uptime-flap-filter/) | Takes every up and down message from Uptime Kuma, waits, checks from outside, and alerts people only for outages that last, flapping services and repeated short failures. | webhook |
