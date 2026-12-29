# Check impossible travel sign-ins and end sessions when warranted

Compares each Okta session start with the person's last trusted place, asks the owner about doubtful ones and ends sessions for the worst, with a circuit breaker for mass false alarms.

![Flow of Check impossible travel sign-ins and end sessions when warranted: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** security, identity, okta, account-takeover, detection

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/impossible-travel-login/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin impossible-travel-login` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Impossible travel alerts are noisy. VPN exits, mobile networks and real trips trigger them, so analysts learn to close them unread, and the one stolen session among them stays open for hours.

**Who it helps:** Security operations, IT teams using Okta without a dedicated SOC.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Every distant sign-in raises the same alert | Device, country, proxy, privilege, office networks and travel notices grade it |
| An analyst messages the person and waits | The owner gets the question at once and silence for 30 minutes counts against the session |
| Sessions stay open while the alert queues | A high scoring sign-in has its sessions ended in the same run |
| A bad location update floods the queue and locks people out | More than five containments in one run are held for a person |

## How it works

**Trigger.** Every ten minutes, reading the last twenty minutes of sign-ins so that nothing falls between runs.

1. **Poll** (trigger). Every ten minutes.
2. **Read state** (fetch). Last places, open cases, answers and travel notices.
3. **Read sign-ins** (fetch). Session starts from the Okta System Log.
4. **Grade each account** (decision). Distance, speed and context points; answers and timeouts for open questions.
5. **End sessions** (action). Sessions and OAuth tokens are cleared, an incident is opened.
6. **Ask the owner** (human). A Slack direct message with a form link.
7. **Remember** (store). Cases and last trusted places.

### Decision rules

- Only successful sign-ins with coordinates, newer than the last one seen, are compared. A first sign-in is the baseline.
- Listed office or VPN networks teach the device and country but do not move the person.
- Flag when the distance is at least 500 km and needs more than 900 km/h, about airliner speed.
- Points: new device 2, new country 1, proxy 1, privileged account 1. Three or more ends sessions, one or two asks the owner, none is noted.
- A travel notice for that country and date turns a finding into a note.
- A flagged sign-in is not learned. A confirmed one is.
- Only the owner's answer counts. No, or 30 minutes of silence, ends sessions.
- One open case per person for 24 hours. More than five containments in one run are all held.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `events` | array | Okta System Log | yes |  |
| `state` | array | Postgres signin_state | no |  |
| `cases` | array | Postgres travel_cases | no |  |
| `answers` | array of {caseId, email, answer} | Answers tab, filled by a form | no |  |
| `travel` | array of {email, country, from, to} | Travel tab | no |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `actions` | array | Okta, Jira, Slack, Postgres |  |
| `state` | array | Postgres |  |
| `summary` | string | Slack |  |

### Example

recorded run: one account contained, one asked.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T12:00:00.000Z",
  "events": [
    {
      "id": "e1",
      "userId": "u1",
      "login": "ama@example.com",
      "at": "2026-12-29T11:50:00.000Z",
      "result": "SUCCESS",
      "country": "Kenya",
      "city": "Nairobi",
      "lat": 0,
      "lon": 20,
      "asn": 64501,
      "proxy": false,
      "device": "d2"
    },
    {
      "id": "e2",
      "userId": "u2",
      "login": "kofi@example.com",
      "at": "2026-12-29T11:52:00.000Z",
      "result": "SUCCESS",
      "country": "Kenya",
      "city": "Nairobi",
      "lat": 0,
      "lon": 30,
      "asn": 64501,
      "proxy": false,
      "device": "d1"
    },
    {
      "id": "e3",
      "userId": "u3",
      "login": "esi@example.com",
      "at": "2026-12-29T11:55:00.000Z",
      "result": "SUCCESS",
      "country": "Ghana",
      "city": "Tema",
      "lat": 0,
      "lon": 0.2,
      "asn": 64501,
      "proxy": false,
      "device": "d1"
    }
  ],
  "state": [
    {
      "userId": "u1",
      "lat": 0,
      "lon": 0,
      "country": "Ghana",
      "city": "Accra",
      "at": "2026-12-29T11:00:00.000Z",
      "devices": [
        "d1"
      ],
      "countries": [
        "Ghana"
      ]
    },
    {
      "userId": "u2",
      "lat": 0,
      "lon": 0,
      "country": "Ghana",
      "city": "Accra",
      "at": "2026-12-29T11:00:00.000Z",
      "devices": [
        "d1"
... 40 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "actions": [
    {
      "kind": "contain",
      "caseId": "u1:e1",
      "userId": "u1",
      "login": "ama@example.com",
      "reason": "Nairobi, Kenya is 2224 km from Accra, Ghana after 50 minute(s): new device, new country",
      "text": ":rotating_light: Sessions ended for ama@example.com: Nairobi, Kenya is 2224 km from Accra, Ghana after 50 minute(s): new device, new country",
      "openedAt": "2026-12-29T12:00:00.000Z",
      "detail": {
        "at": "2026-12-29T11:50:00.000Z",
        "lat": 0,
        "lon": 20,
        "country": "Kenya",
        "city": "Nairobi",
        "device": "d2"
      }
    },
    {
      "kind": "ask",
      "caseId": "u2:e2",
      "userId": "u2",
      "login": "kofi@example.com",
      "reason": "Nairobi, Kenya is 3336 km from Accra, Ghana after 52 minute(s): new country",
      "text": "Was this you? A sign-in to your account from Nairobi, Kenya at 2026-12-29T11:52:00.000Z came 52 minute(s) after one from Accra, Ghana. Answer within 30 minutes: https://forms.example.com/signin-check?caseId=u2%3Ae2",
      "openedAt": "2026-12-29T12:00:00.000Z",
      "detail": {
        "at": "2026-12-29T11:52:00.000Z",
        "lat": 0,
        "lon": 30,
        "country": "Kenya",
        "city": "Nairobi",
        "device": "d1"
      }
    }
  ],
  "state": [
    {
      "userId": "u3",
      "lat": 0,
      "lon": 0.2,
      "country": "Ghana",
      "city": "Tema",
      "at": "2026-12-29T11:55:00.000Z",
      "devices": [
        "d1"
      ],
      "countries": [
        "Ghana"
... 6 more lines in cases.json
```

</details>

## Set it up

1. Run schema.sql.
2. Create a Google Sheet with tabs Answers (caseId, email, answer) and Travel (email, country, from, to), and a form that writes to Answers and collects the signed-in address.
3. Create an Okta API token, a Slack app with users:read.email and chat:write, and Jira credentials.
4. Set your office and VPN network numbers, privileged logins and form address in Settings.

### n8n

The workflow has 29 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every ten minutes | scheduleTrigger | no |
| Settings | set | no |
| Start the clock | code | no |
| Read last locations | postgres | yes |
| Read open cases | postgres | yes |
| Read answers | googleSheets | yes |
| Read travel notices | googleSheets | yes |
| Fetch sign-ins | httpRequest | yes |
| Wait for everything | merge | no |
| Build input | code | no |
| Find impossible travel | code (logic.js) | no |
| One per action | splitOut | no |
| Route by kind | switch | no |
| End their sessions | httpRequest | yes |
| Open incident | jira | yes |
| Tell security | slack | yes |
| Record containment | postgres | yes |
| Find them on Slack | httpRequest | yes |
| Found on Slack? | if | no |
| Ask them | slack | yes |
| Cannot ask them | slack | yes |
| Record question | postgres | yes |
| Page security | slack | yes |
| Record held | postgres | yes |
| Record quietly | postgres | yes |
| One per location | splitOut | no |
| Save location | postgres | yes |
| Anything to report? | if | no |
| Post the run summary | slack | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `OKTA_AUTH_HEADER`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ASK_MINUTES`, `CONTAIN_POINTS`, `CORPORATE_ASNS`, `FORM_URL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LOOKBACK_MINUTES`, `MAX_CONTAIN`, `MAX_KMH`, `MIN_KM`, `OKTA_URL`, `PRIVILEGED_LOGINS`, `QUIET_HOURS`, `SECURITY_CHANNEL`, `SHEET_ID`.

```bash
python3 automations/security-it/impossible-travel-login/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin impossible-travel-login -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/impossible-travel-login` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Poll | Scheduler | Schedule by Zapier |
| Read state | Postgres, Google Sheets | Postgres, Google Sheets |
| Read sign-ins | HTTP | Webhooks by Zapier |
| Grade each account | HTTP to serve.py | Webhooks to serve.py |
| End sessions | HTTP, Jira | Webhooks, Jira |
| Ask the owner | Slack | Slack |
| Remember | Postgres | Postgres |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| GeoIP places a mobile or satellite user far away | Known devices are asked, not cut off; add the network to the office list if it is yours |
| The owner cannot be found on Slack | Security is told and the question still times out, which ends the sessions |
| 1000 or more sign-ins in the window | The run summary warns that some were not checked |
| A run is missed for more than twenty minutes | Sign-ins in the gap are not examined. Raise the lookback or add a cursor |

**Running it twice.** Sign-ins at or before the stored time are skipped, case ids come from the Okta event id and an open case silences repeats for a day.

**Security and privacy.** Ending sessions is automatic and reversible by signing in again; suspending an account is left to a person. An attacker who holds the Slack account could answer the form as the owner, so the form must record a verified address and Slack should require its own sign-in. No approval is asked before sessions end, because waiting would leave a stolen session open and the user only has to sign in again.

**Limits.** Sees Okta session starts only. Does not detect a stolen token replayed from a nearby address, nor anything that never creates a session. Device recognition relies on the Okta device token hash and location on Okta's GeoIP data. Okta says ending sessions does not end sessions already created inside web or native apps. The device hash is read from debugData.dtHash, which Okta does not document as a stable field; if it is missing, every device counts as new.

## Measure it

- Findings per week by outcome
- Share of questions answered in time
- Containments later judged false
- Minutes from sign-in to session end

## Sources

- [Microsoft: investigating impossible travel alerts](https://learn.microsoft.com/en-us/defender-cloud-apps/investigate-anomaly-alerts). VPN and travel false positives, known traveler list, contacting the user.
- [Elastic rule: Okta sessions from different geolocations](https://www.elastic.co/guide/en/security/current/okta-user-sessions-started-from-different-geolocations.html). Proxy flag and device hash in triage.
- [Okta System Log query](https://developer.okta.com/docs/reference/system-log-query/). Filters, since, paging.
- [Okta support: unexpected location](https://support.okta.com/help/s/article/Why-the-User-location-shows-in-a-different-country). VPN and GeoIP causes.
