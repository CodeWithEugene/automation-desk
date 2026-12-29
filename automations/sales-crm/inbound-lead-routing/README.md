# Inbound lead routing with follow-up

Sends each website lead to the person who already owns the account or to the least loaded rep who is at work, sets a deadline in working hours, and asks a manager to move the lead when nobody has called.

![Flow of Inbound lead routing with follow-up: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** hubspot, lead-routing, round-robin, speed-to-lead, slack

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/inbound-lead-routing/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin inbound-lead-routing` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

People who fill in a form expect a quick answer, but simple rotation gives the lead to somebody on holiday, to a second rep at an account that a colleague already owns, or to two people when the visitor submits twice. HubSpot users have asked for availability-aware rotation for years and many still edit the workflow by hand before each holiday. Once a lead is assigned, nothing checks that anyone made contact.

**Who it helps:** Sales operations, Sales managers, Founders who share leads among a few reps.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone edits the rotation before every holiday | Reps on the shared away calendar are skipped or covered by a colleague |
| A second rep contacts an account that has an owner | The contact owner is checked first, then the owner of the company with the same email domain |
| Leads go out in turn even when one rep is swamped | The lead goes to the rep with the fewest leads for their share, up to a limit |
| Nobody notices an untouched lead | The task is read when it falls due and a manager can move it to the next rep |

## How it works

**Trigger.** The website form posts each submission. The form gets its answer at once and the routing runs afterwards.

1. **Form submitted** (trigger). Cleans the fields and rejects bots, broken addresses and your own staff.
2. **Look everything up** (fetch). Reads the contact, the company with the same domain, active HubSpot owners, the rep list, recent assignments and the away calendar.
3. **Choose the rep** (logic). Same person again, existing owner, then the least loaded suitable rep. Works out a deadline in office hours.
4. **Save the contact** (action). Creates the contact or changes only its owner.
5. **Hand to the rep** (action). Logs the assignment, creates a task with the deadline and mentions the rep in Slack with the reason.
6. **Check that it happened** (decision). Waits until the deadline and reads the task.
7. **Ask the manager** (human). Offers to move an overdue lead to the next rep. The manager can leave it, and either answer is logged.
8. **Handle the rest** (action). Leads without a free rep go to the manager. A repeated submission becomes a note for the same rep.
9. **Keep the log** (store). The Assignments tab is the memory for fair shares and repeats.

### Decision rules

- The same email within 24 hours goes to the same rep as a note, without a new task.
- An existing contact owner wins, then the owner of the company with the same email domain. Free mail domains never match a company.
- If that owner is away, a colleague does the task and the owner keeps the record. If the owner has left HubSpot, the lead goes to the pool.
- An owner who is active in HubSpot but missing on the Reps tab is never replaced. A manager decides.
- The pool is every rep who is active, not away, below maxLeads, and matches the segment and country. Enterprise starts at 200 employees. Unknown size counts as small business.
- The lowest (leads in the last 14 days + 1) divided by weight gets the lead. On a tie, the rep whose last lead is oldest.
- Demo and pricing requests are due in 15 working minutes, others in 60. Minutes count only from 08:00 to 17:00, Monday to Friday.
- When a lead that came from the pool is moved, the contact moves too. When it belongs to an account owner, only the task moves.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `lead` | {email, domain, freeMail, firstName, lastName, company, country, employees, interest, message} | Website form | yes | country is a two-letter code. interest is for example demo, pricing or support |
| `contact` | {id, ownerId, stage} or null | HubSpot | no | Exact email match |
| `company` | {id, ownerId, employees, stage} or null | HubSpot | no | Same email domain. Ignored for free mail such as gmail.com |
| `reps` | array of {ownerId, name, slackId, segment, countries, weight, maxLeads, active, away} | Reps tab, HubSpot owners, Google Calendar | yes |  |
| `activeOwnerIds` | array | HubSpot owners | yes | Tells an owner who has left from one who is missing on the tab |
| `assignments` | array of {email, contactId, ownerId, assignedAt} | Assignments tab | yes | What earlier runs decided |
| `settings` | object | Settings | yes | Response minutes, office hours, segment size, load window |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `route` | assign, manager or repeat | Routing |  |
| `ownerId` | text or null | HubSpot contact | Owner of the record |
| `workerId` | text or null | HubSpot task | Who makes contact. Differs from the owner when a colleague covers |
| `backupId and backupName` | text or null | Manager question |  |
| `keepOwner` | true or false | Routing | Account owners keep the contact when the task moves |
| `dueAt` | ISO time | HubSpot task and wait step |  |
| `reason` | text | Slack and Assignments tab |  |
| `message, lateMessage and backupMessage` | text | Slack | Form text is escaped |

### Example

New enterprise lead on Friday at 16:50 goes to the rep with the lowest weighted load, due Monday 08:05.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-06T13:50:00.000Z",
  "lead": {
    "email": "grace@umoja.example",
    "domain": "umoja.example",
    "freeMail": false,
    "firstName": "Grace",
    "lastName": "Achieng",
    "company": "Umoja & Sons",
    "country": "KE",
    "employees": null,
    "interest": "demo",
    "message": "We need this for 12 shops.\nCan we see it <today>?"
  },
  "contact": null,
  "company": {
    "id": "8801",
    "ownerId": null,
    "employees": 250,
    "stage": "lead"
  },
  "reps": [
    {
      "ownerId": "101",
      "name": "Amina Otieno",
      "slackId": "U0AMINA",
      "segment": "enterprise",
      "countries": [
        "KE",
        "UG"
      ],
      "weight": 1,
      "maxLeads": 20,
      "active": true,
      "away": false
    },
    {
      "ownerId": "102",
      "name": "Brian Mwangi",
      "slackId": "U0BRIAN",
      "segment": "all",
      "countries": [
        "*"
      ],
      "weight": 2,
      "maxLeads": 20,
      "active": true,
      "away": false
    },
    {
      "ownerId": "103",
      "name": "Carol Njeri",
      "slackId": "U0CAROL",
      "segment": "enterprise",
      "countries": [
        "KE"
      ],
      "weight": 1,
      "maxLeads": 20,
      "active": true,
      "away": true
    },
    {
      "ownerId": "104",
      "name": "David Kimani",
      "slackId": "U0DAVID",
      "segment": "smb",
      "countries": [
        "KE"
      ],
... 105 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "route": "assign",
  "segment": "enterprise",
  "reason": "Brian Mwangi is the least loaded enterprise rep for KE (4 of 20 leads in 14 days)",
  "ownerId": "102",
  "workerId": "102",
  "backupId": "101",
  "keepOwner": false,
  "contactId": null,
  "companyId": "8801",
  "dueAt": "2026-03-09T05:05:00.000Z",
  "priority": "HIGH",
  "taskSubject": "Contact Grace Achieng (Umoja & Sons) about demo",
  "message": "<@U0BRIAN> new demo request: Grace Achieng at Umoja &amp; Sons (grace@umoja.example, KE, 250 employees)\n> We need this for 12 shops. Can we see it &lt;today&gt;?\nWhy you: Brian Mwangi is the least loaded enterprise rep for KE (4 of 20 leads in 14 days)\nPlease make contact before 2026-03-09 05:05 UTC",
  "lateMessage": "Brian Mwangi has not finished the first contact that was due 2026-03-09 05:05 UTC: Grace Achieng at Umoja &amp; Sons (grace@umoja.example, KE, 250 employees)\n> We need this for 12 shops. Can we see it &lt;today&gt;?",
  "backupMessage": "<@U0AMINA> please take over this demo request from Brian Mwangi: Grace Achieng at Umoja &amp; Sons (grace@umoja.example, KE, 250 employees)\n> We need this for 12 shops. Can we see it &lt;today&gt;?",
  "backupName": "Amina Otieno"
}
```

</details>

## Set it up

1. Create a Google Sheet with three tabs. Reps: ownerId, name, slackId, segment, countries, weight, maxLeads. Assignments: loggedAt, outcome, email, contactId, ownerId, dueAt, reason. Rejected: loggedAt, email, reason.
2. On Reps, segment is enterprise, smb or all. countries is a list such as KE, UG or * for any. List everybody who owns accounts, and give weight 0 to those who take no new leads.
3. Create a shared Google calendar for absences. Each rep adds their own events with the address they use in HubSpot.
4. Set office hours, utcOffsetMinutes (180 is Nairobi), channels and domains in Settings.
5. Point the form at the webhook with the fields email, firstname, lastname, company, country, employees, interest, message, and a hidden field fax that people cannot see.
6. Connect HubSpot (private app token), Google Sheets, Google Calendar and Slack.
7. Give the HubSpot token the scopes crm.objects.contacts.read, crm.objects.contacts.write, crm.objects.companies.read and crm.objects.owners.read. HubSpot's documentation does not clearly say what tasks and notes need, so create one of each in a test run and add the scope that an error names.

### n8n

The workflow has 40 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Form submitted | webhook | yes |
| Settings | set | no |
| Clean the lead | code | no |
| Usable lead? | if | no |
| Log rejected | googleSheets | yes |
| Find contact | httpRequest | yes |
| Find company | httpRequest | yes |
| List owners | httpRequest | yes |
| Read reps | googleSheets | yes |
| Read assignments | googleSheets | yes |
| Read away calendar | httpRequest | yes |
| Wait for all lookups | merge | no |
| Build input | code | no |
| Choose the rep | code (logic.js) | no |
| Route | switch | no |
| How to save | switch | no |
| Create contact | httpRequest | yes |
| Update contact owner | httpRequest | yes |
| Contact saved | code | no |
| Has a rep? | if | no |
| Log assignment | googleSheets | yes |
| Create task | httpRequest | yes |
| Tell the rep | slack | yes |
| Wait until due | wait | no |
| Read task | httpRequest | yes |
| Task done? | switch | no |
| Ask manager to move it | slack | yes |
| Tell manager nobody is free | slack | yes |
| Move it? | if | no |
| Log left in place | googleSheets | yes |
| Move task | httpRequest | yes |
| Tell the backup | slack | yes |
| Log move | googleSheets | yes |
| New lead? | if | no |
| Move contact | httpRequest | yes |
| Alert manager | slack | yes |
| Log without rep | googleSheets | yes |
| Add note to contact | httpRequest | yes |
| Tell the same rep | slack | yes |
| Log repeat | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `AWAY_CALENDAR_ID`, `CLOSE_HOUR`, `ENTERPRISE_EMPLOYEES`, `FREE_DOMAINS`, `HOT_INTERESTS`, `HOT_MINUTES`, `LEADS_CHANNEL`, `MANAGER_CHANNEL`, `NORMAL_MINUTES`, `OPEN_HOUR`, `OWN_DOMAINS`, `REPEAT_HOURS`, `SHEET_ID`, `UTC_OFFSET_MINUTES`, `WINDOW_DAYS`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/sales-crm/inbound-lead-routing/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin inbound-lead-routing -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/inbound-lead-routing` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Form submitted | Webhooks | Webhooks by Zapier |
| Look everything up | HubSpot CRM, Google Sheets, Google Calendar | HubSpot, Google Sheets, Google Calendar |
| Choose the rep | HTTP to serve.py | Webhooks to serve.py |
| Save the contact | HubSpot CRM | HubSpot |
| Hand to the rep | HubSpot CRM, Slack | HubSpot, Slack |
| Check that it happened | Sleep and HubSpot CRM | Delay and HubSpot |
| Ask the manager | Slack | Slack |
| Handle the rest | HubSpot CRM, Slack | HubSpot, Slack |
| Keep the log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| HubSpot search does not show a contact created seconds ago | The Assignments tab catches most repeats. If two submissions arrive at the same moment, HubSpot refuses the second contact with the same email and that run fails visibly |
| Two leads arrive at once | Both may see the same load and go to the same rep. The next lead evens it out. Limit the workflow to one execution at a time if this matters |
| A rep forgets to mark the calendar | The task falls due and the manager is asked to move it |
| The rep made contact but left the task open | The manager is asked and can leave it. Agree that finishing the task is the signal |
| HubSpot has more than 100 owners | The run stops with a clear error, because a missing owner would look like one who left |
| A lookup is down | n8n tries it three times, then the run fails before anything is written. Set an n8n error workflow so that the lead is not lost |

**Running it twice.** The assignment is logged before the task and the Slack message. A resubmitted form within 24 hours becomes a note, not a second assignment. If the run fails between the contact and the log, a retry updates the same contact.

**Security and privacy.** The form address is public, so add rate limiting or a CAPTCHA on the website. Form text is escaped before it goes to Slack, so a visitor cannot mention the whole channel. The log holds email addresses: limit who can open the sheet and delete old rows. The HubSpot token needs contacts, companies and owners scopes only.

**Limits.** Office hours use one fixed offset from UTC for the whole team, so change it when daylight saving starts, and public holidays are not known. A lead is matched to an account by email domain only. The Python and Rust versions wait in the running process and only tell the manager about an overdue lead. One-click moving works in n8n. The HubSpot v3 paths used here become unsupported in September 2027, so move to the date-based versions before then.

## Measure it

- Minutes from form to finished task
- Share of tasks finished before the deadline
- Leads per rep compared with their weight
- Leads without a free rep per week

## Sources

- [HubSpot community: lead routing based on user availability](https://community.hubspot.com/t/lead-routing-based-on-user-availability/145514). Teams describe editing workflows by hand before each absence.
- [RevenueHero: HubSpot round robin guide](https://www.revenuehero.io/blog/hubspot-round-robin-assignment-guide). A vendor's account of the usual setup and its gaps: absent reps, existing owners, no check after assignment.
- [HubSpot API: CRM search](https://developers.hubspot.com/docs/api-reference/search/guide). Filters, the limit of five searches a second, and the delay before new records appear.
- [HubSpot API: owners](https://developers.hubspot.com/docs/guides/api/crm/owners). Deactivated owners are archived and missing from the normal list.
- [HubSpot API: tasks](https://developers.hubspot.com/docs/api-reference/crm-tasks-v3/guide). Task fields and status values.
- [HubSpot API: associations](https://developers.hubspot.com/docs/api-reference/crm-associations-v4/guide). Type numbers 279, 204 and 202 that link contacts, tasks and notes.
- [Google Calendar API: list events](https://developers.google.com/workspace/calendar/api/v3/reference/events/list). timeMin and timeMax select events that overlap the current minute.
