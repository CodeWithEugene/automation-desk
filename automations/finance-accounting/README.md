# Finance and accounting

Invoices, reconciliation, collections and close, with controls that stop money going to the wrong place.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Rolling 13-week cash forecast from Xero](cash-flow-forecast-13-week/) | Rebuilds the cash forecast every Monday from bank balances, open invoices, bills and planned items, compares it with last week's, and proposes which payments could wait when cash runs short. | schedule |
| [Duplicate supplier bill detector for Xero](duplicate-invoice-detector/) | Compares open and recently paid bills with a year of history before each payment run, warns inside Xero, asks before it voids a copy, and prepares the letter when money has already left twice. | schedule |
| [Expense report check against policy, receipts and earlier claims](expense-policy-check/) | Checks every line of an expense report when it is submitted, returns simple mistakes to the employee, sends doubts to finance, and gives the manager one clear question. | webhook |
| [Failed payment recovery for Stripe subscriptions](failed-payment-recovery/) | Finds out why a subscription payment failed, writes to the customer only when that helps, follows the invoice until it is settled, and lets a person decide before a subscription ends. | webhook |
| [Exchange rates into QuickBooks for every calendar day](fx-rate-sync/) | Writes the central bank rate your policy names into QuickBooks for every day since the last run, fills weekends and holidays, and asks the controller before a doubtful rate is used. | schedule |
| [Three-way match of supplier invoices](invoice-three-way-match/) | Compares every draft supplier invoice in ERPNext with its purchase order and goods receipt each hour, posts the ones that agree, and sends each mismatch to the person who can fix it. | schedule |
| [Month-end close tracker that checks the ledger](month-end-close-tracker/) | Works out each morning which close tasks can be done now, checks finished tasks against Xero, forecasts the closing day, and follows the period until it is really locked. | schedule |
| [M-PESA paybill payments matched to invoices](mpesa-payment-reconciliation/) | Checks each paybill payment against M-PESA's own transaction list, matches it to open QuickBooks invoices even when the account number is mistyped, books the sure ones and asks an accountant about the rest. | webhook |
| [Overdue invoice reminders that check the ledger first](overdue-invoice-dunning/) | Reads overdue Xero invoices every weekday, sends each customer one message for everything they owe, and hands disputes, unallocated credit, key accounts and final notices to people. | schedule |
| [SaaS spend audit](saas-spend-audit/) | Compares card payments, contracts, sign-ins and staff accounts once a month, and reports unused seats, overlapping tools, cancelled tools that still charge, unknown tools and notice dates. | schedule |
| [Stripe payout reconciliation to QuickBooks](stripe-payout-reconciliation/) | Opens every Stripe payout into its payments, refunds, disputes and fees, proves that they add up, finds the payout on the bank statement, checks the sales ledger and books one journal per payout. | schedule |
| [Verification of supplier bank changes](vendor-bank-change-verification/) | Stops payments to a supplier the moment a new bank account is saved in ERPNext, gathers the evidence, and releases the money only after a call to a number already on file and a second person's approval. | webhook |
