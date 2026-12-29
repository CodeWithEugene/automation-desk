# Customer support

Triage, service levels, refunds and feedback loops for support teams.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Reply drafts that quote the help centre](grounded-reply-draft/) | Drafts an answer to each customer message using only published help centre articles, checks the quote behind every sentence, and leaves the draft as a private note for the agent. | webhook |
| [Support ticket triage with checked evidence](ticket-triage/) | Reads each new Zendesk ticket, picks the team and priority, proves every reason with a quote from the ticket, and asks a person whenever the proof is missing. | webhook |
