# Stale feature flag cleanup

Each week, sorts temporary LaunchDarkly flags into those to remove from code, those safe to archive and those to look into, opens issues and archives only after approval.

![Flow of Stale feature flag cleanup: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Software engineering](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** feature-flags, launchdarkly, technical-debt, github

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/software-engineering/stale-feature-flag-cleanup/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin stale-feature-flag-cleanup` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Temporary flags outlive their release. The dead branch stays in the code, readers cannot tell which path runs, and someone later flips a forgotten flag. Archiving from the dashboard alone is risky, because an archived flag disappears for any code still asking for it.

**Who it helps:** Engineering leads, Platform teams, Release managers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone audits the flag list by hand once in a while | Every flag is judged weekly against status and code references |
| Nobody owns the removal | An issue goes to the maintainer with the files affected |
| A flag is archived while code still reads it | Archiving needs no references, no recent requests, an approval and a fresh status check |

## How it works

**Trigger.** Mondays at 07:00.

1. **Every week** (trigger). Starts on Monday morning.
2. **Read LaunchDarkly** (fetch). Flags, their production status and code reference counts.
3. **Read what was done** (fetch). Cleanup issues, exceptions, people and declined archives.
4. **Judge each flag** (logic). Applies the rules oldest first.
5. **Report** (action). Posts the three lists.
6. **Open issues** (action). One issue per flag still in code
7. **Approve archiving** (human). Lists the flags with no references.
8. **Recheck and archive** (action). Archives only flags still inactive.
9. **Keep a record** (store). Runs and each issue, refusal and archive.

### Decision rules

- Permanent flags, keep tags (permanent, kill-switch) and unexpired exceptions are never touched.
- Flags younger than 30 days are left alone.
- A new or active flag is in use. An active temporary flag of 180 days or more is listed to look into.
- An inactive or launched flag with code references gets a removal issue, unless one already exists.
- Archiving needs code reference data, status inactive, no request and no production change for 30 days.
- A declined archive is not asked again for 90 days.
- At most 5 issues and 5 archives a run, oldest first.
- After approval, a flag is archived only if its status is still inactive.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `flags` | array | LaunchDarkly flags | yes | Key, temporary, tags, created, maintainer, production on and last change |
| `statuses` | array of {key, status, lastRequested} | LaunchDarkly flag statuses | yes |  |
| `refs` | array of {key, files, repos} | LaunchDarkly code reference statistics | yes |  |
| `scanned` | boolean | Code references | yes | False when no reference data exists |
| `tracked` | array of keys | GitHub issues labelled flag-cleanup | no |  |
| `exceptions` | array of {key, until} | Exceptions tab | no |  |
| `people` | array of {email, github} | People tab | no |  |
| `declined` | array of {key, at} | Decisions tab | no |  |
| `total` | number | LaunchDarkly | yes |  |
| `settings` | object | Settings | yes |  |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `issues` | array | GitHub |  |
| `archive` | array | Slack approval then LaunchDarkly |  |
| `investigate` | array | Slack |  |
| `kept` | object | Run result | Counts by reason for leaving a flag alone |

### Example

recorded run: one to remove, one to archive, two to look into.

<details><summary>Input</summary>

```json
{
  "now": "2026-12-28T07:00:00.000Z",
  "settings": {
    "minAgeDays": 30,
    "quietDays": 30,
    "longLivedDays": 180,
    "askAgainDays": 90,
    "maxIssues": 5,
    "maxArchive": 5,
    "keepTags": [
      "permanent",
      "kill-switch"
    ]
  },
  "flags": [
    {
      "key": "old-checkout",
      "temporary": true,
      "tags": [],
      "created": 1781161200000,
      "email": "amara@example.com",
      "on": true,
      "changed": 1781161200000
    },
    {
      "key": "new-search",
      "temporary": true,
      "tags": [],
      "created": 1790665200000,
      "email": "amara@example.com",
      "on": true,
      "changed": 1790665200000
    },
    {
      "key": "dark-mode",
      "temporary": true,
      "tags": [],
      "created": 1788073200000,
      "email": "amara@example.com",
      "on": true,
      "changed": 1793257200000
    },
    {
      "key": "kill-payments",
      "temporary": true,
      "tags": [
        "kill-switch"
      ],
      "created": 1772521200000,
      "email": "amara@example.com",
      "on": true,
      "changed": 1772521200000
    },
    {
      "key": "plan-limits",
      "temporary": false,
      "tags": [],
      "created": 1755241200000,
      "email": "amara@example.com",
      "on": true,
      "changed": 1755241200000
    },
    {
      "key": "fresh",
      "temporary": true,
      "tags": [],
      "created": 1797577200000,
      "email": "amara@example.com",
      "on": true,
      "changed": 1797577200000
... 90 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "action",
  "remove": [
    "old-checkout"
  ],
  "issues": [
    {
      "key": "old-checkout",
      "title": "Remove feature flag: old-checkout",
      "body": "The flag `old-checkout` is inactive in production (targeting on), 200 days after it was created. It is referenced in 3 file(s) in shop.\n\nKeep the branch production serves, delete the other one and the flag check. Archive the flag once the change is deployed.",
      "assignees": [
        "amara-dev"
      ]
    }
  ],
  "archive": [
    {
      "key": "dark-mode",
      "age": 120,
      "seen": 45
    }
  ],
  "investigate": [
    {
      "key": "big-rollout",
      "why": "temporary flag still in active use after 400 days"
    },
    {
      "key": "new-search",
      "why": "still requested, but no scanned repository mentions it"
    }
  ],
  "kept": {
    "excepted": 0,
    "permanent": 2,
    "young": 1,
    "inUse": 1,
    "waiting": 0,
    "declined": 0,
    "tracked": 0
  },
  "truncated": false,
  "report": "Feature flag review: 1 to remove from code, 1 ready to archive, 2 to look into.\n\nRemove from code:\n- old-checkout: inactive, 3 file(s), 200 days old\n\nReady to archive:\n- dark-mode: last requested 45 days ago\n\nLook into:\n- big-rollout: temporary flag still in active use after 400 days\n- new-search: still requested, but no scanned repository mentions it"
}
```

</details>

## Set it up

1. Set up LaunchDarkly code references for every repository that reads flags.
2. Create a Google Sheet with tabs Exceptions (key, until), People (email, github), Decisions (at, key, decision) and Runs (at, remove, archive, investigate).
3. Set the project, environment and repository in Settings, then add LaunchDarkly, GitHub, Slack and Google Sheets credentials.
4. Run once and add exceptions before approving any archive.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every Monday | scheduleTrigger | no |
| Settings | set | no |
| List flags | httpRequest | yes |
| Read flag statuses | httpRequest | yes |
| Read code references | httpRequest | yes |
| Find cleanup issues | httpRequest | yes |
| Keep issue keys | code | no |
| Read exceptions | googleSheets | yes |
| Keep exceptions | code | no |
| Read people | googleSheets | yes |
| Keep people | code | no |
| Read earlier decisions | googleSheets | yes |
| Build input | code | no |
| Judge the flags | code (logic.js) | no |
| Log run | googleSheets | yes |
| Anything to report? | if | no |
| Post report | slack | yes |
| One item per issue | splitOut | no |
| Open cleanup issue | httpRequest | yes |
| Log opened issues | googleSheets | yes |
| Anything to archive? | if | no |
| Approve archiving | slack | yes |
| Approved? | if | no |
| List declined flags | code | no |
| Log declined | googleSheets | yes |
| List approved flags | code | no |
| Recheck status | httpRequest | yes |
| Keep still inactive | code | no |
| Archive flag | httpRequest | yes |
| Log archived | googleSheets | yes |
| Find flags that changed | code | no |
| Report flags left alone | slack | yes |

</details>

### Python and Rust

Set `GITHUB_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `LAUNCHDARKLY_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `ASK_AGAIN_DAYS`, `GITHUB_REPO`, `KEEP_TAGS`, `LD_ENVIRONMENT`, `LD_PROJECT`, `LONG_LIVED_DAYS`, `MAX_ARCHIVE`, `MAX_ISSUES`, `MIN_AGE_DAYS`, `QUIET_DAYS`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/software-engineering/stale-feature-flag-cleanup/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin stale-feature-flag-cleanup -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/stale-feature-flag-cleanup` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every week | Schedule | Schedule |
| Read LaunchDarkly | HTTP | Webhooks |
| Read what was done | GitHub and Google Sheets | GitHub and Google Sheets |
| Judge each flag | HTTP to serve.py | Webhooks to serve.py |
| Report | Slack | Slack |
| Open issues | GitHub | GitHub |
| Approve archiving | Slack | Slack |
| Recheck and archive | HTTP | Webhooks |
| Keep a record | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Code references are not set up | Nothing is archived and the flags are listed to look into |
| A repository is not scanned | Its references are invisible. Status and request checks reduce the risk and a person approves |
| More than 100 flags | Only the oldest 100 are read, and the report says so |
| The flag is a prerequisite of another | LaunchDarkly refuses to archive it and the run stops with that error |
| Nobody answers | Nothing is archived |

**Running it twice.** An existing issue with the same title, open or closed, stops a second one. Archiving an already archived flag is not proposed, because the list omits archived flags.

**Security and privacy.** Use a LaunchDarkly token limited to one project, with write access only for archiving. The GitHub token needs issues write on one repository. Maintainer emails stay in LaunchDarkly and your sheet.

**Limits.** It judges one environment. It does not edit code. Reference counts depend on the code references tool having run recently. Only the first 100 cleanup issues are checked for duplicates.

## Measure it

- Temporary flags older than 30 days
- Days from removal issue to archive
- Flags declined

## Sources

- [LaunchDarkly: reducing technical debt from flags](https://launchdarkly.com/docs/guides/flags/technical-debt). Which statuses suggest removal, and why not to archive on status alone.
- [LaunchDarkly API: list flags](https://launchdarkly.com/docs/api/feature-flags/get-feature-flags). Paging, sorting and environment filters.
- [LaunchDarkly API: flag statuses](https://launchdarkly.com/docs/api/feature-flags/get-feature-flag-statuses). new, active, inactive and launched.
- [LaunchDarkly API: code reference statistics](https://launchdarkly.com/docs/api/code-references/get-statistics). File and hunk counts per flag.
- [LaunchDarkly API: update flag](https://launchdarkly.com/docs/api/feature-flags/patch-feature-flag). The archiveFlag instruction.
