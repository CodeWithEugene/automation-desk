# Customer support

Triage, service levels, refunds and feedback loops for support teams.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Churn risk from support tickets](churn-risk-from-support/) | Scores every account weekly from its ticket history, quotes the words that show intent to leave, alerts the owner and tells the lead when nobody acts. | schedule |
| [Reply drafts that quote the help centre](grounded-reply-draft/) | Drafts an answer to each customer message using only published help centre articles, checks the quote behind every sentence, and leaves the draft as a private note for the agent. | webhook |
| [Knowledge gap finder](knowledge-gap-finder/) | Groups last week's solved Zendesk tickets into questions, compares what agents answered with what the help centre says, and proposes the few articles worth writing, correcting or renaming. | schedule |
| [Cluster new tickets into known issues](known-issue-clustering/) | Every 15 minutes, matches fresh tickets to open problem tickets, spots new groups of the same complaint, and links them after a lead approves. | schedule |
| [Low CSAT recovery with a proven cause, an owner and a deadline](low-csat-recovery/) | Turns a bad survey rating into a personal follow-up with the reason in the customer's own words, then checks that somebody really made contact. | webhook |
| [Two-way ticket translation with checks](multilingual-ticket-translation/) | Translates customer messages into a private note and agent replies back to the customer, and holds anything that fails its checks. | webhook |
| [Refund eligibility check with the evidence and the exact amount](refund-eligibility/) | Compares a refund request with the order, delivery, policy, refund history and open disputes, then gives a person one question with the amount already worked out by Shopify. | webhook |
| [Early warning for support deadlines that will be missed](sla-breach-early-warning/) | Forecasts every agent's queue each 10 minutes, warns the right person about tickets that will miss their Zendesk SLA, and offers the lead a move to somebody with room. | schedule |
| [Stale ticket closer](stale-ticket-closer/) | Works through Freshdesk tickets that wait for the customer, reminds with the exact thing you asked for, reopens the ones where you owe the answer, and resolves the rest after two unanswered reminders. | schedule |
| [Support ticket to engineering bug](support-to-engineering-bug/) | Turns a flagged Zendesk ticket into one well-described Jira bug, or links it to the bug that already exists, and sends it back to the agent when the facts are missing or the fix has shipped. | webhook |
| [Support ticket triage with checked evidence](ticket-triage/) | Reads each new Zendesk ticket, picks the team and priority, proves every reason with a quote from the ticket, and asks a person whenever the proof is missing. | webhook |
| [VIP ticket escalation with reply deadlines](vip-escalation/) | Grades tickets from key accounts, pages when it must, and keeps checking for a real reply, going to the lead and then the director. | webhook |
| [WhatsApp order status answers with a safe handover](whatsapp-order-status/) | Answers "where is my order" on WhatsApp from Shopify, only to the phone on the order, and hands late parcels and everything else to a person with a ticket. | webhook |
