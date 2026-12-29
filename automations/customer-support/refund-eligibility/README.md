# Refund eligibility check with the evidence and the exact amount

Compares a refund request with the order, delivery, policy, refund history and open disputes, then gives a person one question with the amount already worked out by Shopify.

![Flow of Refund eligibility check with the evidence and the exact amount: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** refunds, shopify, zendesk, approval, fraud-checks

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/refund-eligibility/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin refund-eligibility` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

To answer one refund request, an agent opens the ticket, the order, the tracking page and the policy, and works out the amount by hand. Under pressure steps get skipped. A refund goes out while the bank is already returning the same money, a request made in time is refused because the reply came late, or somebody with a stranger's order number learns what they bought.

**Who it helps:** Online shops, Support teams that handle refunds, Payments and risk teams.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Agents compare dates and policy pages by hand | Each item is checked against its own rule, counted from the delivery to the day the customer asked |
| The amount is a guess once discounts, tax and shipping are involved | Shopify calculates the amount and the same figures are used for the refund |
| A manager approves everything or nothing | Clear requests go to an agent and doubtful ones to a lead with the reason for the doubt |
| Refunds are paid on top of a chargeback | An open or lost dispute stops the refund, also when it appears during the approval |

## How it works

**Trigger.** A Zendesk trigger posts ticket_id when a ticket with the refund form arrives, when the customer answers a question, or when the warehouse adds the tag item-returned.

1. **Read the request** (trigger). Loads the ticket and looks for photos. Reads order number, reason and items from the form.
2. **Check the log** (decision). A ticket that was refunded before is logged as a repeat and nothing else happens.
3. **Collect evidence** (fetch). Finds the order, its parcels and disputes, all orders with the same email address, and the policy table.
4. **Ask Shopify for the amount** (fetch). Uses suggestedRefund, so discounts, tax, shipping and split payments are right.
5. **Apply the policy** (logic). Checks each item and collects facts and doubts.
6. **Get a decision** (human). An agent confirms clear requests. A lead decides on large, late or unusual ones.
7. **Refund** (action). Reads the order again, then creates the refund with a key that Shopify accepts only once.
8. **Close the loop** (action). Logs the result, adds a private note with a reply to send, and tags the ticket.
9. **Warn payments** (action). Reports disputes, failed refunds and orders that changed during the wait.

### Decision rules

- Days are counted from delivery to the day the customer asked, not to the day somebody answers.
- For a change of mind the window comes from the policy table, and final sale items are declined. A damaged or wrong item has 30 days and needs a photo, also when it was final sale.
- A parcel that did not arrive counts as lost 14 days after shipping. If the carrier reports delivery, a lead decides.
- If the ticket's email address differs from the order's, the reply says only that no match was found.
- A dispute that needs a response, is under review, was lost or was accepted stops the refund.
- A change of mind is paid after the item is back, unless the refund is 10.00 or less.
- A lead decides above 50.00, after more than 3 refunds in 90 days, when more than half of the money from 3 or more orders was refunded, or when only some of the items qualify.
- Habits never decline a request. They only change who looks at it.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `ticket` | {id, email, reason, createdAt, returned} | Zendesk | yes | reason is changed_mind, damaged, wrong_item or not_received |
| `orderName and photos` | text and number | Zendesk form and attachments | yes | Only images sent by the customer count |
| `order` | {id, name, email, currency, cancelledAt, refundedCents, disputes} or null | Shopify | yes |  |
| `items and unknown` | arrays | Shopify and the form | yes | Requested items with quantity, refundable quantity, shipping and delivery dates. unknown lists SKUs that are not in the order |
| `quote` | {amountCents, transactions} or null | Shopify suggestedRefund | yes | Null when the request cannot be priced |
| `history` | array of {name, totalCents, refundedCents, refundedAt} | Shopify | yes | Last 50 orders with the same email address |
| `policy` | array of {productType, windowDays, finalSale} | Google Sheet | yes | The row named default covers all other types |
| `previous and problem` | object or null and text or null | Decision log and Shopify | no |  |
| `settings` | object | Settings | yes | Limits in cents and days, described in the rules below |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `outcome` | agent, lead, return_first, ask, wait, decline, dispute, manual or done | Routing |  |
| `route` | number from 0 to 3 | Switch node |  |
| `amountCents` | number | Slack approval and log | Zero unless the request is payable |
| `facts and doubts` | arrays of text | Slack, private note and log |  |
| `summary and reply` | text | Private note | The agent sends the reply |
| `idempotencyKey` | text | Shopify | Built from the ticket, the order and the amount refunded so far |

### Example

damaged mug with a photo: agent may release 29.00 EUR.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-10T10:00:00.000Z",
  "photos": 1,
  "orderName": "#1001",
  "ticket": {
    "id": 5201,
    "email": "ada@example.com",
    "reason": "damaged",
    "createdAt": "2026-03-10T09:00:00Z",
    "returned": false
  },
  "previous": null,
  "problem": null,
  "order": {
    "id": "gid://shopify/Order/450789469",
    "name": "#1001",
    "email": "Ada@example.com",
    "currency": "EUR",
    "cancelledAt": null,
    "refundedCents": 0,
    "disputes": []
  },
  "items": [
    {
      "id": "gid://shopify/LineItem/2",
      "sku": "MUG-02",
      "title": "Blue mug",
      "productType": "Kitchen",
      "refundableQuantity": 1,
      "shippedAt": "2026-02-26T08:00:00Z",
      "deliveredAt": "2026-03-01T12:00:00Z",
      "quantity": 1
    }
  ],
  "unknown": [],
  "quote": {
    "amountCents": 2900,
    "transactions": [
      {
        "gateway": "shopify_payments",
        "amount": "29.0",
        "parentId": "gid://shopify/OrderTransaction/9001"
      }
    ]
  },
  "history": [
    {
      "name": "#1001",
      "totalCents": 6400,
      "refundedCents": 0,
      "refundedAt": []
    },
    {
      "name": "#0950",
      "totalCents": 4000,
      "refundedCents": 4000,
      "refundedAt": [
        "2025-12-20T10:00:00Z"
      ]
    }
  ],
  "policy": [
    {
      "productType": "default",
      "windowDays": 30,
      "finalSale": false
    },
    {
      "productType": "Food",
      "windowDays": 0,
... 12 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "route": 0,
  "outcome": "agent",
  "amountCents": 2900,
  "facts": [
    "Blue mug x1: asked 8 days after delivery, the limit is 30"
  ],
  "doubts": [],
  "reply": "We have refunded 29.00 EUR to your original payment method. Your bank may need a few days to show it.",
  "summary": "Refund request in ticket 5201, order #1001 (arrived damaged). Within policy: refund 29.00 EUR.\n- Blue mug x1: asked 8 days after delivery, the limit is 30",
  "idempotencyKey": "refund-5201-450789469-0"
}
```

</details>

## Set it up

1. In Zendesk create a form with fields for order number, reason and items. Put the field IDs in Settings. The reason tags must be changed_mind, damaged, wrong_item and not_received.
2. Create a Google Sheet with two tabs. Policy: productType, windowDays, finalSale (yes or no), with a row named default. Decisions: loggedAt, ticketId, orderName, status, amount, doubts, detail.
3. Create a Shopify app token. In n8n store it as Header Auth with the name X-Shopify-Access-Token. Python and Rust read SHOPIFY_ACCESS_TOKEN.
4. Connect Zendesk, Google Sheets and Slack. For Python and Rust, ZENDESK_EMAIL_TOKEN is the agent address followed by /token.
5. Set the limits in cents to match your policy. Test with a Shopify development store and a test order before you connect the real one.
6. Add a Zendesk trigger that posts {"ticket_id": "{{ticket.id}}"} to the webhook.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Refund requested | webhook | yes |
| Settings | set | no |
| Fetch ticket | httpRequest | yes |
| Fetch comments | httpRequest | yes |
| Read form | code | no |
| Read refund log | googleSheets | yes |
| Check history | code | no |
| Look up the order? | if | no |
| Find order | httpRequest | yes |
| Match items | code | no |
| Can it be priced? | if | no |
| Ask Shopify for the amount | httpRequest | yes |
| Find other orders | httpRequest | yes |
| Read policy | googleSheets | yes |
| Wait for evidence | merge | no |
| Build input | code | no |
| Refund policy | code (logic.js) | no |
| Route | switch | no |
| Log repeat | googleSheets | yes |
| Ask support agent | slack | yes |
| Ask support lead | slack | yes |
| Approved? | if | no |
| Look at order again | httpRequest | yes |
| Still the same? | if | no |
| Create refund | httpRequest | yes |
| Hold changed order | code | no |
| Settle outcome | code | no |
| Log decision | googleSheets | yes |
| Add private note | httpRequest | yes |
| Tag ticket | httpRequest | yes |
| Payments team needed? | if | no |
| Tell payments team | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SHOPIFY_ACCESS_TOKEN`, `SLACK_BOT_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_EMAIL_TOKEN` in the environment.
Optional settings: `AGENT_CHANNEL`, `AGENT_LIMIT_CENTS`, `CLAIM_DAYS`, `ITEMS_FIELD`, `KEEP_ITEM_CENTS`, `LEAD_CHANNEL`, `LOST_AFTER_DAYS`, `MAX_REFUNDS_IN_90_DAYS`, `MAX_REFUND_SHARE_PCT`, `ORDER_FIELD`, `PAYMENTS_CHANNEL`, `REASON_FIELD`, `RETURNED_TAG`, `SHEET_ID`, `SHOPIFY_URL`, `ZENDESK_URL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/refund-eligibility/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin refund-eligibility -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/refund-eligibility` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read the request | Zendesk | Zendesk |
| Check the log | Google Sheets and Router | Google Sheets and Paths |
| Collect evidence | Shopify and HTTP | Shopify and Webhooks by Zapier |
| Ask Shopify for the amount | HTTP | Webhooks by Zapier |
| Apply the policy | HTTP to serve.py | Webhooks to serve.py |
| Get a decision | Slack | Slack |
| Refund | HTTP | Webhooks by Zapier |
| Close the loop | Google Sheets and Zendesk | Google Sheets and Zendesk |
| Warn payments | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Shopify is slow or limits requests | Reads are tried three times. If Shopify still answers with an error, the note asks the agent to check by hand |
| Nobody answers the approval | After 1 day for agents or 2 days for leads the ticket is tagged refund-not_approved, with a note. Watch that tag in a view |
| The refund is created but the log write fails | A second run sees a different refunded amount or uses the same key, so Shopify does not pay the first refund twice. The log row has to be added by hand |
| The carrier never reports delivery | The time limit cannot be checked and a lead decides |
| The customer types the SKU wrong | The reply asks which items are meant |

**Running it twice.** The log is read first. The Shopify key holds ticket, order and amount refunded so far, so a repeated request cannot pay twice. The order is read again after the approval, and any new refund or dispute stops the payment.

**Security and privacy.** The flow can move money, so give the Shopify token only read_orders, read_customers and write_orders, and limit who can post in the two approval channels. Use a header secret on the webhook. No card data is read. Order details go only into private notes and Slack.

**Limits.** Works for one shop and orders from the last 60 days unless Shopify grants read_all_orders. It does not restock items, create return labels or refund duties. It pays shipping back only when the shop is at fault, but EU rules on withdrawal can require more. Have a lawyer check the policy table and replies for the countries you sell to.

## Measure it

- Time from request to decision
- Share of requests an agent could close without a lead
- Refunds that were followed by a dispute
- Declined requests that were reopened

## Sources

- [Shopify: refundCreate](https://shopify.dev/docs/api/admin-graphql/latest/mutations/refundCreate). Input fields, user errors, and the idempotency key that is required since version 2026-07.
- [Shopify: SuggestedRefund](https://shopify.dev/docs/api/admin-graphql/latest/objects/SuggestedRefund). Amount and transactions worked out by Shopify.
- [Shopify: DisputeStatus](https://shopify.dev/docs/api/admin-graphql/latest/enums/DisputeStatus). The status values used to stop a refund.
- [Stripe: refund abuse](https://stripe.com/resources/more/refund-abuse). Suggests a review after more than three claims in 90 days or above a set share of purchases.
- [Shopify: serial returns and refunds](https://www.shopify.com/retail/serial-returns-refunds). How shops spot repeated or false claims today.
- [Your Europe: returns](https://europa.eu/youreurope/citizens/consumers/shopping/returns/index_en.htm). The 14 day right of withdrawal and its exceptions.
