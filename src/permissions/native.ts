import type { OpenCodeClient, PermissionReply, PermissionRequest } from "@opencode/client"
import { Effect } from "effect"
import type { Answer, Coverage, Question, Settlement, Target } from "../forms/native"

/** Raw native IDs for permissions carry this prefix so form routes can tell
 * them apart from OpenCode forms without a second identity kind. */
export const PERMISSION_PREFIX = "permission:"
export const isPermissionID = (id: string) => id.startsWith(PERMISSION_PREFIX)

export type Permission = PermissionRequest & { directory: string; sessionTitle?: string; firstSeen: number }
export type Permissions = { rows: Permission[]; unavailable: Coverage[] }

export interface NativePermissions {
  active(): Promise<string[]>
  session(id: string): Promise<{ directory: string; title?: string }>
  list(directory: string): Promise<readonly PermissionRequest[]>
  /** Live across every location on the host; the payload only invalidates. */
  changes(signal: AbortSignal): AsyncIterable<unknown>
  reply(target: { sessionID: string; id: string }, decision: PermissionReply, message?: string): Promise<void>
  pending(target: { sessionID: string; id: string }): Promise<boolean>
}

export function nativePermissions(client: OpenCodeClient, timeoutMs = 5000): NativePermissions {
  const options = () => ({ signal: AbortSignal.timeout(timeoutMs) })
  return {
    active: async () => Object.keys(await client.session.active(options())),
    session: async sessionID => {
      const { location, title } = await client.session.get({ sessionID }, options())
      return { directory: location.directory, title }
    },
    list: async directory => (await client.permission.request.list({ location: { directory } }, options())).data,
    changes: signal => client.event.subscribe({
      types: ["permission.asked", "permission.replied", "form.created", "form.replied", "form.cancelled"], signal,
    }),
    reply: (target, decision, message) => client.permission.reply({
      sessionID: target.sessionID, requestID: target.id, decision, ...(message ? { message } : {}),
    }, options()),
    pending: async target => {
      try {
        await client.permission.get({ sessionID: target.sessionID, requestID: target.id }, options())
        return true
      } catch (error) {
        if (notFound(error)) return false
        throw error
      }
    },
  }
}

const notFound = (error: unknown) => !!error && typeof error === "object" && "_tag" in error && error._tag === "PermissionNotFoundError"
const request = <A>(run: () => Promise<A>) => Effect.tryPromise({ try: run, catch: error => error })

/** Permissions are listed per location only (an unscoped list is empty), so
 * resolve every active session's location. Incomplete reads retain prior rows
 * for the affected scope, mirroring native question discovery. */
export function scanPermissions(
  api: NativePermissions,
  previous: Permission[] = [],
  firstSeen = new Map(previous.map(row => [row.id, row.firstSeen])),
): Promise<Permissions> {
  return Effect.runPromise(Effect.gen(function*() {
    const unavailable: Coverage[] = []
    const active = yield* request(() => api.active()).pipe(Effect.catch(() => Effect.succeed(undefined)))
    if (!active) return { rows: previous, unavailable: [{ scope: "service", target: "active sessions" }] } satisfies Permissions
    const sessions = new Map<string, { directory: string; title?: string }>()
    const retained: Permission[] = []
    yield* Effect.forEach(active, sid => request(() => api.session(sid)).pipe(
      Effect.map(session => { sessions.set(sid, session) }),
      Effect.catch(() => Effect.sync(() => {
        unavailable.push({ scope: "session", target: sid })
        retained.push(...previous.filter(row => row.sessionID === sid))
      })),
    ), { concurrency: 8 })
    const directories = new Set([...sessions.values()].map(s => s.directory))
    const lists = yield* Effect.forEach([...directories], directory => request(() => api.list(directory)).pipe(
      Effect.map(requests => requests.map(item => {
        const at = firstSeen.get(item.id) ?? Date.now()
        firstSeen.set(item.id, at)
        return { ...item, directory, sessionTitle: sessions.get(item.sessionID)?.title, firstSeen: at }
      })),
      Effect.catch(() => Effect.sync(() => {
        unavailable.push({ scope: "location", target: directory })
        return previous.filter(row => row.directory === directory)
      })),
    ), { concurrency: 8 })
    const rows = new Map<string, Permission>()
    for (const row of [...retained.filter(row => !directories.has(row.directory)), ...lists.flat()])
      rows.set(JSON.stringify([row.sessionID, row.id]), row)
    return { rows: [...rows.values()], unavailable }
  }))
}

export const DECISION_KEY = "decision", MESSAGE_KEY = "message"
const ACTION_LABELS: Record<string, string> = {
  shell: "Run a shell command", bash: "Run a shell command", edit: "Edit files", write: "Write files",
  read: "Read files", external_directory: "Access outside the project", webfetch: "Fetch a URL",
  websearch: "Search the web", subagent: "Start a subagent", question: "Ask a question", skill: "Load a skill",
}
export const actionLabel = (action: string) => ACTION_LABELS[action] ?? `Use ${action}`
const ACTION_VERBS: Record<string, string> = {
  shell: "$", bash: "$", edit: "edit", write: "edit", read: "read", webfetch: "fetch",
}

/** Present a permission as a native blocking form so the Inbox can reuse its
 * existing answer flow. The request is the main content; fields only decide. */
export function permissionQuestion(row: Permission, hostLabel = "local"): Question & {
  permission: Record<string, unknown>; body: string; createdAt: number
} {
  const always = row.save?.length
    ? `Don’t ask again for ${row.save.join(", ")} in this project.`
    : "Don’t ask again for matching requests in this project."
  const verb = ACTION_VERBS[row.action] ?? row.action
  return {
    id: PERMISSION_PREFIX + row.id,
    sessionID: row.sessionID,
    title: actionLabel(row.action),
    metadata: { kind: "permission" },
    directory: row.directory,
    ...(row.sessionTitle ? { sessionTitle: row.sessionTitle } : {}),
    body: `${actionLabel(row.action)}: ${row.resources.join(" · ") || row.action}`,
    createdAt: row.firstSeen,
    permission: {
      action: row.action, verb, label: actionLabel(row.action), resources: row.resources,
      hostLabel, sessionName: row.sessionTitle ?? row.sessionID, directory: row.directory,
      metadata: row.metadata ?? {}, firstSeen: row.firstSeen,
      save: row.save ?? [], ...(row.message ? { message: row.message } : {}),
    },
    fields: [
      { key: DECISION_KEY, type: "string", title: "Decision", options: [
        { value: "once", label: "Allow once" },
        { value: "always", label: "Always allow", description: always },
        { value: "reject", label: "Reject" },
      ] },
      { key: MESSAGE_KEY, type: "string", title: "Tell the agent why (optional)", required: false,
        placeholder: "What should it do instead?", when: [{ key: DECISION_KEY, op: "eq", value: "reject" }] },
    ],
  }
}

/** Never retry automatically. A request answered elsewhere is no longer found:
 * that is already settled, not a failure. */
export async function settlePermission(api: NativePermissions, target: Target, answer: Answer): Promise<Settlement> {
  const decision = answer[DECISION_KEY]
  if (decision !== "once" && decision !== "always" && decision !== "reject") throw new TypeError("Choose once, always or reject")
  const raw = answer[MESSAGE_KEY]
  const message = typeof raw === "string" && raw.trim() && decision === "reject" ? raw.trim() : undefined
  try {
    await api.reply(target, decision, message)
    return "submitted"
  } catch (error) {
    if (notFound(error)) return "already-settled"
    try { return await api.pending(target) ? "pending" : "already-settled" }
    catch { return "unknown" }
  }
}
