# Pulse survey digest that protects small groups

Turns pulse survey answers into department and team results without exposing small groups, checks the comment themes against the real comments, and releases nothing until HR approves.

![Flow of Pulse survey digest that protects small groups: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [People and HR](../README.md) · **Trigger:** schedule · **Effort to adopt:** a week or more · **Tags:** hr, engagement, survey, anonymity, claude

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/people-hr/pulse-survey-digest/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin pulse-survey-digest` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A survey is promised as anonymous, then a spreadsheet filter shows the one person in a two-person team. Hiding small teams is not enough, because the department total minus the visible teams gives the hidden one back. Free-text comments name colleagues. Meanwhile someone spends days building the same charts by hand.

**Who it helps:** HR and people teams, Engagement survey owners, Department heads.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Results are pivoted and pasted into slides by hand | One run computes company, department and team figures with the change since the last wave |
| Small teams are hidden by eye, and can still be worked out by subtraction | Groups under 5 are hidden, and a second group is hidden when subtraction would reveal them |
| Someone reads hundreds of comments and picks the loudest | Claude groups them, and a theme is kept only when its quotes are found in 3 or more comments |
| A falling score is noticed a quarter later | A drop of 10 points opens an action row with an owner |

## How it works

**Trigger.** Mondays at 08:00. While the wave is open it only reminds; after it closes it builds the digest once.

1. **Weekly run** (trigger). Skips a wave that is already published.
2. **Collect the wave** (fetch). Reads responses, teams, staff names and earlier figures.
3. **Strip identities** (logic). Keeps one answer per token and removes names, addresses and numbers from comments.
4. **Theme the comments** (ai). Claude groups comments and quotes them.
5. **Apply anonymity rules** (decision). Hides small groups, hides a second group against subtraction and checks every quote.
6. **Release** (human). HR reads the digest and approves or holds it.
7. **Share and follow up** (action). Emails each manager, posts the leadership digest and opens actions.
8. **Record the wave** (store). Stores published figures for the next comparison and marks the wave done.

### Decision rules

- While the survey is open, managers of teams with at least 5 invited and participation under 60% get a reminder. No counts are given.
- Fewer than 5 responses in total: nothing is published.
- A team or department is shown only with 5 or more responses. eNPS needs 5 answers to that question.
- If the hidden teams in a department add up to 1 to 4 people, the smallest shown team is hidden too. Departments are protected the same way, with all their teams.
- Favourable is the share of 4 and 5 answers on a 1 to 5 scale. eNPS is promoters (9, 10) minus detractors (0 to 6). Values off the scale are ignored.
- Change is measured against the latest earlier wave in which that unit was published.
- Themes need 8 comments overall and quotes of 12 or more characters found in 3 different comments. At most 5 are listed.
- A shown team that fell 10 points or more gets an action row.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `responses` | array of {team, scores, enps} | Responses tab | yes | One row per single-use token; the token is dropped after removing repeat answers |
| `teams` | array of {team, department, managerEmail, invited} | Teams tab | yes | Each team belongs to one department |
| `comments` | array of text | Responses tab | no | Names, contact details and long numbers removed, then sorted |
| `themes and themesError` | array or null | Claude | no | Asked only when there are 8 or more comments |
| `history` | array of {wave, unit, favourablePct} | History tab | no | Only figures that were published |
| `wave and closesOn` | text | Runs tab, planned row | yes | HR adds one row per wave |
| `settings` | object | Settings | yes | Minimum group 5, comments 8, theme 3, target rate 60, drop 10 |
| `now` | ISO time | Clock | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | open, review or hold | Routing |  |
| `company, departments and teams` | figures | Digest and manager emails |  |
| `themes` | array | Digest | Labels and counts only |
| `digest and managerNotes` | text | HR approval, Slack and Gmail |  |
| `actions` | array | Actions tab |  |
| `history` | array | History tab |  |
| `reminders` | array | Gmail |  |

### Example

recorded wave: one small team in each department drags a second one out of view.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-29T08:00:00.000Z",
  "wave": "2026-Q4",
  "closesOn": "2026-12-23",
  "teams": [
    {
      "team": "Platform",
      "department": "Engineering",
      "managerEmail": "platform.lead@example.com",
      "invited": 8
    },
    {
      "team": "Mobile",
      "department": "Engineering",
      "managerEmail": "mobile.lead@example.com",
      "invited": 7
    },
    {
      "team": "Data",
      "department": "Engineering",
      "managerEmail": "data.lead@example.com",
      "invited": 6
    },
    {
      "team": "Field",
      "department": "Operations",
      "managerEmail": "field.lead@example.com",
      "invited": 10
    },
    {
      "team": "Depot",
      "department": "Operations",
      "managerEmail": "depot.lead@example.com",
      "invited": 4
    }
  ],
  "responses": [
    {
      "team": "Platform",
      "scores": [
        4,
        4,
        2
      ],
      "enps": 10
    },
    {
      "team": "Platform",
      "scores": [
        4,
        4,
        2
      ],
      "enps": 9
    },
    {
      "team": "Platform",
      "scores": [
        4,
        4,
        2
      ],
      "enps": 9
    },
    {
      "team": "Platform",
      "scores": [
        4,
        4,
        2
... 245 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "review",
  "wave": "2026-Q4",
  "reminders": [],
  "company": {
    "name": "Company",
    "shown": true,
    "favourablePct": 49,
    "enps": 4,
    "participationPct": 66,
    "change": -6
  },
  "departments": [
    {
      "name": "Engineering",
      "shown": true,
      "favourablePct": 69,
      "enps": 38,
      "participationPct": 62,
      "change": -1
    },
    {
      "name": "Operations",
      "shown": true,
      "favourablePct": 23,
      "enps": -40,
      "participationPct": 71,
      "change": -7
    }
  ],
  "teams": [
    {
      "name": "Data",
      "shown": false,
      "favourablePct": null,
      "enps": null,
      "participationPct": null,
      "change": null
    },
    {
      "name": "Depot",
      "shown": false,
      "favourablePct": null,
      "enps": null,
      "participationPct": null,
      "change": null
    },
    {
      "name": "Field",
      "shown": false,
... 99 more lines in cases.json
```

</details>

## The AI step

Groups anonymous comments into themes.

**Guardrail:** Claude sees only scrubbed comments with no team. A theme needs exact quotes from 3 different comments, quotes are never published, and HR approves the digest.

## Set it up

1. Create a sheet with tabs Responses (wave, token, team, q1, q2, q3, enps, comment, submittedAt), Teams (team, department, managerEmail, invited), People (name), History, Runs (wave, status, loggedAt, closesOn) and Actions.
2. For each wave add a Runs row with status planned and its closing date. Set thresholds in Settings.
3. Connect Google Sheets, Slack, Gmail and Anthropic.
4. Run once while the wave is open to check the reminders.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| Read past runs | googleSheets | yes |
| Check the wave | code | no |
| Not yet published? | if | no |
| Read responses | googleSheets | yes |
| Read teams | googleSheets | yes |
| Read staff names | googleSheets | yes |
| Read history | googleSheets | yes |
| Wait for the sheets | merge | no |
| Strip identities | code | no |
| Enough to theme? | if | no |
| Find themes request | httpRequest | yes |
| Find themes | code | no |
| Build input | code | no |
| Apply anonymity rules | code (logic.js) | no |
| Route by state | switch | no |
| One per reminder | splitOut | no |
| Remind managers | gmail | yes |
| Tell HR too few | slack | yes |
| Log held wave | googleSheets | yes |
| Ask HR to release | slack | yes |
| Released? | if | no |
| Log not released | googleSheets | yes |
| Take the released figures | code | no |
| One note per team | splitOut | no |
| Email manager results | gmail | yes |
| Post leadership digest | slack | yes |
| One per team action | splitOut | no |
| Add team actions | googleSheets | yes |
| One per stored figure | splitOut | no |
| Store wave figures | googleSheets | yes |
| Log published wave | googleSheets | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `COMMENT_MIN`, `DROP_POINTS`, `HR_CHANNEL`, `LEADERSHIP_CHANNEL`, `MIN_GROUP`, `SHEET_ID`, `TARGET_RATE_PCT`, `THEME_MIN`.

```bash
python3 automations/people-hr/pulse-survey-digest/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin pulse-survey-digest -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/pulse-survey-digest` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Weekly run | Scheduler | Schedule by Zapier |
| Collect the wave | Google Sheets | Google Sheets |
| Strip identities | HTTP to serve.py | Webhooks to serve.py |
| Theme the comments | Anthropic | Anthropic |
| Apply anonymity rules | HTTP to serve.py | Webhooks to serve.py |
| Release | Slack | Slack |
| Share and follow up | Gmail, Slack, Google Sheets | Gmail, Slack, Google Sheets |
| Record the wave | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| A name is misspelled or is a nickname | Scrubbing misses it. Claude is told not to name anyone, quotes are not published and HR reads the digest first |
| Claude fails or refuses | The digest says themes are missing and HR reads the comments before approving |
| HR does not answer | Silence counts as no. The wave is logged as rejected and can be rerun after removing that row |
| A team is renamed between waves | It shows no change for that wave |

**Running it twice.** A published wave is skipped. The run row is written last, so a failed release is repeated in full and can send a manager note twice.

**Security and privacy.** Do not collect names or email addresses in the Responses tab. Issue single-use tokens and do not keep a list of who got which. Restrict the sheet to the survey owner.

**Limits.** Protection covers subtraction within one wave across team, department and company. It does not cover comparing waves after someone joins or leaves, or other cuts such as tenure. Add those cuts only with the same rules. Writing style can still identify a comment's author.

## Measure it

- Participation rate
- Days from close to results
- Share of teams that can be shown
- Open team actions

## Sources

- [CultureMonkey: anonymity thresholds in employee surveys](https://www.culturemonkey.io/employee-engagement/anonymity-thresholds-in-employee-surveys/). Default minimum of 5, a higher bar for comments and the subtraction problem.
- [Anthropic: structured outputs](https://platform.claude.com/docs/en/build-with-claude/structured-outputs). How the theme answer is constrained to a schema.
