# DevOps and SRE

Alerting, incidents, backups, certificates and cloud cost.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Alert deduplication and routing](alert-dedup-routing/) | Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres. | webhook |
| [Backup restore verification](backup-restore-verification/) | Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy. | schedule |
| [Canary gate that rolls back on evidence](canary-rollback-gate/) | After each canary step, compares the new version with the running one route by route, answers promote, hold or rollback, aborts a bad Argo Rollout and asks a person when the data cannot decide. | webhook |
| [Cloud cost anomaly with the cause](cloud-cost-anomaly/) | Reads the Google Cloud billing export every morning, finds projects and services that cost more or much less than usual, and tells the owner which SKU caused it and who changed something that day. | schedule |
| [Cron heartbeat monitor that notices silent failures](cron-heartbeat-monitor/) | Jobs report start, success and failure; a sweep compares that with each job's cron schedule and finds runs that are missed, stuck, failed or finished far too fast. | webhook |
| [Disk-full forecast with one ticket per volume](disk-full-forecast/) | Works out every hour how long each volume has before it runs out of space or inodes, pages only for the urgent ones, keeps one Jira ticket per volume and says when monitoring itself is blind. | schedule |
| [Idle cloud resource finder with snapshot-first cleanup](idle-cloud-resource-finder/) | Scans a Google Cloud project each week for unattached disks, unused static IPs and idle VMs, waits out a grace period, asks before removing anything, and snapshots every disk before deleting it. | schedule |
| [Incident channel bootstrap for PagerDuty and Slack](incident-channel-bootstrap/) | Opens one Slack channel for each serious PagerDuty incident, invites the people who are on call, posts the facts they need, and sends related incidents to the channel that is already open. | webhook |
| [Kubernetes crash loop triage with approved rollback](kubernetes-crashloop-triage/) | Takes a crash loop alert, gathers pod state, the crashed run's log, events and rollout history, names a likely cause, tells the owning team, and offers a rollback when a fresh release is to blame. | webhook |
| [Error-spike watch with checked explanations](log-error-spike/) | Counts errors per service every 5 minutes against its own recent level and yesterday, groups and masks sample lines, has Claude explain the spike with quotes that are verified, and alerts once. | schedule |
| [Terraform drift report with secrets removed](terraform-drift-report/) | Takes each workspace's plan from CI, removes sensitive values, sorts real drift from noise and unapplied code, keeps one GitHub issue per workspace and offers a revert only when applying is safe. | webhook |
| [TLS certificate expiry with the reason](tls-certificate-expiry/) | Checks every morning which certificates your servers really serve, compares them with the public issuance logs, and tells the owner what to do before one expires. | schedule |
| [Uptime flap filter for Uptime Kuma](uptime-flap-filter/) | Takes every up and down message from Uptime Kuma, waits, checks from outside, and alerts people only for outages that last, flapping services and repeated short failures. | webhook |
