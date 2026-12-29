# DevOps and SRE

Alerting, incidents, backups, certificates and cloud cost.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Alert deduplication and routing](alert-dedup-routing/) | Takes every Alertmanager delivery, works out what is new since people were last told, and sends one page, one team message or nothing, with the reason for each decision kept in Postgres. | webhook |
| [Backup restore verification](backup-restore-verification/) | Restores the newest PostgreSQL backup into a throwaway cluster every week, compares it with the source as it was at the backup time, records the evidence and removes the copy. | schedule |
