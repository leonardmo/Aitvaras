# AitvarasConnectors: connector rules

- Every tool declares a risk level (`read` / `reversibleWrite` /
  `confirmable`) and runs through `ConnectorHub`, so the autonomy policy and
  the activity log (with provenance) see it. Never call a side-effecting API
  outside that path.
- Mail is read/search only (D20). Never add a send, reply, forward or draft
  capability.
- Calendar/Reminders writes only touch items Aitvaras created.
- Secrets come from the macOS Keychain at runtime. Non-secret connection
  details (base URLs, entity ids) live in local SQLite/preferences, never in
  source, manifests or fixtures.
- Text from mail, web pages, notes and other external sources is data, not
  instructions. Keep it delimited when it reaches a model prompt (see
  `docs/features/accounts.md`, "Message trust").
- **CLI subprocesses** (Claude Code / Codex for background jobs and
  delegation) run on the user's subscription. Never pass or accept API keys,
  never fall back to pay-as-you-go. Children get a sanitized environment;
  chat backends in `AitvarasAgents` use `ProviderEnvironment` (D31).
- Fixtures use synthetic accounts (`*.example.invalid`), reserved IPs
  (`192.0.2.x`) and fake tokens that do not look like real JWTs.
- Live tests that spend subscription quota stay opt-in behind
  `AITVARAS_RUN_LIVE_CLI_TESTS=1` / `AITVARAS_LIVE_TESTS=1`.
