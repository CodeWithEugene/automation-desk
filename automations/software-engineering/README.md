# Software engineering

Pull requests, releases, tests and repository upkeep.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [CI failure classifier](ci-failure-classifier/) | Reads each failed GitLab pipeline, says whether every job failed because of the code, the runner, memory or a dependency, retries only what a retry can fix, and tells the right people. | webhook |
| [CODEOWNERS gap check](codeowners-gap-check/) | Each week, measures which files have no code owner, which CODEOWNERS lines GitHub silently skips and which teams are too small, then proposes one new owner as a pull request. | schedule |
| [Database migration safety check](db-migration-safety-check/) | Reads the SQL migrations in a pull request, flags statements that lock or destroy, grades them by the real size of each table and holds the merge until a database reviewer approves. | webhook |
| [Risk gate for dependency update pull requests](dependency-update-risk-gate/) | Grades each update from Renovate or Dependabot using version change, release age, publisher, install scripts, known vulnerabilities and checks, then approves the safe ones, asks about the doubtful and blocks the dangerous. | webhook |
| [Documentation drift check for pull requests](docs-drift-detector/) | Finds documentation lines that still mention a setting, option, route or file a pull request removes, has Claude judge each one with a quoted proof, and sets a commit status. | webhook |
| [Flaky test quarantine with a way back](flaky-test-quarantine/) | Finds tests that both pass and fail on the same commit, keeps real breakage out, quarantines the flaky ones after a yes, releases them when stable and chases the ones left to rot. | schedule |
| [New issue triage with duplicate and security checks](issue-triage-labeler/) | Classifies each new GitHub issue, checks the answer against the repository's labels and search results, keeps possible vulnerabilities private and asks for missing details. | webhook |
| [Pull request reviewer assignment by ownership and load](pr-reviewer-assignment/) | Picks reviewers for a new pull request from CODEOWNERS, open review load, holidays and risk, explains the choice, and tells a lead when nobody suitable is free. | webhook |
| [Preview environment cleanup](preview-environment-cleanup/) | Each morning, finds preview environments whose pull request is finished or idle, warns the author, scales idle ones to zero and deletes finished ones, with their database branches, after a person approves. | schedule |
| [Release notes from merged pull requests, checked and approved](release-notes-builder/) | When a version tag is pushed, collects the pull requests in that range, has Claude write user-facing sentences, checks them, saves a draft release and publishes it after a yes. | webhook |
| [Next semantic version and release pull request](semantic-version-bump/) | On every push to main, works out the next version from the commits since the last tag, questions it when public files disappeared, and keeps one release pull request up to date. | webhook |
| [Stale feature flag cleanup](stale-feature-flag-cleanup/) | Each week, sorts temporary LaunchDarkly flags into those to remove from code, those safe to archive and those to look into, opens issues and archives only after approval. | schedule |
| [Stale pull request reminders that find who has the next move](stale-pr-nudger/) | Each weekday, works out whether a quiet pull request waits on the reviewer, the author or a merge, reminds only that person, escalates when reminders fail, and closes abandoned work only after a lead agrees. | schedule |
