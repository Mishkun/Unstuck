import { Service } from "@opencode/client/service"
import { connect } from "../inbox/client"
import { readRemoteSource, remoteEndpoint, closeRemoteTransports } from "../remote"
import { aggregateInbox, type InboxSource } from "./aggregate"

export async function configuredInbox() {
  const sources: InboxSource[] = [{
    id: "local", label: "local",
    discover: async () => {
      // A dev instance (scripts/dev-instance) pins its private service registration.
      const file = process.env.ASYNC_INBOX_SERVICE_FILE || undefined
      const endpoint = await Service.discover(file ? { file } : undefined)
      if (!endpoint) throw Error("Local OpenCode unavailable")
      return connect(process.cwd(), endpoint)
    },
  }]
  let configurationWarning: string | undefined
  try {
    const source = await readRemoteSource()
    if (source) sources.push({
      id: `ssh:${source.sshHost}`, label: source.label, remote: true,
      discover: async () => connect(source.directory, await remoteEndpoint(source)),
      close: closeRemoteTransports,
    })
  } catch {
    configurationWarning = "Remote source configuration unavailable · showing local source only"
  }
  const inbox = aggregateInbox(sources)
  return {...inbox, ...(configurationWarning ? { configurationWarning } : {}),
    countSnapshot: async () => {
      const snapshot = await inbox.countSnapshot()
      return configurationWarning && snapshot.status === "ok" ? {...snapshot, status: "partial" as const} : snapshot
    },
    warning: () => [configurationWarning, inbox.warning()].filter(Boolean).join(" · ") || undefined}
}
