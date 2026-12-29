# Finance and accounting

Invoices, reconciliation, collections and close, with controls that stop money going to the wrong place.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Exchange rates into QuickBooks for every calendar day](fx-rate-sync/) | Writes the central bank rate your policy names into QuickBooks for every day since the last run, fills weekends and holidays, and asks the controller before a doubtful rate is used. | schedule |
| [Three-way match of supplier invoices](invoice-three-way-match/) | Compares every draft supplier invoice in ERPNext with its purchase order and goods receipt each hour, posts the ones that agree, and sends each mismatch to the person who can fix it. | schedule |
| [M-PESA paybill payments matched to invoices](mpesa-payment-reconciliation/) | Checks each paybill payment against M-PESA's own transaction list, matches it to open QuickBooks invoices even when the account number is mistyped, books the sure ones and asks an accountant about the rest. | webhook |
| [Verification of supplier bank changes](vendor-bank-change-verification/) | Stops payments to a supplier the moment a new bank account is saved in ERPNext, gathers the evidence, and releases the money only after a call to a number already on file and a second person's approval. | webhook |
