import type { OpenCodeClient } from "@opencode/client"

export type SenderStatus = "working" | "waiting" | "idle" | "unknown"

export function sessionActivityStatus(waiting: boolean | undefined, running: boolean | undefined, background: boolean | undefined): SenderStatus {
  if (waiting) return "waiting"
  if (waiting === undefined || running === undefined || background === undefined) return "unknown"
  return running || background ? "working" : "idle"
}

/** Pending forms and permissions belong to the sender's location, which can
 * differ from the Inbox's own directory even on the same host. */
export async function readSenderStatus(client: OpenCodeClient, sessionID: string): Promise<SenderStatus> {
  const options = {signal: AbortSignal.timeout(4500)}
  const session = await client.session.get({sessionID}, options).catch(() => undefined)
  if (!session || session.id !== sessionID) return "unknown"
  const scope = {location:{directory:session.location.directory}}
  const [form, permission, running, background] = await Promise.all([
    client.form.list(scope, options).then(r => r.data.some(f => f.sessionID === sessionID)).catch(() => undefined),
    client.permission.request.list(scope, options).then(r => r.data.some(p => p.sessionID === sessionID)).catch(() => undefined),
    client.session.active(options).then(r => r[sessionID]?.type === "running").catch(() => undefined),
    client.experimental.job.list({sessionID, status:"running"}, options)
      .then(jobs => jobs.some(j => j.sessionID === sessionID && j.status === "running")).catch(() => undefined),
  ])
  const waiting = form || permission || (form === false && permission === false ? false : undefined)
  return sessionActivityStatus(waiting, running, background)
}
