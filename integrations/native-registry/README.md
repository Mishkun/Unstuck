# Optional native Projects integration

The ordinary Inbox install does not require a Projects writer. For a workspace
managed by `pj`, leave the native options below unset. The native adapter is
for installations that already run a compatible service. This repository ships
the client; there is no public writer installer. See the [service
contract](protocol.md) for what an independent implementation needs to provide.

Set `AH_PILOT_FILES` to the absolute workspace directory and
`AH_PILOT_SERVICE` to the absolute Unix socket path. Set both or leave both
unset. Native mode uses the configured service for Projects and does not fall
back to the legacy `pj` command if that service is unavailable. The Inbox
message store is unchanged.

For the native app, a host can also supply a route JSON with `files`, `socket`,
`serviceFile`, and `sourcesFile` fields. Supply physical absolute paths. The
route file must be owned by the account running Inbox, have mode `0600`, and
have exactly one hard link. See the [Rune runtime guide](../rune/RUNTIME.md).

## Writer availability

The existing writer is an OpenCode plugin backed by a DoltLite event store.
The storage experiments do not implement this service's contract. The MIT
`pj` CLI and its companion plugins manage projects and tasks, but do not
provide this writer. The CLI's native mode is a client of an existing socket.

Publishing the existing writer requires a redistribution grant covering its
source and a release that separates its plugin and store from deployment and
migration tooling. If that release ships DoltLite artifacts, it also needs
the matching notices for the actual native build; the package metadata alone
does not establish them. See [licenses and redistribution](../../docs/licenses.md#separately-distributed-downloads).
