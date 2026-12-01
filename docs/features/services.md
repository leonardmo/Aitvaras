# Services (later)

Decision: D26. Not built in the first iterations. The core reserves the
runtime slot, trigger sources and data model now so this can be added
without restructuring.

## What a service is

- **Kinds**
  - **Web:** long-running, serves pages and an API (e.g. a personal
    dashboard).
  - **Process:** runs in the background.
  - **Job:** runs and exits.
- **Triggers**
  - schedule
  - file change
  - app event: new mail, chat finished, …
  - device event: arrived somewhere, charging, connected to a network, …
  - incoming HTTP or webhook
- **Placement:** a home device that runs it and owns its logs and data. Any
  capable device is possible; long-running services default to the server.
  Definitions replicate (D8).
- **Permissions:** which tools, capabilities, secrets and folders it may use,
  declared up front.

## How code runs

| Where | How |
|---|---|
| Desktop and server | native processes (Python, Node, shell, …) supervised by the core: start, restart with backoff, logs, secrets injected as environment |
| Every device (incl. phones) | scripts in a JavaScript engine embedded in the core, calling Aitvaras tools and capabilities directly |
| Android extra | system triggers and actions, and possibly bundled interpreters (depends on the Android spike) |

## Self-hosted pages

Web services work much like hosted artifact pages:
- **Each version is a bundle of files.** Every update is a new version, and
  old versions stay.
- **One isolated origin per service.** A page can't reach other services or
  the app.
- **Declared capabilities only:** storage, asking a model, tools.
- **Storage:** a small private data store per service (key-value plus SQLite).
- **Opening it:**
  - **Native apps** open pages in a built-in web view through the mesh (no
    login).
  - **Browsers** need the passkey login behind the user's proxy (D9).

## Lifecycle and monitoring

- **Created and changed only through proposals** (D16). The card shows
  triggers, placement and permissions. Runtime actions pass policy.
- **The Services page shows:**
  - state: running / stopped / crashed / failed
  - next run, last run with result and duration
  - restart count, log tail, resource use
- **Failures notify loudly.** **Diagnose** hands the logs to an agent, which
  answers with a fix proposal.
