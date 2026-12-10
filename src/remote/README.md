# Private remote inbox transport

Configuration: `$XDG_CONFIG_HOME/opencode/async-inbox-sources.json`, default
`~/.config/opencode/async-inbox-sources.json`.

```json
{
  "remote": {
    "label": "example-host",
    "sshHost": "example-host",
    "directory": "/absolute/path/to/workspace"
  }
}
```

Use an SSH host alias or DNS name in `sshHost`. Set the user, identity and
address family for that host in your SSH configuration. An existing known-host
entry and remote `python3` on the noninteractive PATH are required.
The source directory is the remote OpenCode location, not the plugin checkout.

## Integration

```ts
import { readRemoteSource, remoteEndpoint, closeRemoteTransports } from "../remote"

const source = await readRemoteSource()
try {
  if (source) {
    const connection = await connect(source.directory, await remoteEndpoint(source))
    // Reuse connection / its authenticated SDK for reads, actions, and events.
  }
} finally {
  await closeRemoteTransports()
}
```

Keep the transport open throughout a pane's lifetime; close after unsubscribing
on pane exit. One-shot counts must use the same `finally` cleanup. No service is
started. Missing configuration means local-only; invalid configuration throws a
generic error.

## Transport and failure behavior

- One SSH process multiplexes HTTP requests and SSE over encrypted stdio.
  There is no `-L`, `-R`, `-D`, remote listener, control socket, or persistent daemon.
  A short-lived counts invocation uses one SSH connection, not a discovery SSH
  plus a separate tunnel. Repeated calls in one process share that connection.
- The SDK gets a random-token-authenticated endpoint bound to `127.0.0.1`.
  The remote helper reads the existing service descriptor before **each request**
  and inserts service authentication inside that process. Remote credentials do
  not enter local SDK state, command arguments, output, or files.
- The descriptor must be an owner-owned regular non-symlink file, with an HTTP
  loopback address and a password. The default remote descriptor is
  `$XDG_STATE_HOME/opencode/service.json` or `~/.local/state/opencode/service.json`.
- Port/password rotation keeps the local endpoint stable. A dropped SSH channel
  fails in-flight calls and reconnects on the next request. Mutations are never
  replayed automatically; callers retain their unknown-outcome policy.
- SSH uses batch mode, strict host-key checking, configured identities only,
  no agent/X11 forwarding or ambient control connection, and bounded connection
  and keepalive timeouts. Its stderr is discarded. The macOS system SSH binary
  is used directly, so a GUI PATH of `/usr/bin:/bin` is sufficient.
- Startup deadline: 3.5 s, SSH connection timeout: 2 s. Ordinary HTTP request deadline: 15 s. SSE remains open
  until cancellation/disconnection. Close destroys local sockets and terminates
  SSH, escalating after 250 ms, with a 500 ms maximum cleanup wait.

## Verification

`bun test tests/remote/transport.test.ts` exercises a real local Python bridge
and mock authenticated HTTP services; no real service/configuration is modified.
It covers configuration validation, SSH arguments, auth, loopback binding,
descriptor rotation, missing/unsafe descriptors, channel reconnect,
non-replayed interrupted POST, live SSE, request timeout, and bounded close.

The [menu-bar integration](../../integrations/menubar/README.md) keeps the
transport open across polls to reuse the SSH connection and SDK endpoint.
