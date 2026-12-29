# Sales and CRM

Lead handling, pipeline hygiene and handoffs, so follow-up does not depend on memory.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Closed-lost deal reactivation](closed-lost-reactivation/) | Finds the lost deals whose reason for the loss no longer holds, and gives the rep an email draft that says what has changed. | schedule |
| [Closed-won to onboarding handoff](closed-won-handoff/) | Checks that a won deal has everything onboarding needs, finds promises in the sales notes, lets the rep confirm them, and then sets up the project, tasks and channel. | webhook |
| [Sales commission calculator](commission-calculator/) | Fixes the commission of each won deal, releases it as the customer pays, takes it back when an invoice is credited, and emails statements after finance agrees. | schedule |
| [CRM duplicate review and merge](crm-duplicate-merge-review/) | Finds likely duplicate HubSpot contacts, puts each pair in a review list with the evidence, and merges only the pairs that a person approved and that have not changed since. | schedule |
| [CRM field hygiene](crm-field-hygiene/) | Cleans the contact and company fields that changed today, asks people about the doubtful ones, and notices when another tool undoes its work. | schedule |
| [Inbound lead routing with follow-up](inbound-lead-routing/) | Sends each website lead to the person who already owns the account or to the least loaded rep who is at work, sets a deadline in working hours, and asks a manager to move the lead when nobody has called. | webhook |
| [Lead scoring with company enrichment](lead-scoring-enrichment/) | Scores every open HubSpot lead on fit and on recent interest, buys company data only when it is needed, and hands a lead to sales once both scores are high. | schedule |
| [Quote discount approval](quote-discount-approval/) | Works out the real discount and margin of a HubSpot quote, asks the right one or two people in Slack, and releases the quote only if its prices did not change in the meantime. | webhook |
| [Customer renewal radar](renewal-radar/) | Watches the last day on which each customer can still leave, scores the risk from usage, tickets and unpaid invoices, and starts the renewal work on time. | schedule |
| [Stale deal reminders](stale-deal-nudger/) | Finds open Pipedrive deals without real customer contact, reminds the rep, then the manager, and closes a deal as lost only when the manager agrees. | schedule |
