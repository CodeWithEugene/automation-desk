# Reply drafts that quote the help centre

Drafts an answer to each customer message using only published help centre articles, checks the quote behind every sentence, and leaves the draft as a private note for the agent.

![Flow of Reply drafts that quote the help centre: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** zendesk, help-center, claude, drafting, citations

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/grounded-reply-draft/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin grounded-reply-draft` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Many support questions are already answered in the help centre, yet agents still search, copy and rewrite the same paragraphs. Letting a model answer is risky. It fills gaps with plausible policy, and a wrong refund rule is the company's problem: a Canadian tribunal made Air Canada pay a passenger who had relied on its chatbot. A link to an article does not help either when the sentence above it says something the article does not.

**Who it helps:** Support agents, Support leads, Help centre writers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Agents search for the article, then rewrite it | The draft and its sources are on the ticket when the agent opens it |
| Nobody can tell which sentence of an AI answer is invented | A sentence without a matching quote never reaches the draft, and the note says what was left out |
| A second question in the message is overlooked | Every question is listed as answered or not answered |
| Missing and old articles are noticed by chance | Each unanswered question and each old article that was used goes to the help centre team |

## How it works

**Trigger.** A Zendesk trigger posts ticket_id when a customer writes a public comment. Tickets with a protected tag, tickets an agent has answered, and messages that already have a draft are logged as skipped.

1. **Customer wrote** (trigger). A Zendesk webhook sends the ticket number.
2. **Find the open question** (decision). Collects the customer's messages since the last answer and skips tickets that should not get a draft.
3. **Plan questions** (ai). Claude splits the message into separate questions and gives search words for each.
4. **Search the help centre** (fetch). One search per question, without a login, so that internal and unpublished articles cannot appear.
5. **Write the draft** (ai). Claude writes sentences from the articles and copies the words that prove each one.
6. **Double-check** (ai). A second call sees only the sentences and their quotes, and says whether each quote is enough.
7. **Check citations** (logic). Finds every quote in its article, compares the numbers and removes sentences that fail.
8. **Hand over** (human). Adds a private note with the draft, sources and warnings. An agent edits and sends it.
9. **Log the draft** (store). Records status and the reasons for removed sentences.
10. **Improve the help centre** (action). Lists unanswered questions and old articles and tells the help centre team.

### Decision rules

- A sentence stays only if it answers a question from the message and cites at least one article that the search returned.
- Every quote must be found in its article and be 15 or more characters long. Case, spacing and curly quotes are ignored.
- Every number in the sentence must also be in its quotes, so 14 days cannot replace 30 days.
- Links, and promises such as I will or I have, are removed. The agent makes promises, not the draft.
- The second reading must confirm the sentence. A missing answer counts as no.
- Ready: every question answered and nothing removed. Check: something was removed, a question is open, a Claude step failed, or an article was last edited over 365 days ago. None: no sentence survived.
- One removed sentence is enough for check, because it may have held a condition that changes the answer.
- An open question becomes a help centre gap unless it needs access to the customer's account or Claude failed.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `ticket` | {id, commentId, subject, text, tags, updatedAt} | Zendesk | yes | text is everything the customer wrote since the last public answer |
| `questions` | array of {id, question, search, needsAccount} | Claude | yes | At most 4. The subject line is used if the plan is empty |
| `articles` | array of {id, title, url, editedAt, text} | Zendesk help centre search | yes | Public articles only, at most 6, HTML removed |
| `sentences` | array of {questionId, text, citations} | Claude | yes | Each citation has an articleId and an exact quote |
| `verdicts` | array of {number, supported} | Second Claude call | yes | Judges each sentence from its quotes alone |
| `error` | text or null | Claude | yes | Why a Claude step failed or declined |
| `flagged` | array of {articleId, flaggedAt} | Old articles tab | no |  |
| `settings` | object | Settings | yes | staleDays (365) and reflagDays (30) |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | ready, check or none | Zendesk tag and log |  |
| `reply` | text | Private note | Only sentences that passed |
| `dropped` | array of {text, reason} | Private note and log |  |
| `unanswered` | array | Private note |  |
| `sources` | array of article ids | Log |  |
| `gaps` | array of {question, search} | Gaps tab and Slack | Leaves out questions that need account access |
| `oldArticles` | array | Old articles tab and Slack | Not reported again within 30 days |
| `note and docsMessage` | text | Zendesk and Slack |  |

### Example

One question answered from an old article, one unsupported claim removed, one task for the agent.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-03T09:12:00.000Z",
  "ticket": {
    "id": 5120,
    "commentId": 7003,
    "subject": "Return and address",
    "text": "Hello, how long do I have to return an order I have not opened?\n\nAnd can I still change the delivery address after it has shipped? Please also cancel order 5512.",
    "tags": [
      "email",
      "draft-none"
    ],
    "updatedAt": "2026-03-03T09:10:30Z"
  },
  "error": null,
  "questions": [
    {
      "id": "q1",
      "question": "How long can an unopened order be returned?",
      "search": "return unopened order",
      "needsAccount": false
    },
    {
      "id": "q2",
      "question": "Can the delivery address be changed after shipping?",
      "search": "change delivery address",
      "needsAccount": false
    },
    {
      "id": "q3",
      "question": "Can order 5512 be cancelled?",
      "search": "cancel order",
      "needsAccount": true
    }
  ],
  "articles": [
    {
      "id": "36001",
      "title": "Return an order",
      "url": "https://example.zendesk.com/hc/en-us/articles/36001-Return-an-order",
      "editedAt": "2024-11-02T08:00:00Z",
      "text": "Time limit You can return unopened items within 30 days of delivery. Refunds go back to the original payment method within 5 business days after we receive the parcel."
    },
    {
      "id": "36002",
      "title": "Track your parcel",
      "url": "https://example.zendesk.com/hc/en-us/articles/36002-Track-your-parcel",
      "editedAt": "2026-01-15T08:00:00Z",
      "text": "Open Orders & returns and choose Track parcel to see where your delivery is."
    }
  ],
  "sentences": [
    {
      "questionId": "q1",
      "text": "You can return unopened items within 30 days of delivery.",
      "citations": [
        {
          "articleId": "36001",
          "quote": "You can return unopened items within 30 days of delivery"
        }
      ]
    },
    {
      "questionId": "q1",
      "text": "The refund goes back to your original payment method within 5 business days after we receive the parcel.",
      "citations": [
        {
          "articleId": "36001",
          "quote": "Refunds go back to the original payment method within 5 business days after we receive the parcel."
        }
      ]
... 37 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "ticketId": 5120,
  "status": "check",
  "tag": "draft-check",
  "reply": "You can return unopened items within 30 days of delivery. The refund goes back to your original payment method within 5 business days after we receive the parcel.",
  "dropped": [
    {
      "text": "You can change the address on the Track parcel page.",
      "reason": "the second reading found that the quote does not support it"
    }
  ],
  "unanswered": [
    "Can the delivery address be changed after shipping?",
    "Can order 5512 be cancelled?"
  ],
  "sources": [
    "36001"
  ],
  "gaps": [
    {
      "question": "Can the delivery address be changed after shipping?",
      "search": "change delivery address"
    }
  ],
  "oldArticles": [
    {
      "articleId": "36001",
      "title": "Return an order",
      "url": "https://example.zendesk.com/hc/en-us/articles/36001-Return-an-order",
      "editedAt": "2024-11-02T08:00:00Z"
    }
  ],
  "note": "Draft reply that needs your attention. [draft for comment 7003]\n\nYou can return unopened items within 30 days of delivery. The refund goes back to your original payment method within 5 business days after we receive the parcel.\n\nSources:\n- Return an order https://example.zendesk.com/hc/en-us/articles/36001-Return-an-order\n\nBefore you answer:\n- Not answered: Can the delivery address be changed after shipping? (no help centre article supports an answer)\n- Not answered: Can order 5512 be cancelled? (needs account data or an action by you)\n- Left out: \"You can change the address on the Track parcel page.\" because the second reading found that the quote does not support it\n- Old article: \"Return an order\" was last edited on 2024-11-02",
  "docsMessage": "Help centre work from ticket 5120\n- No article answers: Can the delivery address be changed after shipping?\n- Not edited since 2024-11-02: Return an order https://example.zendesk.com/hc/en-us/articles/36001-Return-an-order"
}
```

</details>

## The AI step

Three calls to Claude: split the message into questions, draft from the articles, and judge each sentence against its quotes.

**Guardrail:** The draft is never sent. Code checks article numbers, exact quotes and figures, and it does not accept the model's word for any of them. The customer's message and the articles are passed as data with an instruction to ignore commands in them.

## Set it up

1. In Zendesk create a webhook to the n8n URL with a header secret, and a trigger for public comments by the end user. Send {"ticket_id": "{{ticket.id}}"}.
2. Set zendeskUrl and locale in Settings, and list the tags that must never get a draft.
3. Create a Google Sheet with three tabs. Drafts: loggedAt, ticketId, status, detail, sources. Gaps: loggedAt, ticketId, question, search. Old articles: flaggedAt, articleId, title, url, editedAt.
4. Connect Zendesk, Anthropic, Slack and Google Sheets. For Python and Rust, ZENDESK_EMAIL_TOKEN is the agent address followed by /token.
5. Run it on 50 solved tickets, compare the drafts with what agents sent, and only then switch on the trigger.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Customer wrote | webhook | yes |
| Settings | set | no |
| Fetch ticket | httpRequest | yes |
| Fetch conversation | httpRequest | yes |
| Find open question | code | no |
| Draft needed? | if | no |
| Log skipped | googleSheets | yes |
| Read flagged articles | googleSheets | yes |
| Plan questions request | httpRequest | yes |
| Plan questions | code | no |
| Tidy questions | code | no |
| One item per question | splitOut | no |
| Search help centre | httpRequest | yes |
| Rank articles | code | no |
| Articles found? | if | no |
| Write draft request | httpRequest | yes |
| Write draft | code | no |
| Anything drafted? | if | no |
| List claims | code | no |
| Check claims request | httpRequest | yes |
| Check claims | code | no |
| Build input | code | no |
| Citation check | code (logic.js) | no |
| Add private note | httpRequest | yes |
| Log draft | googleSheets | yes |
| Any gaps? | if | no |
| One row per gap | code | no |
| Log gaps | googleSheets | yes |
| Old articles used? | if | no |
| One row per article | code | no |
| Flag old articles | googleSheets | yes |
| Tell the docs team? | if | no |
| Post to docs channel | slack | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `DOCS_CHANNEL`, `LOCALE`, `NO_DRAFT_TAGS`, `REFLAG_DAYS`, `SHEET_ID`, `STALE_DAYS`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/grounded-reply-draft/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin grounded-reply-draft -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/grounded-reply-draft` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Customer wrote | Webhooks | Webhooks by Zapier |
| Find the open question | Zendesk and Filter | Zendesk and Filter |
| Plan questions | Anthropic Claude | Anthropic (Claude) |
| Search the help centre | HTTP | Webhooks by Zapier |
| Write the draft | Anthropic Claude | Anthropic (Claude) |
| Double-check | Anthropic Claude | Anthropic (Claude) |
| Check citations | HTTP to serve.py | Webhooks to serve.py |
| Hand over | Zendesk | Zendesk |
| Log the draft | Google Sheets | Google Sheets |
| Improve the help centre | Google Sheets, Slack | Google Sheets, Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The search misses the right article | The question is shown as not answered and logged as a gap with its search words, so a writer can add labels or fix the title |
| Two articles contradict each other | This is not detected. Both are listed as sources, so the agent can see them |
| The model joins two true quotes into a false sentence | The second reading is there to catch this, but it is a model too. The agent stays responsible for the reply |
| An agent replies while the draft is being written | Zendesk answers 409 to the safe update, so no outdated note is added |
| Claude is down or declines | The private note says that Claude did not finish and why, so the agent answers without a draft. Nothing is reported as a help centre gap. If only the first step fails, the subject line is searched and the draft is marked check |

**Running it twice.** The private note carries the number of the comment it answers. A second event for the same comment finds that mark and stops. The note is written before the logs, so a failed log can lose a row but never doubles a note.

**Security and privacy.** The customer's message goes to the Claude API, so check your data agreement first. Protected tags such as cat-security and legal are skipped. Help centre search runs without credentials, which keeps restricted articles out. A help centre that requires sign-in needs a dedicated end-user login instead.

**Limits.** Exact quotes prove where words came from, not that the article is right. The promise filter knows English phrases only. Images, videos and attachments are not read. Articles are cut at 12,000 characters. Zendesk search works on words, so unusual wording can miss an article.

## Measure it

- Share of drafts sent with small edits
- Sentences removed per draft and why
- Open questions per week that became articles
- Time from customer message to agent reply

## Sources

- [CBS News: Air Canada chatbot case](https://www.cbsnews.com/news/aircanada-chatbot-discount-customer). The tribunal held the airline responsible for a wrong refund rule given by its chatbot.
- [Claude docs: reduce hallucinations](https://platform.claude.com/docs/en/test-and-evaluate/strengthen-guardrails/reduce-hallucinations). Advises exact quotes, permission to say nothing, and removing claims without a supporting quote.
- [Claude docs: structured outputs](https://platform.claude.com/docs/en/build-with-claude/structured-outputs). The built-in citations feature cannot be combined with a JSON schema, so quotes are fields here and are checked in code.
- [Zendesk API: help center search](https://developer.zendesk.com/api-reference/help_center/help-center-api/help_center_search/). Article search, open to anonymous users.
- [Zendesk API: articles](https://developer.zendesk.com/api-reference/help_center/help-center-api/articles/). Meaning of edited_at, draft and user_segment_id.
- [n8n template 2198: reply drafts in Gmail with an OpenAI assistant](https://n8n.io/workflows/2198). A popular version without citation checks.
