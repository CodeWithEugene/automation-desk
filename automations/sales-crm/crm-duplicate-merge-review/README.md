# CRM duplicate review and merge

Finds likely duplicate HubSpot contacts, puts each pair in a review list with the evidence, and merges only the pairs that a person approved and that have not changed since.

![Flow of CRM duplicate review and merge: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** hubspot, deduplication, data-quality, google-sheets

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/crm-duplicate-merge-review/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin crm-duplicate-merge-review` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

HubSpot stops two contacts from sharing an email address. It does not notice that bob@ and robert.mwangi@ are the same buyer. Two reps then work the same person, and the history is split between two records. Merging is risky because it cannot be undone: one wrong click joins a father and son, or two billing customers, for good. So the clean-up is put off or done in a hurry.

**Who it helps:** Revenue operations, CRM administrators, Sales teams that share accounts.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody scrolls through contact lists looking for double entries | Every weekday new contacts are compared by name, phone and email, and pairs arrive with a score |
| The reviewer opens both records and compares them field by field | Each row says why the pair matches, which record should stay and which values would be lost |
| The same false match comes back every month | A pair marked keep both is never listed again |
| A wrong merge destroys data | Records are read again before the merge, conflicts block it, and the old values are saved first |

## How it works

**Trigger.** Weekdays at 05:00. Each run first carries out yesterday's decisions, then looks at contacts created in the last 7 days.

1. **Read decisions** (trigger). Reads the review list. A person has typed merge, swap or keep both, and their name.
2. **Read the records again** (fetch). Fetches both records of each approved pair, because they may have been edited, merged or deleted since.
3. **Look for lookalikes** (fetch). Searches HubSpot for the same name, the same last name at the same company, or the same phone number.
4. **Score pairs** (logic). Adds points for matching mailbox, phone, name and domain, and takes points away for signs of two people.
5. **Check approved merges** (decision). Stops a merge if anything changed, if both are billing customers, or if a record is already part of another merge today.
6. **Save a copy** (store). Writes the values of the record that will disappear to the Backup tab.
7. **Merge** (action). Merges one pair at a time and logs the new record ID, or the reason HubSpot refused.
8. **Review new pairs** (human). Adds up to 25 pairs a day to the list, highest score first. A person decides each one.
9. **Report** (action). Posts one digest with new pairs, merges, blocked pairs and pairs that have waited more than a week.

### Decision rules

- Points: same mailbox 60, same last nine phone digits 35, same name 30, same last name with a nickname or initial 20, same company domain 20.
- Against: different last names -40, different first names -30, different company domains -10. A family or a shared office phone therefore stays below the line.
- The same mailbox means equal addresses after removing a +tag, and also the dots at Gmail.
- 65 points or more is likely, which takes two strong signs. 45 to 64 is possible. Lower pairs are dropped.
- The record that stays is the one with a billing number, then the later stage, then more deals, then the older one. The reviewer can type swap.
- Two different billing numbers block a merge even if a person approved it.
- HubSpot refuses a record with more than 250 merges in total, so such pairs are blocked before the call.
- A record takes part in one merge per run. The next approved pair waits.
- If any compared field changed after the review, the pair is not merged. It is listed again with fresh evidence.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `queue` | array of {addedAt, pairKey, keepId, mergeId, fingerprint, decision, decidedBy} | Review tab | yes | Pairs without a final result |
| `results` | array of {loggedAt, pairKey, outcome} | Results tab | yes | What happened to earlier pairs |
| `records` | array of {askedId, contact} | HubSpot | yes | Approved pairs as they are now. contact is null when the record is gone |
| `candidates` | array of {contact, lookalikes} | HubSpot | yes | New contacts and similar existing ones |
| `settings` | object | Settings | yes | Score limits, batch limits, free mail domains and nicknames |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `merges` | array of {pairKey, keepId, mergeId, decidedBy, backup} | HubSpot, Backup tab and Results tab | Approved and still safe |
| `proposals` | array | Review tab | New pairs with score, evidence, warnings and values that would be lost |
| `outcomes` | array | Results tab | Pairs that are kept separate, changed or blocked |
| `waiting and notListed` | number | Digest and run history | Work left for a later run |
| `problems` | array | Slack | Decisions that cannot be read |
| `digest` | text or null | Slack | Null on a quiet day |

### Example

One approved merge, one pair kept apart and one new duplicate.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-14T05:00:00.000Z",
  "queue": [
    {
      "addedAt": "2026-12-11T05:00:00.000Z",
      "pairKey": "1001|1002",
      "keepId": "1001",
      "mergeId": "1002",
      "fingerprint": "1001: grace.auma@umoja.example / Grace Auma / +254 712 345678 / Buyer / Umoja / 77 / C-88 || 1002: g.auma@umoja.example / Grace Auma / 0712345678 / Head Buyer / Umoja / 77 /",
      "decidedBy": "Ann",
      "decision": "merge"
    },
    {
      "addedAt": "2026-12-11T05:00:00.000Z",
      "pairKey": "1003|1004",
      "keepId": "1003",
      "mergeId": "1004",
      "fingerprint": "",
      "decidedBy": "Ann",
      "decision": "keep both"
    },
    {
      "addedAt": "2026-12-02T05:00:00.000Z",
      "pairKey": "1005|1006",
      "keepId": "1005",
      "mergeId": "1006",
      "fingerprint": "",
      "decidedBy": "",
      "decision": ""
    }
  ],
  "results": [
    {
      "loggedAt": "2026-12-12T05:00:00.000Z",
      "pairKey": "1007|1008",
      "outcome": "merged"
    }
  ],
  "records": [
    {
      "askedId": "1001",
      "contact": {
        "id": "1001",
        "email": "grace.auma@umoja.example",
        "firstName": "Grace",
        "lastName": "Auma",
        "phone": "+254 712 345678",
        "company": "Umoja",
        "jobTitle": "Buyer",
        "ownerId": "77",
        "stage": "customer",
        "createdAt": "2024-02-01T08:00:00Z",
        "deals": 2,
        "optedOut": false,
        "mergeCount": 0,
        "customerId": "C-88"
      }
    },
    {
      "askedId": "1002",
      "contact": {
        "id": "1002",
        "email": "g.auma@umoja.example",
        "firstName": "Grace",
        "lastName": "Auma",
        "phone": "0712345678",
        "company": "Umoja",
        "jobTitle": "Head Buyer",
        "ownerId": "77",
        "stage": "lead",
... 121 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "merges": [
    {
      "pairKey": "1001|1002",
      "keepId": "1001",
      "mergeId": "1002",
      "decidedBy": "Ann",
      "backup": "email: g.auma@umoja.example\nname: Grace Auma\nphone: 0712345678\njob title: Head Buyer\ncompany: Umoja\nowner: 77\ncustomer number: \nstage: lead\nopted out: false\ncreated: 2026-03-01T08:00:00Z"
    }
  ],
  "outcomes": [
    {
      "loggedAt": "2026-12-14T05:00:00.000Z",
      "pairKey": "1003|1004",
      "outcome": "kept separate",
      "keepId": "1003",
      "mergeId": "1004",
      "decidedBy": "Ann",
      "detail": ""
    }
  ],
  "proposals": [
    {
      "addedAt": "2026-12-14T05:00:00.000Z",
      "pairKey": "1500|2001",
      "confidence": "likely",
      "score": 75,
      "keepId": "1500",
      "mergeId": "2001",
      "keep": "Robert Mwangi <robert.mwangi@jenga.example>",
      "merge": "Bob Mwangi <bob@jenga.example>",
      "evidence": "same phone number (+35), same last name and a matching short first name (+20), same company domain (+20)",
      "warnings": "they have different owners; Robert Mwangi <robert.mwangi@jenga.example> opted out of email, so check consent after the merge",
      "lost": "name: Bob Mwangi; phone: 0722 111222; company: Jenga; owner: 81",
      "keepLink": "https://app.hubspot.com/contacts/123456/record/0-1/1500",
      "mergeLink": "https://app.hubspot.com/contacts/123456/record/0-1/2001",
      "fingerprint": "1500: robert.mwangi@jenga.example / Robert Mwangi / +254722111222 / CTO / Jenga Ltd / 77 /  || 2001: bob@jenga.example / Bob Mwangi / 0722 111222 /  / Jenga / 81 /",
      "decision": "",
      "decidedBy": ""
    }
  ],
  "notListed": 0,
  "waiting": 0,
  "problems": [],
  "digest": "Duplicate contacts\n- 1 new pair to review, 1 likely\n    Bob Mwangi &lt;bob@jenga.example&gt; into Robert Mwangi &lt;robert.mwangi@jenga.example&gt;: same phone number (+35), same last name and a matching short first name (+20), same company domain (+20)\n- 1 approved merge running now\n- 1 pair has waited more than 7 days for a decision"
}
```

</details>

## Set it up

1. Check that contacts in your HubSpot account have the property hs_email_optout under Settings, Properties. The flow reads it to respect people who opted out of email.
2. Create a Google Sheet with three tabs. Review: addedAt, pairKey, confidence, score, keepId, mergeId, keep, merge, evidence, warnings, lost, keepLink, mergeLink, fingerprint, decision, decidedBy. Results: loggedAt, pairKey, outcome, keepId, mergeId, decidedBy, detail. Backup: loggedAt, pairKey, mergeId, values.
3. Add a dropdown with merge, swap and keep both to the decision column, and protect the other columns.
4. In HubSpot create a contact text property customer_number, or put the name of your billing ID property in its place.
5. Create a private app that can read and write contacts, and connect HubSpot, Google Sheets and Slack.
6. Fill in the sheet ID, portal ID and channel. For the first week set maxMerges to 1 and check each result in HubSpot.
7. Check two HubSpot internal names on a test contact, because HubSpot's developer documentation does not spell them out. A search on hs_searchable_calculated_phone_number with * and the last nine digits must find it, and after a test merge hs_merged_object_ids must list the old IDs separated by semicolons.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every weekday | scheduleTrigger | no |
| Settings | set | no |
| Read review list | googleSheets | yes |
| Read results | googleSheets | yes |
| Wait for both tabs | merge | no |
| Find open pairs | code | no |
| Merges approved? | if | no |
| One item per record | splitOut | no |
| Read record again | httpRequest | yes |
| Records checked | code | no |
| Find new contacts | httpRequest | yes |
| Plan searches | code | no |
| Anyone to compare? | if | no |
| One item per new contact | splitOut | no |
| Search for lookalikes | httpRequest | yes |
| Build input | code | no |
| Judge pairs | code (logic.js) | no |
| Approved merges | code | no |
| Save a copy first | googleSheets | yes |
| Merge contacts | httpRequest | yes |
| Log merge | googleSheets | yes |
| Merge failed? | if | no |
| Report failed merge | slack | yes |
| New pairs | code | no |
| Add to review list | googleSheets | yes |
| Closed pairs | code | no |
| Log outcomes | googleSheets | yes |
| Anything to report? | if | no |
| Post digest | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `LOOK_BACK_DAYS`, `RULES`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/sales-crm/crm-duplicate-merge-review/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin crm-duplicate-merge-review -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/crm-duplicate-merge-review` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read decisions | Scheduler and Google Sheets | Schedule by Zapier and Google Sheets |
| Read the records again | HubSpot CRM | HubSpot |
| Look for lookalikes | HubSpot CRM | Webhooks by Zapier |
| Score pairs | HTTP to serve.py | Webhooks to serve.py |
| Check approved merges | HTTP to serve.py | Webhooks to serve.py |
| Save a copy | Google Sheets | Google Sheets |
| Merge | HubSpot CRM | Webhooks by Zapier |
| Review new pairs | Google Sheets | Google Sheets |
| Report | Slack | Slack |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| HubSpot refuses a merge | The pair is logged as failed with HubSpot's message, Slack is told, and the pair can be listed again if it is found again |
| The run stops between a merge and its log entry | The next run reads both IDs, finds one surviving record and closes the pair as changed |
| A reviewer types something else | The digest names the row. Nothing is merged |
| More than 100 contacts are created in 7 days | Only the newest 100 are compared in each run. Raise the limit to 200, or run more often after a large import |
| Two people share a name and a company | The pair is listed as possible with 50 points. The reviewer types keep both and it stays away |

**Running it twice.** Each pair has a key made of both record IDs. It is listed once and acted on once, because every result is logged against the key. HubSpot gives the merged record a new ID in most accounts, so later pairs with it count as new.

**Security and privacy.** The sheet holds names, email addresses and phone numbers, so share it only with reviewers. Clear the Backup tab on your normal retention schedule, and when a person asks to be deleted.

**Limits.** Compares new contacts with the whole database, but not old contacts with each other. Start with HubSpot's own duplicate tool for the backlog. Names are compared as written, so accents and different scripts do not match. The nickname list is short and English. Phone matching assumes at least nine digits. The HubSpot v3 paths used here become unsupported in September 2027, so move to the date-based versions before then.

## Measure it

- Pairs decided per week
- Share of likely pairs that reviewers merge
- Days from listing to decision
- Merges blocked or changed

## Sources

- [HubSpot: deduplicate records](https://knowledge.hubspot.com/records/deduplication-of-records). How it is done today. Only an equal email address is caught on its own, the rest is reviewed by hand.
- [HubSpot: merge records](https://knowledge.hubspot.com/records/merge-records). A merge cannot be undone, the limit of 250 merges, and which values survive.
- [HubSpot API: contacts](https://developers.hubspot.com/docs/api-reference/legacy/crm/objects/contacts/guide). The merge request, the new record ID and how a merged ID resolves to the surviving record.
- [HubSpot API: search](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm). Filter groups, wildcards and phone numbers without the country code.
