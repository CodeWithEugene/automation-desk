# Knowledge gap finder

Groups last week's solved Zendesk tickets into questions, compares what agents answered with what the help centre says, and proposes the few articles worth writing, correcting or renaming.

![Flow of Knowledge gap finder: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** zendesk, linear, help-centre, documentation, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/knowledge-gap-finder/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin knowledge-gap-finder` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Agents answer the same questions every week and nobody writes the article. When somebody does look, they read hundreds of tickets by hand once a year. The result is a list of missing articles, although many gaps are something else: an article that is wrong, one that customers cannot find, or a question that no article can answer because it depends on the account. Afterwards nobody checks whether the new article reduced the questions.

**Who it helps:** Support operations, Technical writers and docs leads, Customer education teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody reads and tags tickets by hand to find frequent questions | Solved tickets are grouped every Monday, counted by customer and matched to earlier topics |
| Every gap becomes a request for a new article | Each topic is sorted into write, extend, correct, rename, or solve in the product |
| Writers have to ask support for the right answer | The task quotes an agent's answer and links the tickets |
| Nobody knows if an article helped | Four weeks after a task is finished, questions per week are compared with the count from before |

## How it works

**Trigger.** Every Monday at 06:00, for tickets solved in the 7 days before.

1. **Every Monday** (trigger). Reads the tasks in Linear and the topic history.
2. **Read solved tickets** (fetch). Gets up to 100 tickets and drops spam, merged and automatically closed ones.
3. **Group into questions** (ai). Claude groups tickets that need the same answer and reuses known topics.
4. **Keep frequent topics** (logic). Counts different customers, uses each ticket once, and drops ticket numbers that do not exist.
5. **Collect both answers** (fetch). Searches the public help centre and reads the agents' replies in two tickets for each topic.
6. **Compare** (ai). Claude says whether the article covers, lacks or contradicts the answer, and quotes both.
7. **Judge the gap** (decision). Checks the quotes, names the kind of gap, and looks at earlier work on the topic.
8. **Agree on the work** (human). The docs lead sees at most 5 tasks. A no keeps the topics quiet for 8 weeks.
9. **Create tasks** (action). Each task has the question, the agents' answer, the article and ticket links.
10. **Remember** (store). Writes one row for each topic and week.

### Decision rules

- A topic needs 3 different customers in the week. One customer with five tickets counts once.
- The answer depends on the account: no article. It is listed as work for the product or for a self-service action.
- No article and an agent's answer that is quoted correctly: write. Article lacks part of it: extend. Article contradicts the agents: correct, with high priority.
- The article answers the question and is 28 days old or more: rename it with the words customers use. Newer articles get time to work.
- Two agents who contradict each other, or a claim whose quote of at least 15 characters is not in the text, go to a person.
- A topic with an open task gets no second task.
- A finished task is judged after 28 days. If customers per week are above 70% of the count from before, it is proposed again.
- At most 5 tasks a week: corrections first, then repeats, then by number of customers. 10 customers or more give high priority.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `topics` | list of {topicId, title, question, search, fixedAnswer, ticketIds, customers, articles, answers, reading} | Zendesk and Claude | yes | Up to 8 questions from at least 3 customers. reading compares answers and articles, with quotes |
| `history` | list of {loggedAt, topicId, title, customers, action} | Topics tab | yes | One row per topic and week |
| `tasks` | list of {topicId, identifier, createdAt, completedAt, canceledAt} | Linear | yes | Tasks with the label knowledge-gap |
| `solved` | number | Zendesk | yes | Solved tickets read |
| `error` | text or null | Claude | no | Set when the grouping failed |
| `settings` | object | Settings | yes | Tasks per week (5), days to settle (28), days a no lasts (56) |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `tasks` | list of {topicId, title, priority, description} | Linear | Only after approval |
| `question` | text | Docs lead in Slack |  |
| `rows` | list of {topicId, title, customers, gap, action, reason} | Topics tab | The memory of the flow |
| `digest` | text | Slack |  |

### Example

A normal Monday with five frequent questions.

<details><summary>Input</summary>

```json
{
  "now": "2026-05-18T06:00:00.000Z",
  "today": "2026-05-18",
  "zendeskUrl": "https://example.zendesk.com",
  "history": [
    {
      "loggedAt": "2026-03-16T06:00:00.000Z",
      "topicId": "2026-03-16-1",
      "title": "Reset two-factor codes",
      "customers": 6,
      "action": "task"
    },
    {
      "loggedAt": "2026-04-20T06:00:00.000Z",
      "topicId": "2026-03-16-1",
      "title": "Reset two-factor codes",
      "customers": 5,
      "action": "measuring"
    },
    {
      "loggedAt": "2026-04-27T06:00:00.000Z",
      "topicId": "2026-03-16-1",
      "title": "Reset two-factor codes",
      "customers": 5,
      "action": "measuring"
    },
    {
      "loggedAt": "2026-05-04T06:00:00.000Z",
      "topicId": "2026-03-16-1",
      "title": "Reset two-factor codes",
      "customers": 4,
      "action": "measuring"
    },
    {
      "loggedAt": "2026-05-11T06:00:00.000Z",
      "topicId": "2026-03-16-1",
      "title": "Reset two-factor codes",
      "customers": 5,
      "action": "measuring"
    },
    {
      "loggedAt": "2026-05-04T06:00:00.000Z",
      "topicId": "2026-05-04-1",
      "title": "Export contacts",
      "customers": 4,
      "action": "task"
    }
  ],
  "tasks": [
    {
      "topicId": "2026-05-04-1",
      "identifier": "DOC-31",
      "createdAt": "2026-05-04T06:05:00.000Z",
      "completedAt": null,
      "canceledAt": null
    },
    {
      "topicId": "2026-03-16-1",
      "identifier": "DOC-12",
      "createdAt": "2026-03-16T06:05:00.000Z",
      "completedAt": "2026-04-13T15:00:00.000Z",
      "canceledAt": null
    }
  ],
  "error": null,
  "solved": 16,
  "topics": [
    {
      "topicId": "2026-05-18-1",
      "title": "PDF invoices",
... 183 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "tasks": [
    {
      "topicId": "2026-05-18-4",
      "title": "Correct the article: Change the delivery day",
      "priority": 2,
      "description": "3 customers asked this in the last 7 days.\n\n**Question**\nCan I change the delivery day?\n\n**What to do**\nCorrect the article: the article says something else than the agents.\n\n**What agents answer**\n> change the day until 18:00 the evening before\n\n**Article**\n[Delivery times](https://example.zendesk.com/hc/en-us/articles/502), last edited on 2025-02-01\n\n**Words customers use**\nchange delivery day\n\n**Tickets**\n- https://example.zendesk.com/agent/tickets/9013\n- https://example.zendesk.com/agent/tickets/9012\n- https://example.zendesk.com/agent/tickets/9011\n\nCheck the answer with the product team before you publish.\n\nTopic: 2026-05-18-4"
    },
    {
      "topicId": "2026-03-16-1",
      "title": "Look again: Reset two-factor codes",
      "priority": 3,
      "description": "3 customers asked this in the last 7 days.\n\n**Question**\nHow do I reset my two-factor codes?\n\n**What to do**\nLook again, the last change did not help: 4.4 customers a week after DOC-12, 6 before.\n\n**What agents answer**\n> Use one of the backup codes\n\n**Article**\n[Two-factor sign-in](https://example.zendesk.com/hc/en-us/articles/501), last edited on 2026-04-12\n\n**Words customers use**\nlost phone codes\n\n**Tickets**\n- https://example.zendesk.com/agent/tickets/9007\n- https://example.zendesk.com/agent/tickets/9006\n- https://example.zendesk.com/agent/tickets/9005\n\nCheck the answer with the product team before you publish.\n\nTopic: 2026-03-16-1"
    },
    {
      "topicId": "2026-05-18-1",
      "title": "Write an article: PDF invoices",
      "priority": 3,
      "description": "4 customers asked this in the last 7 days.\n\n**Question**\nWhere can I download my invoice as a PDF?\n\n**What to do**\nWrite an article: no article answers it.\n\n**What agents answer**\n> Open Billing, choose History and click the arrow\n\n**Words customers use**\ndownload invoice pdf\n\n**Tickets**\n- https://example.zendesk.com/agent/tickets/9004\n- https://example.zendesk.com/agent/tickets/9003\n- https://example.zendesk.com/agent/tickets/9002\n- https://example.zendesk.com/agent/tickets/9001\n\nCheck the answer with the product team before you publish.\n\nTopic: 2026-05-18-1"
    }
  ],
  "question": "Create 3 task(s) for the help centre?\n- Correct the article: Change the delivery day (3 customers, the article says something else than the agents)\n- Look again, the last change did not help: Reset two-factor codes (3 customers, 4.4 customers a week after DOC-12, 6 before)\n- Write an article: PDF invoices (4 customers, no article answers it)\n\nNo keeps these topics quiet for 56 days.",
  "rows": [
    {
      "topicId": "2026-05-18-1",
      "title": "PDF invoices",
      "customers": 4,
      "gap": "write",
      "action": "task",
      "reason": "no article answers it"
    },
    {
      "topicId": "2026-03-16-1",
      "title": "Reset two-factor codes",
      "customers": 3,
      "gap": "recheck",
      "action": "task",
      "reason": "4.4 customers a week after DOC-12, 6 before"
    },
    {
      "topicId": "2026-05-18-3",
      "title": "Refund status",
      "customers": 3,
      "gap": "automate",
      "action": "automate",
      "reason": "the answer depends on the customer's account"
    },
    {
      "topicId": "2026-05-18-4",
      "title": "Change the delivery day",
... 16 more lines in cases.json
```

</details>

## The AI step

One call groups the tickets into questions. One call for each frequent question compares the agents' answers with the articles found.

**Guardrail:** Code counts the customers, checks that tickets and articles exist, and looks up every quote. A docs lead approves the tasks, and Claude writes no article.

## Set it up

1. Create a Google Sheet with a tab Topics: loggedAt, topicId, title, customers, gap, action, reason. Format topicId as plain text, so that it does not become a date.
2. In Linear, create the label knowledge-gap. Put its ID and the team ID in Settings.
3. Put your Zendesk address, help centre locale and Slack channel in Settings. Add tags of tickets that should not count to skipTags.
4. Connect Zendesk, Linear, Google Sheets, Slack and Anthropic.
5. Tell writers to keep the last line of the task and to close it when the article is live.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Fetch earlier tasks | httpRequest | yes |
| Read topic history | googleSheets | yes |
| Plan the week | code | no |
| Search solved tickets | httpRequest | yes |
| Drop noise | code | no |
| Enough tickets? | if | no |
| Log quiet week | googleSheets | yes |
| Group questions request | httpRequest | yes |
| Group questions | code | no |
| Keep frequent topics | code | no |
| Any frequent topic? | if | no |
| One item per topic | splitOut | no |
| Search help centre | httpRequest | yes |
| Two tickets per topic | splitOut | no |
| Fetch agent answers | httpRequest | yes |
| Wait for both | merge | no |
| Pair the evidence | code | no |
| One item per pair | splitOut | no |
| Compare answers request | httpRequest | yes |
| Compare answers | code | no |
| Build input | code | no |
| Judge gaps | code (logic.js) | no |
| Post digest | slack | yes |
| Any new task? | if | no |
| Ask docs lead | slack | yes |
| Approved? | if | no |
| Take approved tasks | code | no |
| Create task | httpRequest | yes |
| Rows for the history | code | no |
| Save topics | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `LINEAR_API_KEY`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `DOCS_CHANNEL`, `HIGH_CUSTOMERS`, `LINEAR_LABEL`, `LINEAR_LABEL_ID`, `LINEAR_TEAM_ID`, `LOCALE`, `MAX_TASKS`, `MAX_TOPICS`, `MIN_CUSTOMERS`, `SETTLE_DAYS`, `SHEET_ID`, `SKIP_TAGS`, `SNOOZE_DAYS`, `STILL_HIGH_SHARE`, `ZENDESK_URL`.

```bash
python3 automations/customer-support/knowledge-gap-finder/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin knowledge-gap-finder -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/knowledge-gap-finder` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every Monday | Scheduler | Schedule by Zapier |
| Read solved tickets | Zendesk | Zendesk |
| Group into questions | Anthropic Claude | Anthropic (Claude) |
| Keep frequent topics | HTTP to serve.py | Webhooks to serve.py |
| Collect both answers | Zendesk | Zendesk |
| Compare | Anthropic Claude | Anthropic (Claude) |
| Judge the gap | HTTP to serve.py | Webhooks to serve.py |
| Agree on the work | Slack | Slack |
| Create tasks | Linear | Linear |
| Remember | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude cannot group the tickets | The digest says so and no task is proposed |
| One comparison fails | That topic is listed under Please look and the others go on |
| Claude gives a known question a new name | It gets a new topic and its history starts again. The approval message is the place to notice it |
| Linear refuses to create a task | Linear can report an error with status 200, so check the first run. The topic has no task in Linear and is proposed again next week |
| The agents' answer is wrong | Two tickets are compared, and the task asks the writer to check with the product team |

**Running it twice.** Linear is the record of started work. Each task ends with its topic number, so a second run finds it and does not create it again. A second run on the same Monday writes the topic rows twice, which raises the counts after a finished task.

**Security and privacy.** Up to 500 characters of each ticket, and the agents' replies in two tickets for each topic, go to Claude. Tasks contain a quote from an agent and ticket links, but no customer text. Check quotes for personal details before you approve. The help centre is searched without a login, so internal articles do not count as coverage.

**Limits.** It sees only customers who wrote to support. People who searched and gave up are in the search report of your help centre. Only the 100 newest solved tickets of the week are read. The change after a task is a comparison before and after, not proof that the article caused it.

## Measure it

- Frequent questions without an article
- Share of finished tasks that reduced questions
- Days from proposal to published article
- Customers per week on the top topics

## Sources

- [HelpDocs: How we identified our knowledge base gaps](https://blog.helpdocs.io/how-we-identified-our-knowledge-base-gaps/). One team's manual review of a month of tickets. It took long, and many tickets needed automation instead of articles.
- [eesel AI: Support knowledge gap analysis](https://www.eesel.ai/blog/en/support-knowledge-gap-analysis.md). Kinds of gap, sorting by volume and by whether the answer is the same each time, and a recheck after 30 days.
- [Zendesk Support search reference](https://support.zendesk.com/hc/en-us/articles/4408886879258-Zendesk-Support-search-reference). Syntax for status and solved date.
- [Linear GraphQL API](https://linear.app/developers/graphql). Endpoint, API key header and issueCreate.
