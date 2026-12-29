# Data engineering and analytics

Imports, freshness, quality and syncs that keep numbers trustworthy.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [CSV import validator with row quarantine](csv-import-validator/) | Checks an uploaded CSV against a column contract before it touches the database, loads the good rows, holds back the bad ones with line numbers, and asks the data owner when the file looks wrong as a whole. | webhook |
| [Match customer records across systems](customer-record-matching/) | Links each new source record to one customer, sends doubtful pairs to a data steward and never merges two people on a shared phone or surname alone. | schedule |
| [Incremental API extract with a safe checkpoint](incremental-api-extract/) | Copies only changed Zendesk tickets and users into Postgres, and moves the saved cursor only after the rows are confirmed in the table. | schedule |
| [Database schema drift detector with consumer impact](schema-drift-detector/) | Compares the live database schema with an accepted baseline every hour, grades each change by who reads the column, accepts harmless ones, and opens an issue for the rest. | schedule |
