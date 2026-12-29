# Add or change an automation

Each automation lives in `automations/<category>/<slug>/`. You write the source files; `automations/_shared/tools/build.py` generates the rest.

| You write | Generated |
| --- | --- |
| `spec.yaml` what it solves and how | `README.md` |
| `cases.json` test cases for the decision logic | `flow.svg`, `n8n/graph.svg` |
| `fixtures.json` recorded API responses | `n8n/workflow.json` |
| `n8n/workflow.yaml`, `n8n/logic.js`, optional `n8n/scenarios.json` | |
| `python/main.py`, `rust/main.rs` | |

Start by copying [`groundwater-recharge-mean`](automations/water-gis-climate/groundwater-recharge-mean). Then run:

```bash
python3 automations/_shared/tools/test.py <slug>
```

It rebuilds the folder and checks that all three versions build the same input from `fixtures.json`, make the same decision for every case, and contact the same services. It also checks every n8n parameter against n8n's published node definitions and evaluates every expression.

## The shape of every automation

1. **Collect.** The trigger and fetch steps read from real services and are combined into one `input` object.
2. **Decide.** One pure function turns `input` into `output`. No clock, network or randomness. The time arrives as `input.now`.
3. **Act.** Branches and action steps read `output`.

The step names in `n8n/workflow.yaml`, the keys of `fixtures.json` and the step names in the Python and Rust code are the same strings.

## Depth

An automation here is a production flow, not a demo. It has at least 20 nodes, usually 25 to 40, in 4 to 7 named sections. Every node does something the user would miss. Reach that size with work like this, chosen to suit the problem:

- **Memory.** Read what earlier runs did, skip what is finished, record this run.
- **More than one source.** Enrich records, and cross-check a figure or claim that matters.
- **Graded outcomes.** Route by severity or confidence, with a different response for each route, not one alert for all.
- **People.** Approval for consequential steps, with the evidence in the message, and a path for "no".
- **Follow-through.** Create the ticket, update the record, tell the person affected, tell the owner.
- **Escalation and audit.** What happens when nobody acts, and a log of what was decided and why.
- **Bad days.** Empty results, missing fields, blocked runs.

No filler: no chains of nodes that one node could do, no steps whose result is unused.

## Rules

- Solve one specific problem that somebody has. Handle the cases that make it hard: duplicates, missing data, retries, partial failure.
- Use real endpoints and real field names, taken from the vendor's current documentation. Fixtures have the real response shape, cut to the fields used, with invented people and `example.com` addresses.
- A person approves anything that is destructive, moves money, or affects someone's job, health or access. Draft or flag; do not act alone. An exception must be easy to undo, lose more by waiting, and be explained in the spec.
- Cite at least two sources you have opened: how people solve this today, and the API or method used. Do not copy workflows or text. Give a number only with its source.
- Write plainly. Short sentences, no hype, no invented savings.
- Keep every file under 500 lines.

## spec.yaml

`title`, `summary` (one sentence), `effort` (S, M or L), `tags`, `problem`, `who`, `bottlenecks` [{before, after}], `trigger` {type, detail}, `inputs` and `outputs` (fields of the logic input and output), `steps` (6 to 12 of {name, kind, detail, make, zapier}; kind is trigger, fetch, logic, decision, ai, human, action or store), `decision_rules`, `failure_modes` [{what, handling}], `idempotency`, `security`, `limits`, `metrics`, `setup`, `sources` [{title, url, note}]. Add `ai: {role, guardrail}` when a step uses Claude. `make` and `zapier` name the app or module that does the step there.

## cases.json

A list of at least three `{name, input, expect}`. `expect` may list only the fields that matter; lists must have the right length. Work the expected values out by hand, do not paste the program's output. Case 0 is the recorded run: its `input` is exactly what the collect stage builds from `fixtures.json`, and it must lead to at least one action. Include an edge case and a case where nothing should happen.

## n8n/workflow.yaml

A list of `nodes`. Keep a section to about 5 nodes across, so that the picture stays readable. Give the first node of each group a `section: "2. Collect evidence"`; later nodes inherit it. A node follows the one before it unless `after` names another: `after: "Is it urgent?:true"`, `after: "Route:2"`, or a list for a merge.

| Kind of node | How to write it |
| --- | --- |
| Any n8n node | `type` and `params`. Look parameters up with `python3 automations/_shared/tools/n8n_schema.py slack resource=message operation=post` |
| Settings | `type: set` with `json: {...}` |
| JavaScript | `type: code` with `code: \|`. Return `[{ json: {...} }]` |
| The decision | `type: logic`. Exactly one, and it receives one item |
| If | `type: if` with `when: "$json.count > 0"`. It must give true or false |
| Switch | `type: switch` with `route: "<expression giving 0, 1, ...>"` and `outputs: 3`. Name the branches with `labels: [new, changed, same]`, unless the route is `['new', 'changed'].indexOf(...)` |
| Merge | `type: merge` with a list in `after` and `params: {}`. It waits for all branches |
| Join | Any other node with a list in `after` runs once for each branch that reaches it. Use it where alternative branches meet again |
| Split a list | `type: splitOut` with `params: {fieldToSplitOut: rows, options: {}}` |
| Claude | `type: claude` with `system`, `prompt` (a JavaScript expression) and `schema`. Its output is the parsed answer; the fixture is that answer. A refusal, cut-off answer or API failure gives `{error: "..."}`: the logic must send that to a person, and a scenario must show it. Check every answer in the logic: allowed values, quotes that exist, numbers in range |

