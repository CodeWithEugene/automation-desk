# CRM field hygiene

Cleans the contact and company fields that changed today, asks people about the doubtful ones, and notices when another tool undoes its work.

![Flow of CRM field hygiene: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Sales and CRM](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** data-quality, hubspot, crm, postgres, revops

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/sales-crm/crm-field-hygiene/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin crm-field-hygiene` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

The same country is spelled five ways, phone numbers cannot be dialled from another country, and web domains hold whole links. Lists, routing and duplicate checks then miss records. A one-off clean-up lasts a few weeks, because imports, forms and other tools keep adding bad values. Blind automatic fixes are worse: they guess, they overwrite somebody's edit, and they fight with integrations that write the old value back.

**Who it helps:** Revenue operations, CRM administrators, Sales managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Somebody exports and cleans the CRM twice a year | Every record is checked on the night after it changes |
| A script guesses the country code of a phone number | A number is changed only when its country and length are certain. The rest are questions |
| A wrong rule rewrites thousands of records before anybody notices | More than 100 changes, or more than half of one field, wait for a person |
| Two tools change a field back and forth for months | The second reversal is noticed, left alone and reported with the source from the property history |

## How it works

**Trigger.** Every night at 02:00.

1. **Find changed records** (trigger). Reads contacts and companies changed since the last successful run, oldest first.
2. **Load rules and memory** (fetch). Reads the country table, owners, earlier fixes and known problems.
3. **Check every field** (logic). Separates certain fixes, questions for a person and fields that were changed back.
4. **Hold unusual nights** (decision). Counts the changes per field and stops when there are too many.
5. **Ask the CRM admin** (human). Shows examples of each change. No, or no answer in 18 hours, discards the night's fixes.
6. **Write the safe fixes** (action). Reads the fields again, saves the old values, then writes only the fields that nobody touched.
7. **Ask people about the rest** (action). Sends each owner one message with links to their records.
8. **Report the tool that undoes fixes** (action). Reads the property history and names the source of the last change.
9. **Remember** (store). Saves new problems, clears solved ones and moves the start of the next run.

### Decision rules

- Country: changed to the name in the table when the spelling is listed. Otherwise it is a question.
- Phone: a number with + or 00 must match a listed country code and length. A local number needs a known country. Extensions and letters are questions.
- Domain: reduced to the host name. Free mail domains, and two companies with one domain in the same batch, are questions.
- Email: only spaces are removed. Known typing mistakes such as gmial.com are questions, because the address may belong to somebody else.
- Names: only spaces are fixed. Capitals are a question, because LEE may be an abbreviation.
- Required fields depend on the lifecycle stage. A lead may be incomplete, a customer may not.
- The night is held above 100 fixes, or when more than 50% of a field with at least 20 values would change.
- A field that returned to its old value within 30 days of our fix is not fixed again.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `records` | array of {kind, id, ownerId, stage, values} | HubSpot | yes | Up to 200 contacts and 200 companies changed since the last run |
| `countries` | array of {name, names, dial, trunk, min, max} | Countries tab | yes | One row per country you sell to, with its spellings and phone lengths |
| `earlier` | array of {kind, id, field, from, to, on} | Postgres | yes | The newest fix of each field |
| `known` | array of {kind, id, field, issue} | Postgres | yes | Problems already reported |
| `owners` | array of {id, name} | HubSpot | yes |  |
| `rules` | object | Settings | yes | Required fields by lifecycle stage, limits and typing mistakes |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `fixes` | array of {kind, id, field, from, to, rule} | HubSpot and Postgres | With the old value for undo |
| `conflicts` | array | Slack | Fields that somebody or something changed back |
| `messages` | array | Slack | One per owner |
| `newIssues` | array | Postgres | So each problem is mentioned once |
| `solved` | array | Postgres | Problems that are gone |
| `hold` | text or null | CRM administrator | The question when too much would change |

### Example

Six safe fixes, questions for three people, and one field another tool undoes.

<details><summary>Input</summary>

```json
{
  "now": "2026-04-14T02:00:00.000Z",
  "until": "2026-04-14T01:55:00.000Z",
  "records": [
    {
      "kind": "contacts",
      "id": "1101",
      "ownerId": "101",
      "stage": "customer",
      "values": {
        "firstname": " Grace ",
        "lastname": "ACHIENG",
        "email": "grace@umoja.example.com",
        "phone": "0712 345 678",
        "country": "kenya"
      }
    },
    {
      "kind": "contacts",
      "id": "1102",
      "ownerId": "101",
      "stage": "lead",
      "values": {
        "firstname": "Tom",
        "lastname": "Okello",
        "email": "tom@gmial.com",
        "phone": "+256 (0) 772 123 456",
        "country": "Uganda"
      }
    },
    {
      "kind": "contacts",
      "id": "1103",
      "ownerId": "999",
      "stage": "lead",
      "values": {
        "firstname": "Lea",
        "lastname": "",
        "email": "lea@example.com",
        "phone": "12345",
        "country": "Atlantis"
      }
    },
    {
      "kind": "contacts",
      "id": "1104",
      "ownerId": "102",
      "stage": "lead",
      "values": {
        "firstname": "Sam",
        "lastname": "Mwangi",
        "email": "sam@example.com",
        "phone": "+254733000111",
        "country": "KE"
      }
    },
    {
      "kind": "companies",
      "id": "2101",
      "ownerId": "102",
      "stage": "lead",
      "values": {
        "name": "Umoja  Foods",
        "domain": "https://www.umoja.example.com/shop",
        "phone": "",
        "country": "Kenya"
      }
    },
    {
      "kind": "companies",
... 132 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "fixes": [
    {
      "kind": "contacts",
      "id": "1101",
      "field": "firstname",
      "from": " Grace ",
      "to": "Grace",
      "rule": "extra spaces"
    },
    {
      "kind": "contacts",
      "id": "1101",
      "field": "phone",
      "from": "0712 345 678",
      "to": "+254712345678",
      "rule": "country code of Kenya"
    },
    {
      "kind": "contacts",
      "id": "1101",
      "field": "country",
      "from": "kenya",
      "to": "Kenya",
      "rule": "one spelling for each country"
    },
    {
      "kind": "contacts",
      "id": "1102",
      "field": "phone",
      "from": "+256 (0) 772 123 456",
      "to": "+256772123456",
      "rule": "international format"
    },
    {
      "kind": "companies",
      "id": "2101",
      "field": "name",
      "from": "Umoja  Foods",
      "to": "Umoja Foods",
      "rule": "extra spaces"
    },
    {
      "kind": "companies",
      "id": "2101",
      "field": "domain",
      "from": "https://www.umoja.example.com/shop",
      "to": "umoja.example.com",
      "rule": "domain only"
    }
... 72 more lines in cases.json
```

</details>

## Set it up

1. Create the tables: hygiene_runs (until timestamptz, records int, fixes int, held boolean, conflicts int), hygiene_fixes (kind text, record_id text, field text, old_value text, new_value text, rule text, changed_at timestamptz), hygiene_issues (kind text, record_id text, field text, issue text, PRIMARY KEY (kind, record_id, field, issue)).
2. Create a Google Sheet with a Countries tab: name, code, variants, dial, trunk, min, max. Variants are separated by commas. Trunk is the leading digit dropped abroad, and min and max count the digits after the country code. Format trunk as plain text.
3. Turn off automatic phone formatting in HubSpot, or accept its format as the standard and leave phone out of the checks.
4. Connect HubSpot, Google Sheets, Postgres and Slack. Enter the portal ID, sheet ID, channels and required fields in Settings.
5. Run it by hand on a quiet day first. The first night often goes on hold, which is a good time to read the examples.

### n8n

The workflow has 35 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every night | scheduleTrigger | no |
| Settings | set | no |
| Read last run | postgres | yes |
| Choose window | code | no |
| Find changed contacts | httpRequest | yes |
| Find changed companies | httpRequest | yes |
| Wait for records | merge | no |
| Record list | code | no |
| Read country table | googleSheets | yes |
| List owners | httpRequest | yes |
| Read earlier fixes | postgres | yes |
| Read known issues | postgres | yes |
| Wait for rules | merge | no |
| Build input | code | no |
| Check every field | code (logic.js) | no |
| How to fix | switch | no |
| Ask the CRM admin | slack | yes |
| Write them? | if | no |
| One item per batch | code | no |
| Read current values | httpRequest | yes |
| Keep what is unchanged | code | no |
| Record the fixes | postgres | yes |
| One item per write | code | no |
| Write the fixes | httpRequest | yes |
| One item per owner | splitOut | no |
| Tell record owners | slack | yes |
| One item per conflict | splitOut | no |
| Read who changed it back | httpRequest | yes |
| Describe conflicts | code | no |
| Report conflicts | slack | yes |
| Wait for all work | merge | no |
| Run result | code | no |
| Save new issues | postgres | yes |
| Clear solved issues | postgres | yes |
| Save run | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `HUBSPOT_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ADMIN_CHANNEL`, `CHANNEL`, `RULES`, `SHEET_ID`.

```bash
python3 automations/sales-crm/crm-field-hygiene/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin crm-field-hygiene -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/crm-field-hygiene` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Find changed records | Scheduler and HubSpot | Schedule and HubSpot |
| Load rules and memory | Google Sheets and Postgres | Google Sheets and Postgres |
| Check every field | HTTP to serve.py | Webhooks to serve.py |
| Hold unusual nights | Router | Paths |
| Ask the CRM admin | Slack | Slack |
| Write the safe fixes | HubSpot batch update | Webhooks by Zapier |
| Ask people about the rest | Slack | Slack |
| Report the tool that undoes fixes | HubSpot and Slack | Webhooks and Slack |
| Remember | Postgres | Postgres |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Somebody edits a record while the run waits for approval | Fields are read again just before writing. A changed value is left alone |
| HubSpot refuses a batch | The run stops before it saves its position, so the next run checks the same records. The fixes table then lists a change that was not written, and the next night sees it as changed back |
| More than 200 records changed | The next run starts at the last record read, so a large import is worked off over several nights. If over 200 records share one timestamp, raise the page size or add paging |
| A country is missing from the table | Its records become questions, and nothing is guessed |

**Running it twice.** The run position is saved last. A repeated run reads the same records, finds the clean values and changes nothing. Each problem has one row in hygiene_issues, so owners are not told twice.

**Security and privacy.** The token needs read and write access to contacts, companies and owners only. Old values are personal data: delete rows of hygiene_fixes after 90 days, and delete a person's rows when they ask to be erased. Slack messages show names and field values, so use a private channel.

**Limits.** It checks format, not truth: a well-formed number may still be wrong. It does not merge duplicates, see crm-duplicate-merge-review for that. Phone lengths come from your table and are simpler than a full numbering plan. Its own writes change the records, so they are read once more on the next night.

## Measure it

- Share of records without a problem
- Questions answered within a week
- Fields changed back by other tools
- Nights on hold

## Sources

- [HubSpot: Format phone numbers using workflows](https://knowledge.hubspot.com/workflows/format-phone-numbers-using-workflows). What the built-in action does, and that it cannot correct invalid numbers.
- [HubSpot: Search the CRM](https://developers.hubspot.com/docs/api-reference/latest/crm/search-the-crm.md). Filters, sorting, page size and the short delay before a change can be found.
- [HubSpot: Contacts](https://developers.hubspot.com/docs/api-reference/latest/crm/objects/contacts/guide.md). propertiesWithHistory and batch updates.
- [libphonenumber: Falsehoods Programmers Believe About Phone Numbers](https://github.com/google/libphonenumber/blob/master/FALSEHOODS.md). One calling code can serve several countries, so uncertain numbers go to a person.
