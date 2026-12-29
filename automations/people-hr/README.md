# People and HR

Hiring, onboarding, leave and payroll checks that keep decisions with people.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Certificate expiry reminders that protect the roster](certification-expiry-reminder/) | Reminds people at 90, 60, 30, 14 and 7 days, has new uploads verified and, with approval, marks shifts that nobody is certified to work. | schedule |
| [Panel interview scheduling with a calendar re-check](interview-scheduling/) | Picks interviewers by skill and load, finds times that work in every time zone, asks the recruiter, checks the calendars again and only then sends the invitation. | webhook |
| [Leave request checks and approval](leave-request-approval/) | Checks a leave request for balance, notice, team cover and blackout dates, sends it to the right approver, checks again before booking, and never declines on its own. | webhook |
| [New hire onboarding tasks with approvals and chasing](new-hire-onboarding/) | Every working morning, plans each new hire's tasks against working days, opens them in order, asks before granting access, chases late work and unwinds it when an offer is withdrawn. | schedule |
| [Payroll variance check before approval](payroll-variance-check/) | Compares the next payroll draft with the last run and with approved changes, blocks leavers, unexplained hires and swapped bank accounts, and asks a second reviewer about the rest. | schedule |
| [Probation review reminders with decision deadlines](probation-review-reminder/) | Works out each new starter's probation end and the last safe day to decide, chases the manager on a rising scale, and tells HR when a date is about to be missed or has passed. | schedule |
| [Pulse survey digest that protects small groups](pulse-survey-digest/) | Turns pulse survey answers into department and team results without exposing small groups, checks the comment themes against the real comments, and releases nothing until HR approves. | schedule |
| [Resume evidence sheet for a human reviewer](resume-screening-assist/) | Marks where each resume speaks to the published criteria, checks every quote, and leaves the decision to a person, with no score, ranking or rejection. | webhook |
| [Shift swap matching with rest and overtime rules](shift-swap-matching/) | When someone asks to give up a shift, finds colleagues who can legally and fairly take it, asks them in order, gets the manager's approval and moves the shift only if the roster has not changed. | webhook |
| [Weekly timesheet anomaly check before payroll](timesheet-anomaly-check/) | Checks last week's time entries for overlaps, very long days, missing breaks, unapproved overtime and gaps, asks the employee to fix them and lets payroll decide what to release. | schedule |
