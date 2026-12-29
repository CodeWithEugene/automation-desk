# Closed-won to onboarding handoff

Checks that a won deal has everything onboarding needs, finds promises in the sales notes, lets the rep confirm them, and then sets up the project, tasks and channel.

![Flow of Closed-won to onboarding handoff: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** handoff, onboarding, hubspot, asana, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/closed-won-handoff/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin closed-won-handoff` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A deal is won, and onboarding hears about it days later in a chat message. The go-live date is unknown, nobody can say who the technical contact is, and in the third week the customer asks for the free training that sales promised. The promise was in a note that nobody read. Tools that create a project the moment a deal closes only pass the gaps on faster.

**Who it helps:** Customer success teams, Sales teams, Implementation teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Onboarding chases the rep for missing facts | An incomplete deal goes back to the rep with an exact list, and to the manager after two days |
| Promises stay hidden in sales notes | Each promise is quoted, confirmed by the rep, and becomes a task with an owner and a date |
| The go-live date turns out to be impossible after the kickoff | The date is compared with the usual duration of each product before anybody agrees to it |
| Somebody copies the same tasks for each customer | The project, tasks, channel and introduction are ready minutes after the rep says yes |

## How it works

**Trigger.** A HubSpot workflow sends the deal ID when a deal is won, and again while handoff_status is not done.

1. **Take the deal once** (trigger). Answers HubSpot, and claims the deal in Postgres so that two requests cannot start two onboardings.
2. **Collect everything sales knows** (fetch). Reads the deal, company, contacts with their roles, products and notes.
3. **Find promises** (ai). Claude lists promises, concerns and the goal, each with a quote.
4. **Check the handoff** (logic). Looks for gaps, checks the quotes and the date, chooses the CSM and plans the tasks.
5. **Get what is missing** (action). Tells the rep, creates a task for tomorrow, and tells the manager after two days.
6. **Let the rep confirm** (human). Shows the goal, the date and each promise. No, or no answer in two days, leaves the handoff open.
7. **Start onboarding** (action). Creates the channel, project and tasks, and gives the rep an introduction to send.
8. **Close the handoff** (store). Marks the deal in HubSpot and Postgres as done.

### Decision rules

- Required: a company, a business sponsor and a technical contact with an email, a future go-live date, the customer's goal, and products.
- Products must add up to the deal amount within 1%, which allows for rounding.
- A promise, a concern or a goal from the notes counts only if its quote is really in a note. Promises without proof are shown to the rep separately.
- Kickoff is within two working days for deals of 40000 or more, and within five for the rest.
- Go-live is too soon when it is earlier than the kickoff plus the usual days of the slowest product. This is a warning, because the rep may know better.
- The CSM must cover the country and have room. The one with the smallest share of open onboardings is chosen.
- Tasks count from the kickoff or back from go-live, and never end on a weekend.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `deal` | {id, name, amount, currency, closedOn, won, goLive, goal} | HubSpot | yes |  |
| `company` | {name, country} or null | HubSpot | yes |  |
| `contacts` | array of {name, email, roles} | HubSpot | yes | Roles are the association labels between deal and contact |
| `lines` | array of {name, sku, quantity, amount} | HubSpot | yes |  |
| `notes` | array of {on, text} | HubSpot | no |  |
| `read` | {promises, concerns, goal}, {error} or null | Claude | no | Each point with a quote from the notes |
| `plan` | array of {sku, product, days, task, role, anchor, offset} | Plan tab | yes | Onboarding steps for each product |
| `team` | array of {name, email, slackId, role, regions, maxOpen} | Team tab | yes |  |
| `load` | array of {email, open} | Postgres | yes | Onboardings that are not live yet |
| `rules` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `missing` | array of text | Slack and a HubSpot task | What the rep must add |
| `question` | text | Slack | What the rep confirms |
| `tasks` | array of {name, dueOn, assignee, notes} | Asana |  |
| `brief` | text | Asana and Slack | Everything onboarding must know |
| `introduction` | text | HubSpot task | An email draft for the rep |
| `escalation` | text | Sales manager |  |

### Example

A complete deal with two proven promises and a go-live date that is too soon.

<details><summary>Input</summary>

```json
{
  "now": "2026-06-11T08:00:00.000Z",
  "attempt": 1,
  "deal": {
    "id": "501",
    "name": "Umoja Foods rollout",
    "amount": 48000,
    "currency": "USD",
    "closedOn": "2026-06-10",
    "won": true,
    "goLive": "2026-07-24",
    "goal": ""
  },
  "company": {
    "name": "Umoja Foods",
    "country": "Kenya"
  },
  "contacts": [
    {
      "name": "Grace Achieng",
      "email": "grace@umoja.example.com",
      "roles": [
        "Business sponsor"
      ]
    },
    {
      "name": "Tom Okello",
      "email": "tom@umoja.example.com",
      "roles": [
        "Technical contact"
      ]
    }
  ],
  "lines": [
    {
      "name": "Core platform",
      "sku": "CORE",
      "quantity": 12,
      "amount": 30000
    },
    {
      "name": "Stock integration",
      "sku": "STOCK",
      "quantity": 1,
      "amount": 18000
    }
  ],
  "rep": {
    "id": "101",
    "name": "Amina Otieno",
    "email": "amina@example.com",
    "slackId": "U0AMINA"
  },
  "notes": [
    {
      "on": "2026-06-02",
      "text": "Grace wants all 12 branches live before the August season. We promised free training for two branches ."
    },
    {
      "on": "2026-06-08",
      "text": "Tom asked for single sign-on. I said it will be ready in Q3. He is worried about the old stock data."
    }
  ],
  "read": {
    "promises": [
      {
        "text": "Free training for two branches",
        "quote": "We promised free training for two branches"
      },
      {
... 155 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "ready": true,
  "missing": [],
  "overdue": false,
  "message": "",
  "escalation": "",
  "taskBody": "",
  "tasks": [
    {
      "name": "Hold the kickoff call",
      "dueOn": "2026-06-15",
      "assignee": "kofi@example.com",
      "notes": "Role: csm"
    },
    {
      "name": "Get access to the stock system",
      "dueOn": "2026-06-18",
      "assignee": "amina@example.com",
      "notes": "Role: rep"
    },
    {
      "name": "Import the product list",
      "dueOn": "2026-06-25",
      "assignee": null,
      "notes": "Role: technical"
    },
    {
      "name": "Test the stock integration",
      "dueOn": "2026-07-10",
      "assignee": null,
      "notes": "Role: technical"
    },
    {
      "name": "Train the branch managers",
      "dueOn": "2026-07-17",
      "assignee": "kofi@example.com",
      "notes": "Role: csm"
    },
    {
      "name": "Confirm that everything is ready",
      "dueOn": "2026-07-21",
      "assignee": "kofi@example.com",
      "notes": "Role: csm"
    },
    {
      "name": "Keep the promise: Free training for two branches",
      "dueOn": "2026-07-24",
      "assignee": "kofi@example.com",
      "notes": "From the sales notes: \"We promised free training for two branches\""
    },
... 25 more lines in cases.json
```

</details>

## The AI step

Claude reads the sales notes and returns promises, concerns and the customer's goal, each with the exact words that prove it.

**Guardrail:** The code drops every point whose quote is not in the notes, and the rep confirms the rest. If Claude fails, the rep is told that promises were not checked. Claude writes nothing to the customer.

## Set it up

1. Create the table handoffs (deal_id text PRIMARY KEY, status text, attempt int, updated_at timestamptz, problem text, csm_email text, go_live date, project_url text).
2. In HubSpot, add the deal properties go_live_date (date), success_criteria, handoff_status and onboarding_project_url, and the labels Business sponsor and Technical contact between deals and contacts.
3. Build a HubSpot workflow: when a deal is won, send a webhook with dealId. Wait two days, and send it again if handoff_status is not done. Use the API key option and set the same header in n8n.
4. Create a Google Sheet with two tabs. Plan: sku, product, days, task, role, anchor, offsetDays, where sku * is for every order and anchor is start or golive. Team: name, email, slackId, role, regions, maxOpen.
5. Connect HubSpot, Postgres, Google Sheets, Claude, Slack and Asana. The Slack app needs permission to create channels and invite people.

### n8n

The workflow has 47 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Deal won | webhook | yes |
| Settings | set | no |
| Usable request? | if | no |
| Answer bad request | respondToWebhook | no |
| Claim deal | postgres | yes |
| Claimed? | if | no |
| Answer already handled | respondToWebhook | no |
| Answer accepted | respondToWebhook | no |
| Read deal | httpRequest | yes |
| Link contact roles | httpRequest | yes |
| List owners | httpRequest | yes |
| Read onboarding plan | googleSheets | yes |
| Read team | googleSheets | yes |
| Count open onboardings | postgres | yes |
| Wait for links | merge | no |
| Records to read | code | no |
| Read linked records | httpRequest | yes |
| Sort records | code | no |
| Any notes? | if | no |
| Find promises request | httpRequest | yes |
| Find promises | code | no |
| Wait for all facts | merge | no |
| Build input | code | no |
| Check the handoff | code (logic.js) | no |
| Complete? | if | no |
| Tell the rep | slack | yes |
| Create rep task | httpRequest | yes |
| Overdue? | if | no |
| Tell the manager | slack | yes |
| Save as open | postgres | yes |
| Save as asked | postgres | yes |
| Ask the rep | slack | yes |
| Take the answer | postgres | yes |
| Answer | switch | no |
| Say it stays open | slack | yes |
| Create channel | httpRequest | yes |
| New channel? | if | no |
| Invite rep and CSM | httpRequest | yes |
| Create project | httpRequest | yes |
| One item per task | code | no |
| Create tasks | httpRequest | yes |
| Post the brief | slack | yes |
| Give the rep a draft | httpRequest | yes |
| Wait for setup | merge | no |
| Project link | code | no |
| Mark deal as handed over | httpRequest | yes |
| Save as done | postgres | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `ASANA_ACCESS_TOKEN`, `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ASANA_WORKSPACE`, `CHANNEL`, `MANAGER_CHANNEL`, `MANAGER_OWNER_ID`, `RULES`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/sales-crm/closed-won-handoff/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin closed-won-handoff -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/closed-won-handoff` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Take the deal once | Webhook and Postgres | Webhooks and Postgres |
| Collect everything sales knows | HubSpot | HubSpot |
| Find promises | Anthropic Claude | Anthropic |
| Check the handoff | HTTP to serve.py | Webhooks to serve.py |
| Get what is missing | Slack and HubSpot | Slack and HubSpot |
| Let the rep confirm | Slack | Slack |
| Start onboarding | Slack and Asana | Slack and Asana |
| Close the handoff | HubSpot and Postgres | HubSpot and Postgres |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| HubSpot sends the same deal twice | The second request finds the deal claimed or done and stops |
| The deal changes while the rep is asked | A new request asks again with the new facts, and an answer to the older question has no effect |
| The channel name exists or Slack fails | The brief goes to the team channel and onboarding goes on |
| The run stops while the project is created | The row stays on creating and is not repeated, because that could make a second project. Finish it by hand, or delete the project and set the row to open |
| The run stops before the rep is asked | After an hour the next request from HubSpot takes the deal again |

**Running it twice.** The handoffs table holds one row per deal with a status: working, asked, open, creating or done. Each step moves the row only from the status it expects, so one deal gives one project.

**Security and privacy.** Protect the webhook with a secret header. Sales notes go to Claude and may contain opinions about people, so tell your sales team. The channel is visible to everybody in the workspace unless you change it to private. Give the Asana and HubSpot tokens only the access they need.

**Limits.** Weekends are skipped, public holidays are not. Only notes are read, not emails or call recordings. It reads up to 100 products and notes for each deal. It does not check whether the contract is signed.

## Measure it

- Hours from won to a complete handoff
- Share of deals complete at the first check
- Promises found after the kickoff
- Share of customers live on the agreed date

## Sources

- [Tray.ai: How to build a closed-won to onboarding handoff](https://tray.ai/automate/closed-won-to-onboarding-handoff/). Required facts, incomplete handoffs stay with the rep, and the rep confirms promises.
- [HubSpot: Use webhooks in workflows](https://knowledge.hubspot.com/workflows/how-do-i-use-webhooks-with-hubspot-workflows). Sending the deal with an API key in the header.
- [HubSpot: Associate records](https://developers.hubspot.com/docs/api-reference/latest/crm/associations/associate-records/guide.md). Labels between deals and contacts.
- [Asana: Create a project](https://developers.asana.com/reference/createproject). Workspace, dates and notes of a project.
- [Asana: Create a task](https://developers.asana.com/reference/createtask). Project, due date, and an email as assignee.
- [Slack: conversations.create](https://docs.slack.dev/reference/methods/conversations.create). Rules for channel names and the name_taken error.
