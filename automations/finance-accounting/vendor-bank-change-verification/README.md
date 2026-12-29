# Verification of supplier bank changes

Stops payments to a supplier the moment a new bank account is saved in ERPNext, gathers the evidence, and releases the money only after a call to a number already on file and a second person's approval.

![Flow of Verification of supplier bank changes: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Finance and accounting](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** fraud, accounts-payable, erpnext, vendor-master, approvals

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/finance-accounting/vendor-bank-change-verification/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin vendor-bank-change-verification` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A supplier writes that their bank has changed. The email looks right, sits in the right thread, and has a new account number on the letterhead. Sometimes the supplier's real mailbox has been taken over. A clerk types the account in, the next payment run pays it, and the real supplier calls three weeks later to ask for the money. Most firms have a rule to call back. It fails when the clerk is busy, calls the number in the email, or takes a call from the fraudster as proof. Nothing stops the payment while the question is open.

**Who it helps:** Accounts payable teams, Finance controllers, Firms with a small finance team, where one person can do too much.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| The new account is live as soon as someone saves it | The account is off and the supplier's payments are held within seconds of saving |
| The caller uses the phone number in the email | The caller gets the number from the contact record, and only if that record was not changed in the last 30 days |
| Warning signs sit in five places, and nobody looks at all of them | Email, domain age, employee accounts, other suppliers and past payments are checked and listed in one message |
| Fraud is noticed when the supplier asks for the money | If money already went to a suspect account, treasury is told to call the bank in the same run |

## How it works

**Trigger.** ERPNext calls the flow each time a bank account is created or changed. The flow reads the record itself, so a forged call can only cause a check.

1. **Catch the change** (trigger). Reads the saved account and compares it with the log. Details already approved pass. Details under check that someone switched on are switched off and reported.
2. **Stop the money** (action). Opens a case, puts the supplier's payments on hold and disables the new account. Invoices can still be booked.
3. **Gather evidence** (fetch). Reads the contact, earlier accounts, other parties and employees with the same account, payments already made, and open invoices.
4. **Find the request** (fetch). Finds the email behind the change. Reads its DMARC result and Reply-To, and looks up when the sender's domain was registered.
5. **Read the wording** (ai). Claude lists the account numbers, phone numbers and pressure in the email. It gives no opinion on whether the email is genuine.
6. **Judge the change** (logic). Sorts the findings into red, amber and correction. One red stops the change. No result skips the call.
7. **Confirm by phone** (human). Accounts payable calls the number on file. With amber findings a controller calls instead.
8. **Approve the change** (human). A second person in another channel approves. With amber findings that is the CFO.
9. **Release** (action). Checks that the account was not edited since the call, switches it on, lifts the hold and writes to the supplier at the address on file.
10. **Handle fraud** (action). Alerts security, opens an incident, and asks treasury to recall any payment already made.
11. **Keep the log** (store). Every opening, approval, rejection, correction and bypass is a new row.

### Decision rules

- Every new or edited supplier account is called and approved. A clean result changes who does it, never whether it is done, because a taken-over mailbox passes every email check.
- Red, so stopped at once: the account is on file for another supplier or an employee, or money already went to it before it was verified.
- Red: the sender's domain imitates the one on file (same name with another ending, contains it, or at most two letters differ), or is unknown and less than 90 days old.
- Red: an email from the supplier's own domain fails DMARC, or the email asks you not to call.
- Amber, so more senior people decide: unknown sender, no DMARC result, Reply-To at another domain, pressure, a phone number in the email that is not on file, another holder name, another country, or no request email at all.
- Correction: the IBAN fails its ISO 13616 checksum, or there is no account number. It goes back to the person who entered it. Red findings come first.
- A phone number counts as safe only if the contact record is unchanged for 30 days. Fraudsters often change the phone number first and the account later.
- No answer within 48 hours counts as no. Payments stay on hold and security gets an incident.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `account` | {name, holder, bank, number, iban, enteredBy, fingerprint} | ERPNext Bank Account | yes | The fingerprint shows whether the details were edited later |
| `supplier` | {name, displayName, emails, heldBefore} | ERPNext Supplier | yes |  |
| `contact` | {name, phone, email, modified} | ERPNext Contact | no | The supplier's primary contact. The only source of a phone number |
| `others, reusedBy, employees` | arrays | ERPNext Bank Account and Employee | yes | Earlier accounts of this supplier, and anyone else with the same account |
| `paid, open` | arrays | ERPNext Payment Entry and Purchase Invoice | yes | Payments already sent to the account, and what is still owed |
| `email` | {address, replyTo, dmarc, domainCreated} | Gmail and RDAP | no | The newest matching message of the last 30 days |
| `reading` | {asksForChange, accountNumbers, phones, discouragesCall, pressure} | Claude | no |  |
| `settings` | object | Settings | yes | Day limits and channels |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `level` | routine, caution, fix or stop | Routing |  |
| `red, amber, fix` | arrays of text | Slack, Jira and the log | The reasons in plain words |
| `callText, approvalText` | text | Slack approvals | Only the last four digits of the account appear |
| `securityText, recallText` | text | Slack, Jira and Gmail |  |
| `supplierText` | text | Gmail | To the address on file |

### Example

Genuine sender, but the email presses for payment and offers a new phone number.

<details><summary>Input</summary>

```json
{
  "now": "2026-03-12T08:30:00.000Z",
  "settings": {
    "contactSettledDays": 30,
    "youngDomainDays": 90,
    "dueSoonDays": 3,
    "payablesChannel": "#accounts-payable",
    "controllerChannel": "#finance-controllers",
    "cfoChannel": "#cfo-approvals",
    "securityChannel": "#security-incidents",
    "freeMailDomains": [
      "gmail.com",
      "yahoo.com",
      "outlook.com",
      "hotmail.com"
    ]
  },
  "account": {
    "name": "Kilima Traders Ltd - Example Bank",
    "holder": "Kilima Traders Ltd",
    "bank": "Example Bank",
    "number": "0110045512",
    "iban": "",
    "enteredBy": "brian@example.com",
    "fingerprint": "KILIMA|KILIMATRADERSLTD|EXAMPLEBANK|001|0110045512||20260312081205000000"
  },
  "supplier": {
    "name": "KILIMA",
    "displayName": "Kilima Traders",
    "emails": [
      "accounts@kilimatraders.example",
      "asha@kilimatraders.example"
    ],
    "heldBefore": false
  },
  "contact": {
    "name": "Asha Mwangi",
    "phone": "+254 700 000 118",
    "email": "asha@kilimatraders.example",
    "modified": "2025-06-02 09:14:00.000000"
  },
  "others": [
    {
      "name": "Kilima Traders Ltd - Old Bank",
      "iban": ""
    }
  ],
  "reusedBy": [],
  "employees": [],
  "paid": [],
  "open": [
    {
      "name": "ACC-PINV-2026-00041",
      "amount": 46690,
      "due": "2026-03-15"
    },
    {
      "name": "ACC-PINV-2026-00052",
      "amount": 118300.5,
      "due": "2026-03-16"
    }
  ],
  "email": {
    "address": "accounts@kilimatraders.example",
    "replyTo": "",
    "dmarc": "pass",
    "domainCreated": "2014-05-20T00:00:00Z"
  },
  "reading": {
    "asksForChange": true,
... 10 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "level": "caution",
  "red": [],
  "amber": [
    "The email presses for a quick payment",
    "The email offers its own phone number. Do not use it"
  ],
  "fix": [],
  "phoneTrusted": true,
  "exposure": 164990.5,
  "dueSoon": 46690,
  "ending": "5512",
  "recall": false,
  "liftHold": true,
  "callChannel": "#finance-controllers",
  "approveChannel": "#cfo-approvals",
  "callText": "Bank change to verify. Kilima Traders: Example Bank, account ending 5512, held by Kilima Traders Ltd. It replaces or joins an earlier account. Entered by brian@example.com.\nPayments to this supplier are on hold. 164990.5 is open, of which 46690 is due within 3 days.\nPoints to clear up:\n- The email presses for a quick payment\n- The email offers its own phone number. Do not use it\nCall +254 700 000 118 (Asha Mwangi). This number was on file before the change.\nLet them name the payee, the bank and the last four digits before you do. Did an authorised person confirm the change? If you cannot reach anyone, leave this open and call again. After 48 hours the change is refused.",
  "approvalText": "The supplier confirmed by phone. Kilima Traders: Example Bank, account ending 5512, held by Kilima Traders Ltd. It replaces or joins an earlier account. Entered by brian@example.com.\nKnown before the call:\n- The email presses for a quick payment\n- The email offers its own phone number. Do not use it\nYou must not be the person who made the call or entered the account. Approve the account and release payments?",
  "securityText": "Possible payment diversion. Kilima Traders: Example Bank, account ending 5512, held by Kilima Traders Ltd. It replaces or joins an earlier account. Entered by brian@example.com.\n- The email presses for a quick payment\n- The email offers its own phone number. Do not use it\nPayments to this supplier are on hold. 164990.5 is open, of which 46690 is due within 3 days.\nThe new account is switched off. Do not answer the email and do not call a number from it.",
  "deniedText": "A bank change was not confirmed. The supplier denied it, or nobody finished the call in 48 hours. Kilima Traders: Example Bank, account ending 5512, held by Kilima Traders Ltd. It replaces or joins an earlier account. Entered by brian@example.com.\n- The email presses for a quick payment\n- The email offers its own phone number. Do not use it\nPayments to this supplier are on hold. 164990.5 is open, of which 46690 is due within 3 days.\nAsk the caller which it was. If the supplier denied it, treat the request as attempted fraud. Check which mailbox was used and whether the old account is still the default.",
  "fixText": "The new bank account could not be checked. Kilima Traders: Example Bank, account ending 5512, held by Kilima Traders Ltd. It replaces or joins an earlier account. Entered by brian@example.com.\nIt is switched off. Check it with the supplier, correct it, and clear Disabled when you save. That starts the check again.",
  "recallText": "Money may have gone to a fraudster. Kilima Traders: Example Bank, account ending 5512, held by Kilima Traders Ltd. It replaces or joins an earlier account. Entered by brian@example.com.\nCall our bank now on its official number. Report the payment, ask for a recall and note the case number. Then report it to the police.",
  "supplierText": "Dear Kilima Traders,\n\nWe have changed the bank account we pay you to. The new account ends in 5512.\n\nIf you did not ask for this, call us at once on the number in our contract. Please do not send bank details in a reply."
}
```

</details>

## The AI step

Lists what the request email says: account numbers, phone numbers, whether it asks for a change, discourages a call or presses for speed.

**Guardrail:** The email is passed as quoted data and the answer must fit a fixed schema. Claude's findings can add warnings. They cannot remove one, skip the call or approve.

## Set it up

1. Create the table: CREATE TABLE bank_change_log (id bigserial PRIMARY KEY, bank_account text NOT NULL, fingerprint text NOT NULL, supplier text NOT NULL, status text NOT NULL, note text NOT NULL, logged_at timestamptz NOT NULL).
2. In ERPNext, add a Webhook on Bank Account for on_update that posts the field name as JSON, with a secret header. Enter the same header in the n8n webhook credential.
3. Create an ERPNext API user that can read contacts, employees, payments and invoices, and write suppliers and bank accounts. Store the header Authorization: token KEY:SECRET as a Header Auth credential.
4. Give each supplier a primary contact with a phone number taken from the contract. Without it every call needs the paper file.
5. Connect the Gmail account that receives supplier mail. Choose three Slack channels with different members for accounts payable, controllers and the CFO, and one for security.
6. Accounts that exist today are not in the log, so the next edit of one starts a check. That is safe, but tell the team to expect it.

### n8n

The workflow has 55 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Bank account saved | webhook | yes |
| Settings | set | no |
| Read bank account | httpRequest | yes |
| Fingerprint | code | no |
| Read case history | postgres | yes |
| Classify the event | code | no |
| What happened? | switch | no |
| Switch it off again | httpRequest | yes |
| Report the bypass | slack | yes |
| Log the bypass | postgres | yes |
| Read supplier | httpRequest | yes |
| Open case | postgres | yes |
| Hold supplier payments | httpRequest | yes |
| Switch the account off | httpRequest | yes |
| Read contact | httpRequest | yes |
| Read earlier accounts | httpRequest | yes |
| Find the account elsewhere | httpRequest | yes |
| Check employees | httpRequest | yes |
| Find payments already made | httpRequest | yes |
| Read open invoices | httpRequest | yes |
| Wait for all records | merge | no |
| Write the search | code | no |
| Search the mailbox | httpRequest | yes |
| Request found? | if | no |
| Read message | httpRequest | yes |
| Unpack message | code | no |
| Look up sender domain | httpRequest | yes |
| Read the wording request | httpRequest | yes |
| Read the wording | code | no |
| Build input | code | no |
| Judge the change | code (logic.js) | no |
| Route by level | switch | no |
| Confirm by phone | slack | yes |
| Did they confirm? | if | no |
| Approve the change | slack | yes |
| Approved? | if | no |
| Report refusal | slack | yes |
| Read it again | httpRequest | yes |
| Still the same? | if | no |
| Report late edit | slack | yes |
| Log approval | postgres | yes |
| Switch the account on | httpRequest | yes |
| Was the hold ours? | if | no |
| Release the hold | httpRequest | yes |
| Announce release | slack | yes |
| Email on file? | if | no |
| Tell the supplier | gmail | yes |
| Alert security | slack | yes |
| Report denial | slack | yes |
| Open incident | jira | yes |
| Log rejection | postgres | yes |
| Already paid? | if | no |
| Ask treasury to recall | gmail | yes |
| Return to sender | gmail | yes |
| Log correction | postgres | yes |

</details>

### Python and Rust

Set `ANTHROPIC_API_KEY`, `DATABASE_URL`, `ERPNEXT_TOKEN`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `BANK_CHECK_RULES`, `ERPNEXT_URL`, `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `TREASURY_EMAIL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/finance-accounting/vendor-bank-change-verification/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --features claude --bin vendor-bank-change-verification -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/vendor-bank-change-verification` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Catch the change | Custom webhook | Webhooks by Zapier |
| Stop the money | HTTP | Webhooks by Zapier |
| Gather evidence | HTTP | Webhooks by Zapier |
| Find the request | Gmail, HTTP | Gmail, Webhooks |
| Read the wording | Anthropic Claude | Anthropic Claude |
| Judge the change | HTTP to serve.py | Webhooks to serve.py |
| Confirm by phone | Slack | Slack |
| Approve the change | Slack | Slack |
| Release | HTTP, Gmail | Webhooks, Gmail |
| Handle fraud | Slack, Jira, Gmail | Slack, Jira, Gmail |
| Keep the log | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Someone switches the account on by hand during the check | It is switched off again, security is told who did it, and the log keeps a row |
| The account is edited between the call and the approval | The approval does not count, and security is told. The edit itself starts a new check |
| The supplier's domain has no public registration record | The age is unknown and is not used |
| Gmail, ERPNext or another lookup is down | The run stops after the hold is in place, so nothing is paid. In n8n, retry the failed execution. In Python and Rust, rerun with --approve retry, which answers no question and only resumes the open case |
| Claude refuses or gives no usable answer | The change becomes amber, and the controller is told to read the email |
| The email tells Claude to report the change as safe | Claude can only fill in five fields, none of which can approve anything. The call and the second approval always follow |
| The supplier was on hold before the check | The hold is widened to everything and is not lifted afterwards. The release message says so |

**Running it twice.** Each case is tied to a fingerprint of the supplier, holder, bank, branch, account and creation time. A refused account can be asked about again if you delete it and enter it anew. The case is logged before the flow updates ERPNext, so its own updates do not start a second check. Two saves within the same second can open two cases. Both then need the same call.

**Security and privacy.** The callback number never comes from the email. Slack, Jira and emails show only the last four digits. The text of the email, with any account number in it, goes to Claude. The log holds full account numbers, so restrict who can read it. The ERPNext API user needs write access to suppliers and bank accounts. People who enter accounts should not have the approver's channel.

**Limits.** n8n cannot prove that the caller and the approver are two people. Keep the channels apart and check the log. It works on ERPNext only, so a payment file already exported or a payment typed into the bank's own site is not stopped. It does not ask the bank who owns the account. The email search takes the newest message that mentions the supplier and a bank account, which may not be the request. Python and Rust have no timer, so an open question waits until someone answers it with --approve or --reject.

## Measure it

- Share of bank changes confirmed on a number already on file
- Hours from request to release
- Changes stopped and the open amount behind them
- Accounts switched on without approval

## Sources

- [FBI IC3: Business Email Compromise, the $50 billion scam](https://www.ic3.gov/PSA/2023/psa230609). Scale of the losses, checking account changes through a second channel, and calling the bank at once for a recall.
- [J.P. Morgan: When callbacks go wrong](https://www.jpmorgan.com/insights/cybersecurity/business-email-compromise/when-callbacks-go-wrong). Why callbacks fail: incoming calls, numbers from the email, the wrong person, and controls assumed to have been followed.
- [Bitdefender: Vendor bank detail verification template](https://www.bitdefender.com/en-us/blog/hotforsecurity/vendor-bank-detail-verification-template). The manual version of this process: hold, call, let the supplier state the last four digits, second approver.
- [RFC 9083: JSON responses for RDAP](https://datatracker.ietf.org/doc/rfc9083/). The registration event that gives a domain's age.
- [Gmail API: users.messages.get](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/get). Reading the full message with its headers.
