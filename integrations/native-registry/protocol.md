# Native Projects client contract

The client sends HTTP `POST /command` over the configured Unix socket. The
JSON request is `{"operation":"ping","payload":{"files":"/absolute/workspace"}}`.
Success is HTTP 200 with `{"ok":true,"result":…}`; errors carry
`{"ok":false,"error":"message"}`. Use a socket owned by the account running
Inbox, in an owner-only directory. This transport trusts that local account.
Inbox bounds replies to 16 MiB and does not retry timed-out writes.

The `files` field identifies the workspace. Project paths are relative to that
workspace and start with `projects/` or `.archived/`, with no empty, `.` or
`..` components. Session IDs have the form `ses_` followed by alphanumerics.

## Operations used by Inbox

All payloads below also include `files`.

| Operation | Additional payload fields | Result |
| --- | --- | --- |
| `ping` | None | `{files, writer}`: canonical workspace path and numeric Core process ID. |
| `consumer.projects.list` | Boolean `archived`; optional `session` and `membersOnly` | Array of project rows. With `membersOnly`, rows contain `path`, `name`, and `sessions` with at least each member's `id`. |
| `consumer.projects.get` | `path` | One full project row. |
| `consumer.projects.create` | `slug`, `title` | `{project: "projects/<slug>"}`. The real project directory must exist and be readable by the time the receipt arrives. |
| `consumer.projects.link` | `path`, `sessionID`, optional `title`, boolean `main` | The client rereads the project to confirm the membership and, when requested, the main session designation. |
| `consumer.work.list` | None | `{states, parked}`. Each state row contains `path`, `state` and optional `until`. Each parked row contains `path`, `sessions` and optional `until`. |
| `consumer.work.change` | `path`, `expected`, `action`, `confirmed: true`, optional `until` | `{state}` or `{rejected: "message"}`. A successful park also returns `parked: {path, sessions, until?}` and can report `shared: true`. |
| `consumer.context.get` | `path` | Work context. |
| `consumer.context.change` | `path`, `field` (`goal` or `fear`), `value` (`null`, `{custom: "text"}` or `{option: <context line>}`) | Updated work context or `{rejected: "message"}`. |

A full project row includes `path`, `name`, `status`, optional
`mainSessionID`, `sessions: [{id, title}]`, `tasks`, and
`taskCounts: {open, in_progress, closed}`. Each task has `id`, `title`,
`status` (one of those three count keys), `deps` (task IDs), and
`claimed_by_sessions` (session IDs).

Work states are `active`, `parked`, `done` and `dropped`. The action
`park`, `resume`, `settle` or `drop` selects the corresponding new state.
Check `expected` as part of the write. `until` is a Unix timestamp in
milliseconds for parking. The parked session scope must exclude sessions
shared with another project: Inbox uses that scope to decide which agents it
can interrupt.

Work context contains `goals` and `fears` arrays, with optional selected
`goal` and `fear` lines and optional `doneWhen` text. Lines contain
`text`, `source` and optional `reason`.

## Core identity and verification

Before mutations or captain follow-ups, the Projects client checks the local
OpenCode registration (from `ASYNC_INBOX_SERVICE_FILE` or the normal Core
registration) and verifies that `ping.writer` equals that registration's PID,
that `ping.files` is the canonical workspace and that the Core URL and
authentication match. An independent daemon returning its own PID cannot pass
this check; the existing implementation serves the socket in the registered
Core process. See [the client check](../../src/projects/source.ts).

This is the Inbox consumer interface. Agent task operations, fork attachment,
native settlement forms, synchronization and migration require the
corresponding provider features. The Inbox settlement tools intentionally
leave native settlement to the provider.

From the repository root, after installing dependencies:

```sh
bun test tests/projects/native-opt-in.test.ts tests/plugin/native-projects.test.ts
```

These fixtures start disposable sockets and use invented projects and
sessions. They check consumer behavior and Core identity rejection with a
test service. They do not verify a storage writer or a live deployment.
