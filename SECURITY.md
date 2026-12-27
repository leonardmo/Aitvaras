# Security policy

Aitvaras handles personal data (chats, memory, project files), so
security reports are taken seriously.

## Reporting

Please report vulnerabilities privately via
[GitHub security advisories](https://github.com/leonardmo/Aitvaras/security/advisories/new),
not as a public issue. Include steps to reproduce with synthetic data. You
can expect a reply within a week.

## Scope

In scope:

- ways to make Aitvaras perform a side effect without passing the autonomy
  policy, or without an activity-log entry
- any path to sending mail, or around the sandbox
- prompt injection from mail, web or note content that reaches tools
- secrets ending up outside the OS secret store (database, logs, files)
- data leaving the user's devices other than to a cloud model or agent they chose
- an unpaired or removed device reaching another one

Only the latest `main` is supported.
