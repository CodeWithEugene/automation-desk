# Address list cleanup and geocoding

Finds coordinates for every address in a sheet each night, checks each match against the number, street, town and postcode, and queues the doubtful ones for a person instead of storing a wrong point.

![Flow of Address list cleanup and geocoding: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** geocoding, address-quality, openstreetmap, gis, data-quality

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/address-geocode-cleanup/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin address-geocode-cleanup` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A geocoder nearly always returns something. Ask for 14 High Street, Oxford and the first answer can be 14 High Street in Kidlington, the next town. A misspelt street falls back to a town centre. Every answer looks like an exact coordinate, so wrong points go into route plans, service areas and maps, and nobody sees it until a van stands in the wrong street.

**Who it helps:** GIS and data teams, Delivery and field service planners, Utilities, councils and NGOs with address lists.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The first geocoder answer is stored, right or wrong | Number, street, town, postcode and distance from the postcode district are checked before a point is stored |
| Somebody scrolls through thousands of rows to find the bad ones | Only conflicts, ties and unclear spellings reach a person, each with a reason and a map link |
| The same bad address is looked up again every time the list is processed | Results and decisions are kept. An address is looked up again only when it is edited |
| Nobody tells sales that a customer address does not exist | The owner of the record gets one email with the addresses to correct |

## How it works

**Trigger.** Every night at 01:00. Up to 40 addresses a night, because the public Nominatim server allows regular scripts 4 requests a minute.

1. **Read the sheet** (trigger). Reads addresses, earlier results and the decisions that people made in the Review tab.
2. **Plan the batch** (logic). Skips finished and dropped rows, applies decisions, copies known addresses and removes flat numbers from the query.
3. **Ask three services** (fetch). Nominatim for the exact address, Photon for misspelt streets, and Zippopotam.us for the position of the postcode district.
4. **Check every candidate** (logic). Compares number, street spelling, town, postcode and distance, and lists what does not fit.
5. **Decide the route** (decision). Stores a clean match, queues a doubtful one, asks the owner about a missing one, and retries when a service was down.
6. **Store the location** (store). Writes the point with its precision (building, street or confirmed) and its source.
7. **Review doubtful matches** (human). People open the map link and set accept, retry with a corrected address, or drop. The next run carries it out.
8. **Ask the record owner** (action). One email lists all addresses of that owner that neither service knows.
9. **Chase and log** (action). Reports decisions older than 7 days and service outages, and logs the counts of the night.

### Decision rules

- Street names are compared without case, accents and common abbreviations. The score is 1 minus the number of wrong letters divided by the length of the longer name. Below 0.8 a candidate is ignored.
- A candidate conflicts if its country, postcode district or town differs, or if it lies more than 25 km from every known point of the postcode district. A town may differ if the full postcode is equal, because postal towns and real towns differ.
- Candidates without conflicts come first, then those with the house number, then the best spelling.
- A match is stored as building if the house number is found, and as street if only the street is. Do not send a driver to a street point without a call.
- A misspelt street is accepted only if the house number and the full postcode both fit.
- Two equal matches more than 250 m apart go to a person. For street matches the limit is 2 km, because one street has many segments.
- If nothing is found while a service is down, the address is tried again the next night. It is not reported as missing.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `lookups` | array of {id, key, owner, street, city, postcode, country, nominatim, photon, centroids} | Google Sheets, Nominatim, Photon and Zippopotam.us | yes | Each service gives up to 3 candidates in one shape. null means that the service did not answer |
| `confirmed` | array of {id, key, lat, lon, label} | Review tab | no | Proposals that a person accepted |
| `reuse` | array of {id, key, lat, lon, label, precision, fromId} | Located tab | no | Rows with an address that is already located |
| `waiting` | array of {id, queuedAt} | Review tab | no | Rows without a decision |
| `settings` | object | Settings | yes | Limits for spelling (0.8), postcode distance (25 km), same spot (0.25 km), long street (2 km), review age (7 days) and failed lookups (half) |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `results` | array of {route, owner, row} | Located and Review tabs | Route is located, review, missing or retry |
| `owners` | array of {owner, subject, text} | Gmail | One email for each record owner |
| `reviewText and lateText` | text | Slack and Gmail | Doubtful matches, and decisions that are overdue |
| `run` | object | Runs tab | Counts for each night and how many addresses are left |

### Example

recorded run: five located, one to review, one missing, one to retry.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-11T01:00:00.000Z",
  "lookups": [
    {
      "id": "C-101",
      "key": "27 broad street|oxford|ox1 3bs|gb",
      "owner": "sales@example.com",
      "street": "27 Broad Street",
      "city": "Oxford",
      "postcode": "OX1 3BS",
      "country": "gb",
      "nominatim": [
        {
          "lat": 51.7542306,
          "lon": -1.2563562,
          "source": "Nominatim",
          "number": "27",
          "road": "Broad Street",
          "settlement": "Oxford",
          "postcode": "OX1 3BS",
          "country": "gb",
          "label": "27, Broad Street, City Centre, Oxford, Oxfordshire, England, OX1 3BS, United Kingdom"
        }
      ],
      "photon": [
        {
          "lat": 51.7542306,
          "lon": -1.2563562,
          "source": "Photon",
          "number": "27",
          "road": "Broad Street",
          "settlement": "Oxford",
          "postcode": "OX1 3BS",
          "country": "gb",
          "label": "27 Broad Street, Oxford, OX1 3BS, United Kingdom"
        }
      ],
      "centroids": [
        {
          "lat": 51.7137,
          "lon": -1.3049
        },
        {
          "lat": 51.7066,
          "lon": -1.3156
        },
        {
          "lat": 51.734,
          "lon": -1.2637
        }
      ]
    },
    {
      "id": "C-102",
      "key": "flat 2, 14 high st|oxford|ox1 4aa|gb",
      "owner": "sales@example.com",
      "street": "14 High St",
      "city": "Oxford",
      "postcode": "OX1 4AA",
      "country": "gb",
      "nominatim": [
        {
          "lat": 51.7522883,
          "lon": -1.2565702,
          "source": "Nominatim",
          "number": "13-14",
          "road": "High Street",
          "settlement": "Oxford",
          "postcode": "OX1 4DG",
          "country": "gb",
... 257 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "results": [
    {
      "route": "located",
      "owner": "",
      "row": {
        "id": "C-107",
        "key": "1 oriel sq|oxford|ox1 4ep|gb",
        "latitude": 51.7515,
        "longitude": -1.2539,
        "precision": "confirmed",
        "source": "person",
        "agreed": "yes",
        "matchedAddress": "1, Oriel Square, City Centre, Oxford, OX1 4EP, United Kingdom",
        "checkedAt": "2026-03-11T01:00:00.000Z"
      }
    },
    {
      "route": "located",
      "owner": "",
      "row": {
        "id": "C-106",
        "key": "5 ship street|oxford|ox1 3da|gb",
        "latitude": 51.7532,
        "longitude": -1.2572,
        "precision": "building",
        "source": "same address as C-090",
        "agreed": "yes",
        "matchedAddress": "5, Ship Street, City Centre, Oxford, OX1 3DA, United Kingdom",
        "checkedAt": "2026-03-11T01:00:00.000Z"
      }
    },
    {
      "route": "located",
      "owner": "sales@example.com",
      "row": {
        "id": "C-101",
        "key": "27 broad street|oxford|ox1 3bs|gb",
        "latitude": 51.7542306,
        "longitude": -1.2563562,
        "precision": "building",
        "source": "Nominatim",
        "agreed": "yes",
        "matchedAddress": "27, Broad Street, City Centre, Oxford, Oxfordshire, England, OX1 3BS, United Kingdom",
        "checkedAt": "2026-03-11T01:00:00.000Z"
      }
    },
    {
      "route": "located",
      "owner": "sales@example.com",
... 107 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with four tabs. Addresses: id, name, street, city, postcode, countryCode, owner. Located: id, key, latitude, longitude, precision, source, agreed, matchedAddress, checkedAt. Review: id, key, queuedAt, reason, street, city, postcode, proposedLat, proposedLon, proposedAddress, mapLink, decision. Runs: runAt, lookedUp, located, review, missing, retry, left.
2. Use two-letter country codes such as GB or DE. Write the house number and the street in one cell.
3. Put the sheet ID, the Slack channel, the data manager and your own contact address in Settings. Nominatim blocks scripts without a contact in the User-Agent.
4. Tell reviewers how to answer: accept, drop, or correct street, city and postcode in the Review row and write retry.
5. Compare 50 stored points with places you know before you use the list. Then adjust the limits.
6. For more than a few hundred addresses run your own Nominatim. The public server is not meant for bulk work.

### n8n

The workflow has 27 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every night | scheduleTrigger | no |
| Settings | set | no |
| Read addresses | googleSheets | yes |
| Read earlier results | googleSheets | yes |
| Read review decisions | googleSheets | yes |
| Plan the batch | code | no |
| Any address to look up? | if | no |
| One item per address | splitOut | no |
| Ask Nominatim | httpRequest | yes |
| Ask Photon | httpRequest | yes |
| Ask for the postcode | httpRequest | yes |
| Wait for all three | merge | no |
| Build input | code | no |
| Triage | code (logic.js) | no |
| One item per result | splitOut | no |
| Route by result | switch | no |
| Save location | googleSheets | yes |
| Queue for review | googleSheets | yes |
| Anything to review? | if | no |
| Ask the reviewers | slack | yes |
| One item per owner | splitOut | no |
| Ask the record owner | gmail | yes |
| Any late decision? | if | no |
| Email the data manager | gmail | yes |
| Services down? | if | no |
| Report the outage | slack | yes |
| Log the run | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BATCH_SIZE`, `CONTACT`, `DATA_MANAGER`, `LONG_STREET_KM`, `MAX_FAILED_SHARE`, `MAX_POSTCODE_KM`, `MIN_ROAD_SCORE`, `REVIEW_CHANNEL`, `REVIEW_DAYS`, `SAME_SPOT_KM`, `SHEET_ID`.

```bash
python3 automations/water-gis-climate/address-geocode-cleanup/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin address-geocode-cleanup -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/address-geocode-cleanup` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Read the sheet | Scheduler and Google Sheets | Schedule and Google Sheets |
| Plan the batch | Google Sheets and Tools | Formatter and Filter |
| Ask three services | HTTP | Webhooks by Zapier |
| Check every candidate | HTTP to serve.py | Webhooks to serve.py |
| Decide the route | Router | Paths |
| Store the location | Google Sheets | Google Sheets |
| Review doubtful matches | Google Sheets, Slack | Google Sheets, Slack |
| Ask the record owner | Gmail | Gmail |
| Chase and log | Gmail, Slack, Google Sheets | Gmail, Slack, Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| One or all services are down | The other services are still used. Unanswered lookups are not recorded. Above half, Slack is told |
| The postcode service does not cover the country | The distance check is skipped. Kenya, for example, gave 404 when this was written |
| The postcode service has a damaged record | Postcode 50667 in Germany came back with a latitude of 05315. Points outside the globe are ignored. A wrong but possible point would send good matches to review |
| The address is new or missing in OpenStreetMap | It becomes a street match or goes to the owner. A failed lookup does not prove that the address is wrong |
| Nobody reviews the queue | The row is not located and not looked up again. After 7 days the data manager gets a nightly reminder |
| An address is edited later | The key of the row changes and it is looked up again. The old result stays in the tab as history |

**Running it twice.** The key of a row is its street, city, postcode and country. A row with a stored result, an open review or a drop decision is skipped, so a second run does no lookups for it. If a run stops between the two sheet writes, the unwritten rows are looked up again.

**Security and privacy.** Street, city and postcode go to public servers. Names, owners and customer numbers do not. Home addresses are personal data: check that you may send them out, or run your own Nominatim and Photon and change the two URLs.

**Limits.** The quality depends on OpenStreetMap, which has few house numbers in many countries. Nominatim and Photon use the same map data, so their agreement confirms the reading of the address and not the map. The postcode check uses separate data. Ranges such as 10-14 match only their first and last number. Coordinates from OpenStreetMap need the credit "© OpenStreetMap contributors" and fall under the ODbL licence.

## Measure it

- Share of addresses located to a building
- Share of reviews that people accept
- Days from queue to decision
- Wrong locations reported by drivers

## Sources

- [Nominatim search API](https://nominatim.org/release-docs/latest/api/Search/). Structured query fields, country filter and address details.
- [Nominatim usage policy](https://operations.osmfoundation.org/policies/nominatim/). One request a second at most, 4 a minute for scripts on a schedule, a real User-Agent, cached results and attribution.
- [Photon geocoder](https://photon.komoot.io/). Search that tolerates spelling mistakes. Fair use, no guarantee of availability.
- [Zippopotam.us](https://www.zippopotam.us/). Coordinates for postcodes. Its answers for GB, US, DE and KE were tried on 29 December 2026.
- [Milliman: geocoding precision and accuracy](https://www.milliman.com/fr-FR/insight/geocoding-for-insurance-ensure-precision-accuracy-in-workflow). Why a precise coordinate can be wrong, how lookups fall back to centroids, and which results to review.