- Expressions are plain JavaScript over `$json`, `$input` and `$('Node name').first().json`. A parameter with `{{ }}` starts with `=`. Do not use `$now` or other Luxon helpers.
- After a node that calls a service, `$json` is that service's response. Reach earlier data with `$('Node name')`.
- Read the clock only as `new Date().toISOString()` in a code node. Tests freeze that exact text to `cases[0].input.now`.
- A node with no input items does not run. Add `always: true` to a fetch that may return nothing.
- A webhook node's data is under `$json.body`; its fixture is the body alone. A schedule trigger needs no fixture.
- A fixture that is a list becomes one item per entry. Action nodes without a fixture answer `{"ok": true}`.
- Schemas for Claude need `additionalProperties: false` and `required` on every object. Number ranges and text lengths are not enforced, so check them in the logic.
- GET requests are retried. Add `retry: true` to an `httpRequest` that only reads but uses POST, such as a search.
- End every write with `RETURNING`. The build wraps it so that a write that touches no row, such as a repeated event, passes nothing on.
- Postgres: pass values as an array, `options: {queryReplacement: "={{ [$json.id, $json.name] }}"}`. Cast timestamps to text and bigints to numbers in the SQL, so that all versions read the same types. The kits need psql 14 or later and do not accept a write inside a `WITH`.
- For approval use Slack `sendAndWait`; its fixture is `{"data": {"approved": true}}`. No answer before a time limit is `{"data": {}}` and counts as no: test it with `$json.data?.approved === true`.
- n8n repeats a node for every item it receives. A service node whose parameters use nothing from the item gets `executeOnce`, so it runs one time. If it must run per item, use `$json` in it.
- `onError: continue` on a fetch passes `{error}` on instead of stopping the run. Pair it with `soft` in the kits, and handle the error in the logic.
- In a code node use `$input`, not `$json`. A merge passes on every item it receives, so read what you need with `$('Node name')`.
- `n8n/scenarios.json` is a list of `{name, pins: {"Node name": data}}` that replaces fixtures, so that every branch runs in some scenario. Python and Rust replay the scenarios too. The test fails if a node never runs or the versions differ in URLs, request bodies, sheet rows, messages or prompts.
- Use a real vendor node where n8n has one, otherwise `httpRequest` with `authentication: genericCredentialType` and `genericAuthType: httpHeaderAuth`. Never put a secret in a parameter.

## Python and Rust

Each program has `build_input`, `run` and `act`. The kits in `automations/_shared/kit/` have the same methods:

| Method | Use |
| --- | --- |
| `now`, `setting(ENV, default)`, `event(step)` | Clock, configuration, webhook or form payload. Rust also has `setting_json` |
| `fetch(step, method, url, ...)` | Read from an API |
| `send(step, method, url, ...)` | Change something through an API |
| `slack(step, channel, text)`, `gmail(step, to, subject, text)` | Messages |
| `sheet_rows(step, id, tab)`, `sheet_append(step, id, tab, columns, rows)` | Google Sheets |
| `sql_rows(step, sql, params)`, `sql_write(step, sql, params)` | Postgres. Placeholders are `$1`, `$2`; a write ends with `RETURNING` |
| `claude(step, system, prompt, schema, item)` | Parsed JSON answer, or `{error}` |
| `live` | True when real services are called. Use it only to skip waits |
| `item` on `fetch` and `claude` | Position of the record when a step makes one call per record. The fixture is then a list with one answer each |
| `soft` on `fetch` | A failed read gives `{error}` instead of ending the run |
| `approval(step, channel, text)` | Asks in Slack. True or false once a person has decided; the live run stops until then |
| `stop(reason)` | Ends the run early without an error, for example when the work is already done |

`auth` is `"bearer:ENV_NAME"`, `"header:X-Api-Key:ENV_NAME"` or `"basic:USER_ENV:PASSWORD_ENV"`. In Rust the optional parts go in `Req { query, headers, body, auth }`. URL-encode values placed in a path. For a form body, set the header `content-type: application/x-www-form-urlencoded`.

- `rnd(n, digits)` in Python and `round(n, digits)` in Rust match `Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d` in JavaScript. Use them for every rounded number.
- Text must match too. JavaScript prints `120`, Python prints `120.0`: wrap numbers in `num()` when they go into Python text. Slack and Gmail text is compared across all three versions.
- Rust `run` deserialises into typed structs with `serde`. Programs must compile without warnings.
- Python uses the standard library only.
