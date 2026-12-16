import { createHash } from "node:crypto"
import { Effect } from "effect"
import { z } from "zod"
import { identity } from "../../src/federation/aggregate"
import type { configuredInbox } from "../../src/federation/configured"

type Inbox = Awaited<ReturnType<typeof configuredInbox>>
type Row = { agent?: string; id: string; title: string; updatedAt: number }
type Admission = { status: "admitted"; inputID: string }
const nativeID = /^ses_[A-Za-z0-9]+$/
export class SessionTargetError extends Error {}
export const sessionSendInput = z.strictObject({
  sessionID: z.string().min(1),
  text: z.string().refine(value => value.trim().length > 0),
  requestID: z.string().min(1).max(256),
})

// Bound discovery and all pages together. A failed scan is not an authoritative
// empty (or truncated) host, even if its first page was available.
function readHost(inbox: Inbox, host: string) {
  return Effect.runPromise(Effect.tryPromise(async signal => {
    const { client } = await inbox.get(host)
    const rows = new Map<string, Row>()
    const seen = new Set<string>()
    let cursor: string | undefined
    do {
      signal.throwIfAborted()
      // The service binds selection and ordering to the cursor after page one.
      const page = await client.session.list({
        limit: 100, ...(cursor ? { cursor } : { parentID: null, archived: false, order: "desc" }),
      }, { signal })
      for (const session of page.data) {
        if (session.parentID || session.time.archived != null) continue
        const updatedAt = session.time.updated
        if (!nativeID.test(session.id) || !Number.isSafeInteger(updatedAt)) throw Error("Invalid session metadata")
        const id = identity(host, "session", session.id)
        const previous = rows.get(id)
        if (!previous || previous.updatedAt < updatedAt)
          rows.set(id, { id, ...(session.agent?.trim() ? { agent: session.agent.trim() } : {}), title: session.title?.trim() || session.id, updatedAt })
      }
      cursor = page.cursor.next ?? undefined
      if (cursor && seen.has(cursor)) throw Error("Repeated session cursor")
      if (cursor) seen.add(cursor)
    } while (cursor)
    return [...rows.values()]
  }).pipe(Effect.timeout(5000)))
}

export function sessionSource(inbox: Inbox) {
  const admissions = new Map<string, { fingerprint: string; result: Promise<Admission> }>()
  return {
    async list() {
      const results = await Promise.allSettled(inbox.sources.map(source => readHost(inbox, source.id)))
      const sessions: Row[] = [], unavailable: string[] = []
      for (const [index, result] of results.entries()) {
        if (result.status === "fulfilled") sessions.push(...result.value)
        else unavailable.push(inbox.sources[index].label)
      }
      if (inbox.configurationWarning) unavailable.push("Remote")
      sessions.sort((a, b) => b.updatedAt - a.updatedAt || a.id.localeCompare(b.id))
      return { sessions, unavailable }
    },
    async send({ host, id }: { host: string; id: string }, text: string, requestID: string) {
      if (!nativeID.test(id)) throw new SessionTargetError("Invalid session ID")
      const key = JSON.stringify(["session-send", host, id, requestID])
      const inputID = "msg_" + createHash("sha256").update(key).digest("hex").slice(0, 26)
      const fingerprint = createHash("sha256").update(text).digest("hex")
      const previous = admissions.get(inputID)
      if (previous) {
        if (previous.fingerprint !== fingerprint) throw new SessionTargetError("Request ID already used with different text")
        return previous.result
      }
      // Only a failed preflight is safe to forget. Once prompt starts, keep
      // even an unknown outcome and let Core fence the ID across restarts.
      const result = (async (): Promise<Admission> => {
        const client = await Effect.runPromise(Effect.tryPromise(async signal => {
          const { client } = await inbox.get(host)
          signal.throwIfAborted()
          const session = await client.session.get({ sessionID: id }, { signal })
          if (session.id !== id || session.parentID || session.time.archived != null) throw Error()
          return client
        }).pipe(Effect.timeout(5000))).catch(() => {
          admissions.delete(inputID)
          throw new SessionTargetError("Could not verify an available session on its host")
        })
        const admitted = await client.session.prompt({
          sessionID: id, id: inputID, text, delivery: "queue",
        }, { signal: AbortSignal.timeout(15000) })
        if (admitted.id !== inputID || admitted.sessionID !== id || admitted.payload.text !== text)
          throw Error("Session admission unconfirmed")
        return { status: "admitted", inputID }
      })()
      admissions.set(inputID, { fingerprint, result })
      return result
    },
  }
}
