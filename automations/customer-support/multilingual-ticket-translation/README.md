# Two-way ticket translation with checks

Translates customer messages into a private note and agent replies back to the customer, and holds anything that fails its checks.

![Flow of Two-way ticket translation with checks: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** translation, multilingual, zendesk, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/multilingual-ticket-translation/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin multilingual-ticket-translation` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A support team reads English, but customers write in many languages. Pasting into a translator loses order numbers, drops a "not" now and then, and leaves no record of what the customer was actually sent.

**Who it helps:** Support teams that sell abroad, Agents who answer in one language.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Agents copy text into a translator and back | The translation appears on the ticket as a private note |
| A dropped negation or wrong number is found by the customer | A second reading and exact-copy checks hold the reply |
| Promises about money go out unseen in another language | Sensitive replies wait for a yes with a back-translation |
| Nobody knows what was sent | Each translated message is noted on the ticket and logged |

## How it works

**Trigger.** A Zendesk trigger when a comment is added. Agents write /reply in an internal note to answer the customer.

1. **Comment added** (trigger). Receives the ticket ID.
2. **Find the message** (fetch). The newest customer message or /reply without a translation note, and the customer's locale.
3. **Translate** (ai). Claude translates and names the source language.
4. **Check** (ai). A second call translates back and lists changes in meaning.
5. **Judge** (logic). Exact copies, length, language list and sensitive words.
6. **Note or send** (action). Private note for agents or public reply for the customer.
7. **Approve sensitive replies** (human). Shows the original, the translation and the back-translation.
8. **Log** (store). One row per message.

### Decision rules

- A failed translation, a cut message or a language off the list is held for a person.
- A customer already writing the agents' language needs nothing. A customer who reads it gets the agent's text unchanged.
- Numbers, email addresses and links must appear unchanged in the translation.
- For messages of 40 characters or more, the translation must be 0.4 to 2.5 times as long.
- A customer message that fails a check is still noted, with a warning.
- An agent reply that fails a check is not sent.
- A reply about refunds, compensation, legal, contracts, cancellation, guarantees or liability needs approval.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `message` | {id, ticketId, direction, text, cut} | Zendesk comments | yes |  |
| `target` | language code | Customer locale or settings | yes |  |
| `translation` | {sourceLanguage, text} or {error} | Claude | yes |  |
| `check` | {backTranslation, meaningChanged, issues} or {error} or null | Claude | no |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action` | note, send, approve, hold or none | Routing |  |
| `note` | text | Private comment |  |
| `reply` | text | Public comment |  |
| `reasons` | array | Slack and log |  |
| `review` | text | Approver |  |

### Example

recorded customer message.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T10:00:00.000Z",
  "message": {
    "id": 31,
    "ticketId": 501,
    "direction": "inbound",
    "text": "Meine Bestellung A-7731 ist nicht angekommen. Bitte schreiben Sie an jo@example.com.",
    "cut": false
  },
  "target": "en",
  "translation": {
    "sourceLanguage": "de",
    "text": "My order A-7731 has not arrived. Please write to jo@example.com."
  },
  "check": {
    "backTranslation": "Meine Bestellung A-7731 ist nicht angekommen. Bitte schreiben Sie an jo@example.com.",
    "meaningChanged": false,
    "issues": []
  },
  "settings": {
    "supported": [
      "en",
      "de",
      "fr",
      "es",
      "it",
      "pt",
      "nl",
      "pl",
      "ja"
    ],
    "minLengthRatio": 0.4,
    "maxLengthRatio": 2.5
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "action": "note",
  "reasons": [],
  "direction": "inbound",
  "language": "de",
  "target": "en",
  "messageId": 31,
  "reply": "",
  "note": "[tx:31] From de:\n\nMy order A-7731 has not arrived. Please write to jo@example.com.",
  "review": ""
}
```

</details>

## The AI step

Translates, then in a separate call reads the translation back.

**Guardrail:** Numbers, addresses and links must be copied exactly, the checker's findings are shown, and nothing doubtful is sent to a customer. Customer text is data.

## Set it up

1. Add a Zendesk trigger for new comments that posts ticket_id with a header secret.
2. Create a Google Sheet tab named Translations (ticketId, commentId, direction, language, action, reasons, at).
3. Set the agent language and the supported list, and connect Zendesk, Anthropic and Slack.
4. Tell agents to start an internal note with /reply to send a translated answer.

### n8n

The workflow has 26 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Comment added | webhook | yes |
| Settings | set | no |
| Fetch ticket | httpRequest | yes |
| Fetch conversation | httpRequest | yes |
| Fetch customer | httpRequest | yes |
| Pick the message | code | no |
| Something to translate? | if | no |
| Translate request | httpRequest | yes |
| Translate | code | no |
| Translated? | if | no |
| Check the translation request | httpRequest | yes |
| Check the translation | code | no |
| Build input | code | no |
| Judge the translation | code (logic.js) | no |
| What to do | switch | no |
| Post translation for agents | httpRequest | yes |
| Send the reply | httpRequest | yes |
| Record what was sent | httpRequest | yes |
| Ask before sending | slack | yes |
| Send approved? | if | no |
| Send approved reply | httpRequest | yes |
| Record approved send | httpRequest | yes |
| Record the refusal | httpRequest | yes |
| Note why it was held | httpRequest | yes |
| Alert the team | slack | yes |
| Log translation | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_USER` in the environment.
Optional settings: `AGENT_LANGUAGE`, `MAX_CHARS`, `MAX_LENGTH_RATIO`, `MIN_LENGTH_RATIO`, `SHEET_ID`, `SLACK_CHANNEL`, `SUPPORTED`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/multilingual-ticket-translation/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin multilingual-ticket-translation -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/multilingual-ticket-translation` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Comment added | Zendesk webhook | Zendesk |
| Find the message | Zendesk | Zendesk |
| Translate | Anthropic Claude | Anthropic |
| Check | Anthropic Claude | Anthropic |
| Judge | HTTP to serve.py | Webhooks to serve.py |
| Note or send | Zendesk | Zendesk |
| Approve sensitive replies | Slack | Slack |
| Log | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Claude is unavailable or refuses | The message is marked as not translated or not sent, and the team is alerted |
| A number is written differently in the other language, such as 1,50 for 1.50 | The check flags it and a person decides |
| The customer profile has the wrong locale | The reply goes out in that language. Correct the profile; the note shows which language was used |
| Two comments arrive together | The newest is handled first. Writing the note fires the trigger again for the other |
| Another comment arrives while an approval is waiting | The same reply can be put up for approval again. Approve only one, or set a time limit on the Slack node |

**Running it twice.** Each handled message leaves a private note with its ID, so later triggers skip it. A failure between the reply and its note can send a reply twice.

**Security and privacy.** Message text goes to Claude. Only internal notes written by agents can send anything, so a customer cannot trigger a reply. Protect the webhook with a header secret.

**Limits.** The second reading is by the same model family and can miss the same mistake. One message per run. Only plain text is translated. Zendesk's docs do not say that include=users on ticket comments returns the authors with their roles; check one ticket, or agent replies are not recognised.

## Measure it

- Share of replies held
- Approval rate of sensitive replies
- Time to first answer for non-English customers

## Sources

- [Zendesk Ticket Comments API](https://developer.zendesk.com/api-reference/ticketing/tickets/ticket_comments/). Public flag, plain_body and users side-load.
- [Critical translation error categories (WMT 2021)](https://statmt.org/wmt21/quality-estimation-task_critical-error-examples.html). Why negation, numbers and names are checked.
- [Smartling Zendesk translation](https://help.smartling.com/hc/en-us/articles/1260804037789). How inbound ticket translation is done with a plugin.
- [n8n template: multilingual support tickets with Claude](https://n8n.io/workflows/13940). A triage-and-reply approach.
