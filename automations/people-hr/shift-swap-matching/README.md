# Shift swap matching with rest and overtime rules

When someone asks to give up a shift, finds colleagues who can legally and fairly take it, asks them in order, gets the manager's approval and moves the shift only if the roster has not changed.

![Flow of Shift swap matching with rest and overtime rules: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** webhook · **Effort to adopt:** a week or more · **Tags:** hr, scheduling, shifts, rota, slack, postgres

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/shift-swap-matching/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin shift-swap-matching` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Swaps are arranged in group chats. The first person to answer takes the shift, even if it leaves them eight hours of rest or pushes them into overtime, and sometimes their certificate has lapsed. The manager hears about it late, and the roster and the chat end up saying different things.

**Who it helps:** Ward and clinic managers, Retail and hospitality supervisors, Security and facilities rota owners.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| A manager messages people one by one to find cover | Qualified, rested and available colleagues are picked and asked in order |
| Rest, weekly hours and certificates are checked from memory | Every colleague is checked against the rules and the reason for leaving them out is kept |
| The same willing person covers every time | People who covered least in the last 30 days are asked first |
| The roster is edited by hand after the fact | The shift moves in one guarded update once the manager approves |

## How it works

**Trigger.** POST {requestId, employeeId, shiftId} from a staff app or form, with a secret header.

1. **Receive request** (trigger). Checks the three fields.
2. **Read the roster** (fetch). Shifts, staff, unavailability and earlier swaps.
3. **Match cover** (decision). Applies the rules to every colleague and ranks who is left.
4. **Ask colleagues** (human). Asks the best match, then the next, each for up to 2 hours.
5. **Check again** (decision). Confirms the shift is still theirs before asking the manager.
6. **Manager approval** (human). Shows who takes it and what it does to their week.
7. **Move the shift** (action). Updates the roster only if the owner is unchanged and the cover is free, then confirms to both.
8. **Log the outcome** (store). Records approved, declined, escalated or rejected.

### Decision rules

- A request already closed is ignored. An unknown person, unknown shift, someone else's shift or a started shift is rejected with the reason.
- A shift starting in under 24 hours goes straight to the manager.
- A colleague needs every required qualification, valid on the shift date.
- No overlap with their shifts or unavailability, and at least 11 hours of rest before and after.
- The week (Monday to Sunday, UTC) may not pass their maximum hours, and the run of days may not pass 6.
- Order: not in overtime (over 40 hours), then fewest approved covers in 30 days, then fewest hours.
- The two best are asked one after the other. No answer counts as no.
- The shift moves only after the manager approves, and only if it is still the requester's and the cover is free.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `request` | {requestId, employeeId, shiftId} | Webhook | yes |  |
| `shifts` | array of {id, employeeId, start, end, role, requires} | Postgres shifts | yes | 8 days back to 45 days ahead, UTC |
| `staff` | array of {id, name, email, slackId, qualifications, maxWeeklyHours} | Postgres staff | yes | qualifications is JSON [{code, expires}] |
| `unavailable` | array of {employeeId, start, end} | Postgres unavailability | no | Leave and declared unavailability |
| `pastSwaps` | array of {requestId, coverId, status, at} | Postgres swap_log | no |  |
| `settings` | object | Settings | yes | Rest 11 h, overtime 40 h, 6 days in a row, 24 h notice, fairness 30 days |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | offer, manager, reject or duplicate | Routing |  |
| `candidates` | up to 2 with ask and approve texts | Slack direct message |  |
| `excluded` | array of {name, why} | Manager message |  |
| `managerText, declinedText and rejectText` | text | Slack and Gmail |  |

### Example

recorded request: two colleagues to ask, three ruled out.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T09:00:00.000Z",
  "request": {
    "requestId": "R-100",
    "employeeId": "E1",
    "shiftId": "S1"
  },
  "shifts": [
    {
      "id": "S1",
      "employeeId": "E1",
      "start": "2026-12-31T08:00:00Z",
      "end": "2026-12-31T16:00:00Z",
      "role": "ward nurse",
      "requires": [
        "RN"
      ]
    },
    {
      "id": "S2",
      "employeeId": "E2",
      "start": "2026-12-28T08:00:00Z",
      "end": "2026-12-28T16:00:00Z",
      "role": "ward nurse",
      "requires": [
        "RN"
      ]
    },
    {
      "id": "S3",
      "employeeId": "E2",
      "start": "2026-12-29T08:00:00Z",
      "end": "2026-12-29T16:00:00Z",
      "role": "ward nurse",
      "requires": [
        "RN"
      ]
    },
    {
      "id": "S4",
      "employeeId": "E3",
      "start": "2026-12-30T16:00:00Z",
      "end": "2026-12-30T22:00:00Z",
      "role": "ward nurse",
      "requires": [
        "RN"
      ]
    },
    {
      "id": "S5",
      "employeeId": "E5",
      "start": "2026-12-28T06:00:00Z",
      "end": "2026-12-28T18:00:00Z",
      "role": "ward nurse",
      "requires": [
        "RN"
      ]
    },
    {
      "id": "S6",
      "employeeId": "E5",
      "start": "2026-12-29T06:00:00Z",
      "end": "2026-12-29T18:00:00Z",
      "role": "ward nurse",
      "requires": [
        "RN"
      ]
    },
    {
      "id": "S7",
... 145 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "offer",
  "reason": null,
  "requestId": "R-100",
  "shiftId": "S1",
  "requester": {
    "id": "E1",
    "name": "Achieng Ouma",
    "email": "achieng@example.com"
  },
  "candidates": [
    {
      "id": "E2",
      "name": "Baraka Ali",
      "email": "baraka@example.com",
      "slackId": "UE2",
      "weekHours": 24,
      "overtime": false,
      "recentCovers": 0,
      "ask": "Can you take Achieng Ouma's ward nurse shift on 2026-12-31 from 08:00 to 16:00 UTC? It would bring your week to 24 hours.",
      "approve": "Shift swap R-100: Achieng Ouma asked to give up the ward nurse shift on 2026-12-31 from 08:00 to 16:00 UTC. Baraka Ali has agreed to cover. Their week becomes 24 hours. Move the shift?"
    },
    {
      "id": "E6",
      "name": "Farah Yusuf",
      "email": "farah@example.com",
      "slackId": "UE6",
      "weekHours": 24,
      "overtime": false,
      "recentCovers": 1,
      "ask": "Can you take Achieng Ouma's ward nurse shift on 2026-12-31 from 08:00 to 16:00 UTC? It would bring your week to 24 hours.",
      "approve": "Shift swap R-100: Achieng Ouma asked to give up the ward nurse shift on 2026-12-31 from 08:00 to 16:00 UTC. Farah Yusuf has agreed to cover. Their week becomes 24 hours. Move the shift?"
    }
  ],
  "excluded": [
    {
      "id": "E3",
      "name": "Cyrus Njeri",
      "why": "less than 11 hours rest"
    },
    {
      "id": "E4",
      "name": "Dalia Haddad",
      "why": "no valid RN"
    },
    {
      "id": "E7",
      "name": "Gus Mbeki",
      "why": "marked unavailable"
    }
... 5 more lines in cases.json
```

</details>

## Set it up

1. Create Postgres tables shifts (id, employee_id, starts_at, ends_at, role, requires text[]), staff (id, name, email, slack_id, qualifications jsonb, max_weekly_hours, active), unavailability (employee_id, starts_at, ends_at) and swap_log (request_id primary key, shift_id, status, cover_id, at).
2. Connect Postgres, Slack and Gmail, and set the webhook's header secret.
3. Set the rest, hours and notice rules in Settings to match your contracts and law.
4. Send a test request for a shift next week.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Swap request | webhook | yes |
| Settings | set | no |
| Check the request | code | no |
| Read roster | postgres | yes |
| Read staff | postgres | yes |
| Read unavailability | postgres | yes |
| Read swap log | postgres | yes |
| Wait for the roster | merge | no |
| Build input | code | no |
| Match cover | code (logic.js) | no |
| Route the request | switch | no |
| Ignore repeat | noOp | no |
| Ask first colleague | slack | yes |
| First said yes? | if | no |
| Is there a second? | if | no |
| Ask second colleague | slack | yes |
| Second said yes? | if | no |
| Set the cover | code | no |
| Check shift again | postgres | yes |
| Still their shift? | if | no |
| Manager approves | slack | yes |
| Approved? | if | no |
| Move shift | postgres | yes |
| Did it move? | if | no |
| Confirm to requester | gmail | yes |
| Confirm to cover | gmail | yes |
| Log swap | postgres | yes |
| Tell requester no | gmail | yes |
| Log refusal | postgres | yes |
| Write the escalation | code | no |
| Escalate to manager | slack | yes |
| Log escalation | postgres | yes |
| Do we know them? | if | no |
| Explain rejection | gmail | yes |
| Unknown requester | slack | yes |
| Log rejection | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `FAIRNESS_DAYS`, `MANAGER_CHANNEL`, `MAX_CONSECUTIVE_DAYS`, `MIN_NOTICE_HOURS`, `MIN_REST_HOURS`, `OVERTIME_HOURS`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/people-hr/shift-swap-matching/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin shift-swap-matching -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/shift-swap-matching` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive request | Custom webhook | Webhooks by Zapier |
| Read the roster | PostgreSQL | PostgreSQL |
| Match cover | HTTP to serve.py | Webhooks to serve.py |
| Ask colleagues | Slack | Slack |
| Check again | PostgreSQL | PostgreSQL |
| Manager approval | Slack | Slack |
| Move the shift | PostgreSQL, Gmail | PostgreSQL, Gmail |
| Log the outcome | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Nobody can cover or nobody accepts | The manager gets the request, who was left out and why |
| The roster changes while people are answering | The guarded update changes nothing and the manager is told |
| The webhook is delivered twice before the first run finishes | Both runs may ask colleagues. Only one update can succeed |
| A colleague has no Slack ID | The message step fails and the run shows the error. Keep slack_id filled in |

**Running it twice.** A request that reached approved, declined, escalated or rejected is ignored. The log holds one row per request, and the roster update cannot apply twice.

**Security and privacy.** Protect the webhook with a secret header, and check in your app that employeeId is the signed-in person. Colleagues see only the requester's name and the shift.

**Limits.** Times are compared in UTC, so set week boundaries and rest with your local rules in mind. It handles giving a shift away, not a two-way trade. Rest defaults follow the UK 11-hour daily rest; other places differ and weekly rest is not checked.

## Measure it

- Time from request to answer
- Share of requests covered without manager chasing
- Overtime hours created by swaps
- Covers per person

## Sources

- [GOV.UK: rest breaks at work](https://www.gov.uk/rest-breaks-work). 11 hours of rest between working days.
- [Deputy developer docs: RosterSwap](https://developer.deputy.com/docs/rosterswap-1). How a scheduling product models a swap, with approval as its own state.
