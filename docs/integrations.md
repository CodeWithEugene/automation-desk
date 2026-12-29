# Using an automation in your own setup

Each automation has three parts: it collects data, makes a decision, and acts on it. You can use all of it in n8n, Python or Rust, or keep your own tools for collecting and acting and call only the decision.

## n8n

1. Open an empty workflow, paste the contents of `n8n/workflow.json`, and run it. Nodes that call services show sample (pinned) data.
2. Fill in the **Settings** node.
3. Choose a credential in each service node. The setup section of the automation's README lists the accounts and tables it needs.
4. Unpin the data of the fetch nodes and run again. Leave the action nodes pinned until the results look right.
5. Unpin the action nodes and activate the workflow. Production runs always ignore pinned data.

Workflows that use Claude need an Anthropic credential. The model they use, Claude Opus 5.6, requires 30-day data retention, so it is not available to organisations with zero data retention. Change the model in the request node if that applies to you.

## Python and Rust

| Command | What happens |
| --- | --- |
| `python3 .../python/main.py` | Replays recorded data and lists what would be sent |
| `... --live` | Calls the real services |
| `... --live --event event.json` | Same, with the payload of the webhook or form that starts it. `-` reads standard input |
| `... --live --approve "Step name"` | Continues after a person has agreed. `--reject` takes the other path |
| `... --run input.json` | Runs only the decision |

For Rust, use `cargo run --release --manifest-path automations/_shared/Cargo.toml --bin <automation> -- <options>`. Add `--features claude` before `--bin` if the automation uses Claude and you want live runs.

Settings and credentials come from environment variables. Each program names the ones it reads: look for `setting(` and `auth` in the source. The kits also use `SLACK_BOT_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `DATABASE_URL` and `ANTHROPIC_API_KEY` when a step needs them. Google access tokens expire after an hour, so a scheduled job should fetch a fresh one before each run.

Run on a schedule with cron:

```
0 6 8 * *  cd /srv/automation-desk && . ./.env && python3 automations/water-gis-climate/groundwater-recharge-mean/python/main.py --live
```

## Make, Zapier, Power Automate, Pipedream and others

Host the decisions behind one small HTTP server:

```bash
python3 automations/_shared/tools/serve.py
```

```bash
curl -s http://127.0.0.1:8080/run/groundwater-recharge-mean -d @input.json
```

The body is the `input` object described in the automation's README, and `cases.json` has complete examples. The answer is the `output` object. The server only decides. It never contacts another service.

To let a hosted tool reach it, put it behind HTTPS, for example with Caddy or a cloud load balancer, and set a token:

```bash
ADESK_TOKEN="$(openssl rand -hex 32)" python3 automations/_shared/tools/serve.py --host 0.0.0.0
```

Callers then send `Authorization: Bearer <token>`.

| Tool | Collect | Decide | Act |
| --- | --- | --- | --- |
| Make | App modules, then an aggregator that builds the input | HTTP, *Make a request*, JSON body, parse response on | Router, one route per outcome |
| Zapier | App triggers and actions | Webhooks by Zapier, *Custom Request*, POST | Paths, one per outcome |
| Power Automate | Connectors | HTTP action (premium) | Switch on the outcome |
| Pipedream | Sources and steps | HTTP request, or paste `n8n/logic.js` into a Node.js step | Steps with `if` |
| Your own code | Whatever you have | Import `run` from `python/main.py`, require `n8n/logic.js`, or call the server | Whatever you have |

The table in each README names the Make and Zapier modules for that automation.

## Use only the logic in JavaScript

`n8n/logic.js` has no dependencies and exports one function:

```js
const decide = require('./automations/water-gis-climate/groundwater-recharge-mean/n8n/logic.js');
const output = decide(input);
```

## Before you go live

- Use test accounts and a test channel first.
- Give each credential the smallest scope that works.
- Keep the approval steps for anything that moves money, deletes data or affects a person.
- Read the failure modes and limits in the automation's README.
