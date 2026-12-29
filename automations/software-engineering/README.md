# Software engineering

Pull requests, releases, tests and repository upkeep.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Pull request reviewer assignment by ownership and load](pr-reviewer-assignment/) | Picks reviewers for a new pull request from CODEOWNERS, open review load, holidays and risk, explains the choice, and tells a lead when nobody suitable is free. | webhook |
| [Preview environment cleanup](preview-environment-cleanup/) | Each morning, finds preview environments whose pull request is finished or idle, warns the author, scales idle ones to zero and deletes finished ones, with their database branches, after a person approves. | schedule |
