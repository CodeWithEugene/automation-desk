# WhatsApp order status answers with a safe handover

Answers "where is my order" on WhatsApp from Shopify, only to the phone on the order, and hands late parcels and everything else to a person with a ticket.

![Flow of WhatsApp order status answers with a safe handover: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Customer support](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** whatsapp, shopify, zendesk, order-status, ecommerce

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/customer-support/whatsapp-order-status/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin whatsapp-order-status` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Customers ask where their parcel is on WhatsApp, often outside working hours. Agents look up the order and paste a tracking link. Simple bots answer anybody who types an order number, repeat themselves when Meta redelivers a webhook, and keep saying "on its way" about a parcel that stopped moving.

**Who it helps:** Small and mid-size online shops, Support teams with a WhatsApp number.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| An agent looks up each order by hand | The reply is built from the order and its fulfilments in seconds |
| A bot reveals an order to whoever knows the number | An order is shown only when its phone matches the sender |
| Late parcels are reported as on their way | An expired estimate or a silent parcel opens a ticket |
| Redelivered webhooks send the same answer twice | Each message ID is handled once |

## How it works

**Trigger.** The WhatsApp Cloud API messages webhook.

1. **Receive the message** (trigger). Answers Meta at once. A failed delivery receipt warns the team.
2. **Drop repeats** (decision). A message ID already in the log ends the run.
3. **Find orders** (fetch). One Shopify query, by the number in the text and by the sender's phone.
4. **Choose the answer** (logic). Checks ownership, delivery state, the reply window and the hourly limit.
5. **Reply** (action). Free text inside 24 hours, an approved template after it.
6. **Hand over** (human). Opens a ticket with what the customer wrote and what was answered.
7. **Record** (store). Logs the message, and the opt-out when asked.

### Decision rules

- A message that is only STOP or UNSUBSCRIBE is recorded as an opt-out.
- Five replies to one number within an hour is the limit. Later messages get no answer.
- Anything but text, and words such as refund, cancel, address, damaged or missing, go to a person.
- A message with no order number and no status word goes to a person.
- An order is shown only if the last 9 digits of its phone equal the sender's. A wrong number and someone else's order get the same answer.
- Without a number: one open order is used; several are listed for the customer to choose; with none open the newest is used.
- Cancelled and delivered orders are reported as such.
- Not shipped after 3 days goes to a person.
- A parcel more than 24 hours past its estimate, or over 4 days in transit with no estimate, goes to a person.
- After 24 hours only a status can be sent, as a template. A question that cannot be sent goes to a person.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `message` | {id, from, type, text, at} | WhatsApp webhook | yes |  |
| `history` | array of {from, at, outcome} | Messages tab | yes | Used for the hourly limit |
| `orders` | array of {name, createdAt, cancelledAt, phones, shipments} | Shopify Admin GraphQL | yes |  |
| `settings` | object | Settings | yes |  |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `action` | reply, ask, handoff, optout or quiet | Log |  |
| `channel` | text, template or none | WhatsApp |  |
| `reply` | text | Customer |  |
| `escalate` | boolean | Zendesk and Slack |  |

### Example

parcel on its way.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:30.000Z",
  "message": {
    "id": "wamid.A1",
    "from": "447700900123",
    "type": "text",
    "text": "Where is my order 1042?",
    "at": "2026-12-29T09:00:00.000Z"
  },
  "history": [
    {
      "from": "447700900123",
      "at": "2026-12-20T09:00:00.000Z",
      "outcome": "reply"
    }
  ],
  "orders": [
    {
      "name": "#1042",
      "createdAt": "2026-12-26T10:00:00Z",
      "cancelledAt": null,
      "phones": [
        "07700 900123"
      ],
      "shipments": [
        {
          "company": "DPD",
          "number": "TRK1042",
          "url": "https://example.com/t/TRK1042",
          "estimatedDeliveryAt": "2026-12-30T17:00:00Z",
          "inTransitAt": "2026-12-28T08:00:00Z",
          "deliveredAt": null
        }
      ]
    }
  ],
  "settings": {
    "maxRepliesPerHour": 5,
    "staleTransitDays": 4,
    "dispatchDays": 3,
    "windowHours": 24
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "action": "reply",
  "channel": "text",
  "reply": "Order #1042: it is on its way, expected 2026-12-30. Tracking: DPD TRK1042 https://example.com/t/TRK1042.",
  "reason": "in transit",
  "escalate": false,
  "order": "#1042",
  "status": "it is on its way, expected 2026-12-30. Tracking: DPD TRK1042 https://example.com/t/TRK1042."
}
```

</details>

## Set it up

1. Create a Google Sheet with tabs Messages (messageId, from, at, outcome, order, reason) and OptOuts (from, at).
2. Create and get approval for a utility template named order_status_update with two body variables.
3. Point the Meta app's messages webhook at the workflow, behind a proxy that checks the signature.
4. Set the phone number ID, shop URL, Zendesk URL and Slack channel in Settings.

### n8n

The workflow has 21 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| WhatsApp message | webhook | yes |
| Settings | set | no |
| Read message | code | no |
| Customer message? | if | no |
| Failed receipt? | if | no |
| Warn failed delivery | slack | yes |
| Read message log | googleSheets | yes |
| Check history | code | no |
| New message? | if | no |
| Find orders | httpRequest | yes |
| Build input | code | no |
| Decide the answer | code (logic.js) | no |
| How to answer | switch | no |
| Send WhatsApp reply | httpRequest | yes |
| Send WhatsApp template | httpRequest | yes |
| Needs a person? | if | no |
| Open handover ticket | httpRequest | yes |
| Alert support team | slack | yes |
| Asked to stop? | if | no |
| Record opt-out | googleSheets | yes |
| Log message | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SHOPIFY_TOKEN`, `SLACK_BOT_TOKEN`, `WHATSAPP_TOKEN`, `ZENDESK_API_TOKEN`, `ZENDESK_USER` in the environment.
Optional settings: `DISPATCH_DAYS`, `MAX_REPLIES_PER_HOUR`, `PHONE_NUMBER_ID`, `SHEET_ID`, `SHOP_URL`, `STALE_TRANSIT_DAYS`, `SUPPORT_CHANNEL`, `WINDOW_HOURS`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/customer-support/whatsapp-order-status/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin whatsapp-order-status -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/whatsapp-order-status` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the message | WhatsApp webhook | Catch Hook |
| Drop repeats | Google Sheets and Filter | Google Sheets and Filter |
| Find orders | Shopify | Shopify |
| Choose the answer | HTTP to serve.py | Webhooks to serve.py |
| Reply | WhatsApp Business Cloud | WhatsApp Business |
| Hand over | Zendesk, Slack | Zendesk, Slack |
| Record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Meta redelivers a webhook | The logged message ID ends the run |
| Shopify or WhatsApp is unreachable | The run fails before the message is logged. Meta does not resend once it has had a 200, so watch failed executions |
| Two copies arrive within the same second | Both can pass the log check. Use a database with a unique key if that matters |
| The customer writes in another language | The status words are English. Unmatched messages go to a person |

**Running it twice.** The message ID is logged after the reply. A repeat delivery stops before any lookup or message.

**Security and privacy.** Verify Meta's X-Hub-Signature-256 header in a proxy in front of the webhook; this workflow does not. Without that check anyone who finds the URL can send a forged message with another customer's number. Customer text is never used as anything but search terms (digits only) and ticket text.

**Limits.** English keywords only. Phone matching by 9 digits can collide across countries. Shopify protected customer data access is needed for phones and tracking.

## Measure it

- Share of messages answered without a ticket
- Handovers for late parcels
- Time to first answer

## Sources

- [WhatsApp Cloud API: send messages](https://developers.facebook.com/docs/whatsapp/cloud-api/guides/send-messages). Endpoint and the 24 hour customer service window.
- [WhatsApp template overview](https://developers.facebook.com/documentation/business-messaging/whatsapp/templates/overview). Template send payload.
- [WhatsApp webhook payload examples](https://developers.facebook.com/docs/whatsapp/cloud-api/webhooks/payload-examples). Inbound message fields.
- [Meta webhooks getting started](https://developers.facebook.com/docs/graph-api/webhooks/getting-started). Signature header, retries and duplicates.
- [Shopify Fulfillment object](https://shopify.dev/docs/api/admin-graphql/latest/objects/Fulfillment). Estimate, transit and delivery times.
- [n8n template: AI-powered WhatsApp support for Shopify](https://n8n.io/workflows/8323). An agent-style approach to the same questions.
