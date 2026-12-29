# Lost or stolen device response

Turns a lost device report into an exposure rating, approved lock and sign-out, a privacy review when the disk was not encrypted, and data removal only if the device stays missing.

![Flow of Lost or stolen device response: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Security and IT](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** mdm, intune, incident-response, privacy

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/security-it/lost-device-response/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin lost-device-response` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A phone or laptop goes missing on a Friday evening. Someone has to find it in device management, check whether it was encrypted, sign the person out, decide between lock, retire and wipe, and remember that a privacy clock may be running. Done from memory, a personal phone gets wiped or nothing happens until Monday.

**Who it helps:** IT administrators, Security teams, Privacy officers.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Device facts are looked up by hand | Encryption, ownership, compliance and last sync arrive with the report |
| Lock and wipe are decided under pressure | Written rules advise wipe or retire and a person approves each step |
| Nobody thinks about breach notification until later | An unencrypted device opens a privacy task with the 72 hour time |

## How it works

**Trigger.** A form behind single sign-on posts reporter, device, what (lost or stolen), lastSeen and place.

1. **Take the report** (trigger). Refuses an incomplete report and flags it to security.
2. **Find device and account** (fetch). Intune devices, Okta user and data register.
3. **Assess** (logic). Matches the device and rates exposure.
4. **Record the case** (action). Posts it, emails the reporter, opens the incident and any privacy task.
5. **Approve containment** (human). Lock and sign-out wait for a person for 30 minutes.
6. **Contain** (action). Remote lock and Okta session revocation.
7. **Hold and recheck** (decision). Waits, then checks the found list.
8. **Remove data** (human). A second approval, then wipe or retire.

### Decision rules

- The device is matched by serial, then name, then system or model. More than one match means no device action.
- An unencrypted or unidentified device is high exposure. So is a theft from someone with restricted data.
- Theft, restricted data, non-compliance or 24 hours missing make it at least medium.
- Low exposure: lock and sign-out only. Otherwise company devices are wiped and personal devices retired.
- Stolen or unencrypted devices are not held. Others wait 24 hours.
- iOS, Android and macOS are offered remote lock; Windows is not.
- An unencrypted device, or an unidentified one of a person with restricted data, opens a privacy review.
- A device on the found list since it was last seen is not wiped.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `report` | object | Form | yes | lastSeen is an ISO time with a time zone |
| `devices` | array | Microsoft Graph | yes | Intune managed devices for the reporter |
| `sensitive` | boolean | Register tab | no | Treated as restricted when the person is not listed |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `exposure` | low, medium or high | Slack and Jira |  |
| `removal` | none, wipe or retire | Intune |  |
| `privacyText` | text | Jira and privacy channel |  |

### Example

A stolen company phone of someone with restricted data: lock now, wipe without waiting.

<details><summary>Input</summary>

```json
{
  "now": "2026-01-06T06:00:00.000Z",
  "report": {
    "reporter": "amina@example.com",
    "device": "F2LX1234",
    "what": "stolen",
    "lastSeen": "2026-01-06T03:00:00Z",
    "place": "Central station"
  },
  "devices": [
    {
      "id": "dev-1",
      "name": "amina-phone",
      "serial": "F2LX1234",
      "os": "iOS",
      "model": "iPhone 15",
      "owner": "company",
      "encrypted": true,
      "compliance": "compliant",
      "lastSync": "2026-01-06T02:00:00Z"
    },
    {
      "id": "dev-2",
      "name": "amina-laptop",
      "serial": "C02ZZ9",
      "os": "Windows",
      "model": "ThinkPad T14",
      "owner": "company",
      "encrypted": true,
      "compliance": "compliant",
      "lastSync": "2026-01-06T02:00:00Z"
    }
  ],
  "mdmAnswered": true,
  "oktaId": "00u-amina",
  "sensitive": true,
  "settings": {
    "holdHours": 24
  }
}
```

</details>

<details open><summary>Output</summary>

```json
{
  "exposure": "high",
  "reasons": [
    "stolen from someone who handles restricted data",
    "reported stolen",
    "the owner handles restricted data"
  ],
  "title": "stolen iPhone 15 F2LX1234 (amina@example.com)",
  "caseText": ":iphone: stolen iPhone 15 F2LX1234 (amina@example.com)\nExposure high: stolen from someone who handles restricted data; reported stolen; the owner handles restricted data\nLast seen 2026-01-06T03:00:00Z at Central station\nOwner type company, last sync 2026-01-06T02:00:00Z",
  "serial": "F2LX1234",
  "removal": "wipe",
  "holdHours": 0,
  "lockUrl": "https://graph.microsoft.com/v1.0/deviceManagement/managedDevices/dev-1/remoteLock",
  "removeUrl": "https://graph.microsoft.com/v1.0/deviceManagement/managedDevices/dev-1/wipe",
  "containQuestion": "stolen iPhone 15 F2LX1234 (amina@example.com). Exposure high. Approve containment: lock the device and sign the user out of all sessions?",
  "removeQuestion": "iPhone 15 F2LX1234 is still missing. Wipe the whole device? This cannot be undone.",
  "reporterText": "We have your report about the stolen device (iPhone 15 F2LX1234). Security will contact you. Please report the theft to the police and send us the reference. You may be signed out of company applications. If you find the device, tell us before you use it.",
  "privacyText": ""
}
```

</details>

## Set it up

1. Add Register (email, dataClass) and Found (serial, foundAt) tabs.
2. Connect Microsoft Graph with DeviceManagementManagedDevices.PrivilegedOperations.All and read access to managed devices.
3. Add an Okta header credential (SSWS token), Slack, Gmail and Jira.
4. Run the form behind single sign-on and post to the webhook with a secret header.

### n8n

The workflow has 36 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Loss report webhook | webhook | yes |
| Settings | set | no |
| Check report | code | no |
| Usable report? | if | no |
| Answer unusable | respondToWebhook | no |
| Flag bad report | slack | yes |
| Answer received | respondToWebhook | no |
| List managed devices | httpRequest | yes |
| Find Okta user | httpRequest | yes |
| Read data register | googleSheets | yes |
| Build input | code | no |
| Assess the risk | code (logic.js) | no |
| Post case | slack | yes |
| Tell reporter | gmail | yes |
| Open incident | jira | yes |
| Privacy review? | if | no |
| Open privacy task | jira | yes |
| Tell privacy lead | slack | yes |
| Ask to contain | slack | yes |
| Containment approved? | if | no |
| Warn nothing contained | slack | yes |
| Lockable? | if | no |
| Lock device | httpRequest | yes |
| Has Okta account? | if | no |
| Revoke sessions | httpRequest | yes |
| Data removal advised? | if | no |
| Hold before removal | wait | no |
| Read found list | googleSheets | yes |
| Check if found | code | no |
| Still missing? | if | no |
| Note device recovered | slack | yes |
| Ask to remove data | slack | yes |
| Removal approved? | if | no |
| Remove data | httpRequest | yes |
| Confirm removal sent | slack | yes |
| Note data kept | slack | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `GRAPH_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `OKTA_AUTHORIZATION`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `HOLD_HOURS`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `OKTA_URL`, `PRIVACY_CHANNEL`, `SECURITY_CHANNEL`, `SHEET_ID`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/security-it/lost-device-response/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin lost-device-response -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/lost-device-response` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Take the report | Webhooks | Webhooks by Zapier |
| Find device and account | HTTP, Google Sheets | Webhooks, Google Sheets |
| Assess | HTTP to serve.py | Webhooks to serve.py |
| Record the case | Slack, Gmail, Jira | Slack, Gmail, Jira |
| Approve containment | Slack | Slack |
| Contain | HTTP | Webhooks by Zapier |
| Hold and recheck | Sleep, Google Sheets | Delay, Google Sheets |
| Remove data | Slack, HTTP | Slack, Webhooks |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Intune or Okta does not answer | The case is still opened as high exposure or without sign-out, and says so |
| Nobody approves containment | After 30 minutes the channel is warned that nothing was done |
| The device is offline | Intune queues the command; the message says it runs on next connection |
| The same report is sent twice | A second case and second approvals appear. Refuse the duplicate by hand |

**Running it twice.** Not deduplicated. Every destructive step needs its own approval, so a repeated report cannot act alone.

**Security and privacy.** Protect the form with single sign-on: the reporter address decides whose devices are touched. Lock, sign-out, wipe and retire each need approval.

**Limits.** Only Intune managed devices and Okta sessions. Whether Windows supports remote lock depends on the device and was not confirmed; the flow never tries it. It does not decide whether a breach is notifiable. Okta says revoking sessions does not end sessions already created inside web or native apps. Microsoft does not document $filter on userPrincipalName for managed devices; before use, query one person and check that only their devices come back.

## Measure it

- Minutes from report to lock
- Share of devices encrypted
- Devices recovered during the hold
- Privacy reviews closed within 72 hours

## Sources

- [Microsoft Graph: managedDevice resource](https://learn.microsoft.com/en-us/graph/api/resources/intune-devices-manageddevice?view=graph-rest-1.0). Fields and the lock, retire and wipe actions.
- [Microsoft Graph: wipe action](https://learn.microsoft.com/en-us/graph/api/intune-devices-manageddevice-wipe?view=graph-rest-1.0). Request and permission.
- [GDPR Article 33](https://gdpr-info.eu/art-33-gdpr/). Notification within 72 hours where feasible.
- [Prey: lost corporate laptop checklist](https://preyproject.com/resources/lost-corporate-laptop-response-checklist). The common manual approach, aimed at the first 24 hours.
