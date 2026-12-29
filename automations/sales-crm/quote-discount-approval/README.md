# Quote discount approval

Works out the real discount and margin of a HubSpot quote, asks the right one or two people in Slack, and releases the quote only if its prices did not change in the meantime.

![Flow of Quote discount approval: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** hubspot, quotes, approvals, pricing

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/quote-discount-approval/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin quote-discount-approval` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A rep needs an answer on a discount today. They ask in chat, the manager says yes without seeing the margin, and nobody writes it down. The discount on the quote is not always the real one: the rep can type over the list price, or split one deal into two quotes that both stay under the limit. When the quote changes after the yes, the approval covers something nobody saw.

**Who it helps:** Sales managers, Deal desk, Finance, Account executives.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The rep looks up who may approve and asks in chat | The discount, margin and deal size decide who is asked |
| The manager opens the quote and a price list | One message shows list price, offer, margin, the rules that apply and the rep's reason |
| Finance hears about a low margin after signing | Low margins always go to finance or the CFO first |
| Nobody knows which discount was approved | Every decision is logged with the exact prices it covers |

## How it works

**Trigger.** A HubSpot workflow or button sends the quote number and the rep's reason.

1. **Receive the quote** (trigger). Takes the quote number from the webhook and nothing else. All prices are read from HubSpot.
2. **Load prices** (fetch). Reads the quote, its line items and the list and cost prices of each product.
3. **Work out the approval** (logic). Calculates the real discount and margin, and picks the level and the people.
4. **Choose the route** (decision). Publish without approval, fix something first, nobody can approve, or ask.
5. **Ask** (human). The manager answers first. Finance or the CFO is asked only after the manager says yes. No answer in 3 days counts as no.
6. **Check again** (decision). Reads the quote and lines again. Changed prices cancel the approval.
7. **Set the status** (action). Pending while people decide, then back to draft, or rejected.
8. **Log and tell the rep** (store). Writes the decision with its exact prices and sends the rep the result.

### Decision rules

- The discount is measured from the higher of the library price and the price on the quote, over all lines.
- Up to 10% a rep decides alone. Up to 20% the manager, up to 30% the manager and finance, above that the manager and the CFO.
- From 50,000 USD the limits are 5, 15 and 25%, because a few percent of a large deal is real money.
- Other quotes for the same deal from the last 30 days are added to its size. Splitting a deal does not lower the approver.
- A margin below 40% needs finance, and below 20% the CFO, whatever the discount is.
- More than 40% off a single line, or a discount with an unknown cost price, needs at least the manager.
- Nobody approves their own quote. A person who is away is replaced by their deputy. If that fails, the deal desk is told.
- The same prices that were approved in the last 30 days need no new approval. The same prices that were refused are sent back.
- A request that needs approval must have a reason of at least 15 characters.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `reason` | text | Webhook | yes | Why the customer should get the discount |
| `quote` | object {id, title, status, expires, total, currency, ownerId, dealId} | HubSpot | yes | Read fresh. The webhook only names it |
| `lines` | array of {id, name, productId, quantity, price, amount} | HubSpot line items | yes | amount is the price after discount |
| `products` | array of {id, price, cost} | HubSpot product library | yes | List price and cost price |
| `people` | array of {ownerId, name, slackId, role, managerId, deputyId, awayUntil} | People tab | yes | Roles are rep, manager, finance and cfo |
| `decisions` | array | Decisions tab | yes | Earlier decisions |
| `settings` | object | Settings | yes | Limits, margins and exchange rates |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action` | free, return, stuck or ask | Next step | What happens with the quote |
| `level` | rep, manager, finance or cfo | Decisions tab | The highest approval that is needed |
| `discount and margin` | number or null | Slack and Decisions tab | Percent with one decimal. The margin is null without cost prices |
| `approvers` | array of {name, slackId} | Slack | One or two people, asked one after the other |
| `card` | text or null | Slack | What the approvers see |
| `repMessage and opsMessage` | text or null | Slack | The result for the rep or the deal desk |
| `fingerprint` | text | Decisions tab | The exact prices that were approved |
| `row` | object or null | Decisions tab | The decision |

### Example

A typed-over price and a second quote send this one to two approvers.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-14T09:00:00.000Z",
  "reason": "Competing offer from another vendor",
  "lines": [
    {
      "id": "1",
      "name": "Licence",
      "productId": "301",
      "quantity": 10.0,
      "price": 1500.0,
      "amount": 12000.0
    },
    {
      "id": "2",
      "name": "Training",
      "productId": "",
      "quantity": 1.0,
      "price": 4000.0,
      "amount": 3600.0
    }
  ],
  "settings": {
    "portalId": "123456",
    "limits": [
      10,
      20,
      30
    ],
    "limitsLarge": [
      5,
      15,
      25
    ],
    "largeDeal": 50000,
    "marginFinance": 40,
    "marginCfo": 20,
    "lineLimit": 40,
    "approvalDays": 30,
    "minReason": 15,
    "rates": {
      "USD": 1,
      "EUR": 1.1,
      "KES": 0.0077
    }
  },
  "quote": {
    "id": "9001",
    "title": "Umoja & Sons 2027",
    "status": "DRAFT",
    "expires": "2027-01-15",
    "total": 15600.0,
    "currency": "USD",
    "ownerId": "71",
    "dealId": "501"
  },
  "products": [
    {
      "id": "301",
      "price": 1600.0,
      "cost": 500.0
    }
  ],
  "people": [
    {
      "name": "Amina",
      "slackId": "U0AMINA",
      "role": "rep",
      "ownerId": "71",
      "managerId": "72",
      "deputyId": "",
... 43 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "action": "ask",
  "level": "finance",
  "discount": 22,
  "margin": null,
  "repSlackId": "U0AMINA",
  "approvers": [
    {
      "name": "Brian",
      "slackId": "U0BRIAN"
    },
    {
      "name": "Faith",
      "slackId": "U0FAITH"
    }
  ],
  "card": "Approve this discount? <https://app.hubspot.com/contacts/123456/record/0-14/9001|Umoja &amp; Sons 2027> by Amina\nList USD 20000.00, offered USD 15600.00: 22.0% off. Margin unknown.\n- The discount of 22.0% is above 15% for a large deal\n- The margin is unknown, because a cost price is missing\n- Another quote for the same deal from the last 30 days counted towards its size\n- 1 of 2 lines have no price in the product library, so the price on the quote was used\nReason from the rep: Competing offer from another vendor",
  "repMessage": "Quote <https://app.hubspot.com/contacts/123456/record/0-14/9001|Umoja &amp; Sons 2027> was approved by Brian and Faith. You can publish it. If you change a price, send it for approval again.",
  "opsMessage": null,
  "fingerprint": "USD 15600 1:10:12000|2:1:3600",
  "row": {
    "loggedAt": "2026-12-14T09:00:00.000Z",
    "quoteId": "9001",
    "dealId": "501",
    "title": "Umoja & Sons 2027",
    "owner": "Amina",
    "discount": 22,
    "margin": "",
    "netBase": 15600,
    "level": "finance",
    "outcome": "approved",
    "approvedBy": "Brian and Faith",
    "reason": "Competing offer from another vendor",
    "fingerprint": "USD 15600 1:10:12000|2:1:3600"
  }
}
```

</details>

## Set it up

1. Create a Google Sheet with the tabs People (ownerId, name, slackId, role, managerId, deputyId, awayUntil) and Decisions (loggedAt, quoteId, dealId, title, owner, discount, margin, netBase, level, outcome, approvedBy, reason, fingerprint).
2. Give each person one row. The owner ID is in HubSpot under Settings, Users. Enter one person each with the role finance and cfo.
3. Fill in the unit price and unit cost of your products in the HubSpot library.
4. Create a private app that can read and write quotes, and read line items, products and deals.
5. Create a HubSpot workflow or button that sends quoteId and reason to the webhook, with the secret header.
6. Change the limits, margins and exchange rates to match your policy. Test with a quote for a company you made up.
7. Read one test quote with associations=line_items and check that the answer lists them under the key 'line items', with a space. HubSpot's reference does not show it, and with another key every quote looks as if it had no lines.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Quote submitted | webhook | yes |
| Settings | set | no |
| Has a quote number? | if | no |
| Report a bad request | slack | yes |
| Get quote | httpRequest | yes |
| Has lines? | if | no |
| Get line items | httpRequest | yes |
| From the price list? | if | no |
| Get products | httpRequest | yes |
| Read people | googleSheets | yes |
| Read decisions | googleSheets | yes |
| Build input | code | no |
| Check discount | code (logic.js) | no |
| Next step | switch | no |
| Log without approval | googleSheets | yes |
| Tell rep to publish | slack | yes |
| Tell rep what to fix | slack | yes |
| Tell the deal desk | slack | yes |
| Mark as waiting | httpRequest | yes |
| Ask first approver | slack | yes |
| First said yes? | if | no |
| Second approver? | if | no |
| Ask second approver | slack | yes |
| Second said yes? | if | no |
| Read quote again | httpRequest | yes |
| Read lines again | httpRequest | yes |
| Compare | code | no |
| Back to draft | httpRequest | yes |
| Same prices? | if | no |
| Log approval | googleSheets | yes |
| Tell rep it is approved | slack | yes |
| Tell rep it changed | slack | yes |
| Mark as rejected | httpRequest | yes |
| Log refusal | googleSheets | yes |
| Tell rep it was refused | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `OPS_CHANNEL`, `RULES`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/sales-crm/quote-discount-approval/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin quote-discount-approval -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/quote-discount-approval` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the quote | Custom webhook | Webhooks by Zapier |
| Load prices | HubSpot CRM | Webhooks by Zapier |
| Work out the approval | HTTP to serve.py | Webhooks to serve.py |
| Choose the route | Router | Paths by Zapier |
| Ask | Slack and Webhooks | Human in the Loop |
| Check again | HubSpot CRM | Webhooks by Zapier |
| Set the status | HubSpot CRM | Webhooks by Zapier |
| Log and tell the rep | Google Sheets and Slack | Google Sheets and Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The quote changes while people decide | The approval is dropped, the quote returns to draft and the rep is told to send it again |
| Nobody answers | After 3 days the quote is rejected and the rep is told who to talk to |
| The run stops while a quote is waiting | The quote stays at pending. Set it back to draft in HubSpot and send it again |
| The same request arrives twice | The second one finds the quote waiting and stops |
| A product has no library price or cost | The approver sees that in the message. A missing cost needs at least the manager |

**Running it twice.** The status in HubSpot blocks a second request while the first is open. After that, the logged prices decide: the same prices get the same answer without asking again.

**Security and privacy.** Protect the webhook with a secret header. It accepts only a number and a reason, so a false call cannot change a price. Cost prices and margins appear in the messages to approvers, so do not post them in a shared channel. The People tab decides who can approve: let only the deal desk edit it.

**Limits.** HubSpot does not stop a rep from publishing without approval. Remove the right to publish, or use the approval tool in Sales Hub, if you need a hard lock. The discount compares prices per billing period, not the length of the contract. A discount on the whole quote is seen only when the quote total is below the sum of its lines. Tax in the total can hide it. The HubSpot v3 paths used here become unsupported in September 2027, so move to the date-based versions before then.

## Measure it

- Hours from request to answer
- Average discount per rep
- Share of quotes within the limit
- Approvals cancelled by a changed price

## Sources

- [Rework: discount governance](https://resources.rework.com/libraries/deal-closing/discount-governance). How sales teams set approval levels: 10, 20 and 30%, with lower limits for deals above 50,000 dollars.
- [Umbrex: approval thresholds](https://umbrex.com/resources/frameworks/pricing-frameworks/approval-threshold-frameworks/). Why thresholds use margin as well as discount.
- [HubSpot API: quotes](https://developers.hubspot.com/docs/api-reference/legacy/crm/objects/quotes/guide). Quote states and fields. The approved state publishes the quote.
- [HubSpot API: line items](https://developers.hubspot.com/docs/api-reference/legacy/crm/objects/line-items/guide). Line item properties and the link to products.
