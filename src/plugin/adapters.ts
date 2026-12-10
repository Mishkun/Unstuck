import { execFile } from "node:child_process"
import { promisify } from "node:util"
import { resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { Plugin } from "@opencode/plugin/effect"
import { Effect } from "effect"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import type { Attribution, MessageRecord, RecordStore } from "../inbox/model"
import type { AttributionLookup } from "../inbox/application"
import type { Admit } from "../replies/service"
import type { Receipts, ReceiptStore } from "../unread/service"
import { projectEnvironment } from "../projects/environment"
import { readProjectHeaders, type ProjectActivityData } from "../projects/activity"
import { nativeProjectFiles, nativeProjectReader } from "../projects/native"
import { imageFiles } from "../replies/images"
import { GoalFork, parseGoalReadResult, type GoalReader } from "../goals/rpc"
import type { GoalDeliver } from "../goals/service"

type Context = Parameters<Parameters<typeof Plugin.define>[0]["effect"]>[0]

// Keep typed failures intact at the async domain boundary: runPromise's
// FiberFailure wrapper would hide Session.NotFoundError from admission.
export async function toPromise<A, E>(effect: Effect.Effect<A, E>, signal?: AbortSignal): Promise<A> {
  const result = await Effect.runPromise(effect.pipe(Effect.match({
    onSuccess: value => ({ ok: true as const, value }),
    onFailure: error => ({ ok: false as const, error }),
  })), { signal })
  if (!result.ok) throw result.error
  return result.value
}

export function asyncStorage(storage: Context["storage"]) {
  return {
    get: (key: string) => toPromise(storage.get(key)),
    set: (key: string, value: Parameters<Context["storage"]["set"]>[1]) => toPromise(storage.set(key, value)),
    scan: (options: Parameters<Context["storage"]["scan"]>[0]) => toPromise(storage.scan(options)),
  }
}

// Async domain mutations cannot be rolled back on interruption. Track the whole
// operation, abort admission on scope close, and drain before disposing RPC.
export class AsyncBoundary {
  readonly lifetime = new AbortController()
  private readonly pending = new Set<Promise<unknown>>()

  track<A>(run: () => Promise<A>): Promise<A> {
    if (this.lifetime.signal.aborted) return Promise.reject(new Error("Inbox plugin is closing"))
    const result = Promise.resolve().then(run)
    this.pending.add(result)
    void result.then(() => this.pending.delete(result), () => this.pending.delete(result))
    return result
  }

  effect<A>(run: (signal: AbortSignal) => Promise<A>) {
    return Effect.tryPromise({
      try: signal => this.track(() => run(AbortSignal.any([signal, this.lifetime.signal]))),
      catch: error => error,
    })
  }

  async close() {
    this.lifetime.abort()
    await Promise.allSettled([...this.pending])
  }
}

const prefix = "messages/"
export function receiptStore(native: Context["storage"]): ReceiptStore {
  const storage = asyncStorage(native)
  const key = "read-receipts/v1"
  return {
    async get() { return (await storage.get(key) as Receipts | undefined) ?? [] },
    async set(receipts) { await storage.set(key, receipts) },
  }
}
export function recordStore(native: Context["storage"]): RecordStore {
  const storage = asyncStorage(native)
  return {
    async get(id) { return await storage.get(prefix + id) as MessageRecord | undefined },
    async set(record) { await storage.set(prefix + record.messageID, record) },
    async *all() {
      let after: string | undefined
      do {
        const page = await storage.scan({ prefix, after, limit: 50 })
        for (const entry of page.entries) yield entry.value as MessageRecord
        after = page.next
      } while (after)
    },
  }
}
const run = promisify(execFile)
export function syntheticAdmission(ctx: Context): Admit {
  return async (payload, signal) => {
    const { endpoint, images, description, providerStop, ...input } = payload
    try {
      const target = { ...input, sessionID: Session.ID.make(input.sessionID), id: SessionMessage.ID.make(input.id),
        ...(providerStop ? { resume: true } : {}) }
      if (endpoint === "prompt") {
        await toPromise(ctx.session.prompt({ ...target, files: imageFiles(images ?? []) }),
          AbortSignal.any([signal, AbortSignal.timeout(8000)]))
      } else {
        await toPromise(ctx.session.synthetic({ ...target, description }),
          AbortSignal.any([signal, AbortSignal.timeout(8000)]))
      }
      return "admitted"
    } catch (error) {
      // Plugin context errors differ from HTTP-client errors. Only a definitive
      // missing destination is terminal; timeouts and unknown outcomes retry.
      if ((error as {_tag?:string})?._tag === "Session.NotFoundError") return "undeliverable"
      return "pending"
    }
  }
}
const goalForkPath = fileURLToPath(new URL("../../integrations/goal-fork", import.meta.url))
export function readGoalAttribution(ctx: Context): GoalReader {
  const goals = ctx.rpc(GoalFork.Definition)
  return async input => {
    // An unregistered domain is rpc.unavailable on OpenCode 2.4.6, which can
    // also be a transient registration race. Plugin inventory, not that error,
    // distinguishes a built-in-only location from an installed-fork failure.
    const inventory = await toPromise(ctx.plugin.list(), AbortSignal.timeout(2000))
    const fork = inventory.data.find(plugin => {
      if (plugin.id === GoalFork.Definition.id) return true
      // Failed descriptors may have no loaded Plugin.define id. Recognize the
      // paired package and this checkout's exact local path, never a basename.
      if (plugin.source.type === "package") return plugin.source.target === "opencode-async-inbox-goal-fork"
      return plugin.source.type === "local" && resolve(plugin.source.path) === goalForkPath
    })
    if (!fork) return { kind: "absent" }
    if (fork.state.status !== "active") throw Error("Goal attribution fork is not active")
    // Once the fork is installed, every null/error fails closed in GoalNotices.
    // Never turn an active fork's unavailable/method error into a human row.
    const result = await toPromise(goals.read(input), AbortSignal.timeout(2000))
    return { kind: "result", result: parseGoalReadResult(result) }
  }
}

export function deliverGoalNotice(ctx: Context): GoalDeliver {
  return async delivery => {
    await toPromise(ctx.session.synthetic({
      ...delivery,
      sessionID: Session.ID.make(delivery.sessionID),
      id: SessionMessage.ID.make(delivery.id),
    }), AbortSignal.timeout(4000))
  }
}

export function projectRoot(ctx: Pick<Context, "options" | "location">) {
  return nativeProjectFiles() ?? (typeof ctx.options.projectRoot === "string" ? ctx.options.projectRoot : (process.env.INBOX_PROJECT_ROOT ?? ctx.location.directory))
}
export function projectLookup(ctx: Context) {
  const cwd = projectRoot(ctx)
  const files = nativeProjectFiles()
  const readNative = files && nativeProjectReader(files)
  return makeProjectLookup(
    sessionID => toPromise(ctx.session.get({ sessionID: Session.ID.make(sessionID) })),
    readNative ? args => readNative(cwd, args, AbortSignal.timeout(4000))
      : args => run("pj", args, { cwd, env: projectEnvironment(), timeout: 4000, maxBuffer: (args.includes("--fields") ? 16 : 1) * 1024 * 1024 }).then(({ stdout }) => JSON.parse(stdout)),
    readNative ? undefined : (paths, signal) => readProjectHeaders(cwd, paths, signal),
  )
}

/** Per-list catalog, never a persistent membership cache. Single-owner callers keep their scoped read. */
export function makeProjectLookup(
  getSession: (id: string) => Promise<{title?: string}>,
  readProjects: (args: string[]) => Promise<unknown>,
  readHeaders?: (paths: string[], signal: AbortSignal) => Promise<ProjectActivityData>,
): AttributionLookup {
  function projects(value: unknown, catalog = false) {
    const envelope = value as {ok?: boolean; data?: {projects?: unknown}}
    if (envelope?.ok !== true || !Array.isArray(envelope.data?.projects)) throw Error("Project lookup failed")
    return envelope.data.projects.map((p: {path:string; name:string; sessions?: {id:string}[]}) => {
      if (typeof p?.path !== "string" || typeof p.name !== "string") throw Error("Malformed project")
      if (catalog && (!Array.isArray(p.sessions) || p.sessions.some(s => typeof s?.id !== "string"))) throw Error("Malformed project sessions")
      return p
    })
  }
  async function resolveTitles(memberships: Attribution["projects"]) {
    const paths = [...new Set(memberships.map(p => p.path))]
    if (!paths.length || !readHeaders) return
    try {
      const {titles} = await readHeaders(paths, AbortSignal.timeout(1000))
      for (const project of memberships) project.name = titles?.get(project.path) ?? project.name
    } catch { /* Membership is authoritative even when its note cannot be read. */ }
  }
  async function owner(sessionID: string, membership: Promise<Attribution["projects"]>): Promise<Attribution> {
    const [session, memberships] = await Promise.allSettled([
      Promise.resolve().then(() => getSession(sessionID)), membership,
    ])
    const sessionStatus = session.status === "fulfilled" ? "known" : session.reason?._tag === "Session.NotFoundError" ? "missing" : "unavailable"
    return {
      sessionStatus, title: session.status === "fulfilled" ? session.value.title ?? sessionID : sessionID,
      projects: memberships.status === "fulfilled" ? memberships.value : [],
      projectStatus: memberships.status === "fulfilled" ? "ok" : "unavailable",
    }
  }
  const lookup: AttributionLookup = sessionID => owner(sessionID, Promise.resolve().then(async () => {
    const value = await readProjects(["list", "--session", sessionID, "--archived", "--json"])
    const memberships = projects(value).map(({path,name}) => ({path,name}))
    await resolveTitles(memberships)
    return memberships
  }))
  lookup.batch = async ids => {
    if (!ids.length) return new Map()
    // Resolve the shared result before native reads so a rejected catalog never
    // becomes an unhandled promise while waiting for a worker slot.
    const catalog = await Promise.resolve()
      .then(() => readProjects(["list", "--archived", "--fields", "path,name,sessions", "--json"]))
      .then(async value => {
        const bySession = new Map<string, Attribution["projects"]>()
        const matched: Attribution["projects"] = []
        const wanted = new Set(ids)
        for (const p of projects(value, true)) {
          const sessions = new Set(p.sessions!.map(s => s.id).filter(id => wanted.has(id)))
          if (!sessions.size) continue
          const project = {path:p.path,name:p.name}
          matched.push(project)
          for (const id of sessions) {
            const memberships = bySession.get(id) ?? []
            memberships.push(project)
            bySession.set(id, memberships)
          }
        }
        await resolveTitles(matched)
        return {ok:true as const, bySession}
      })
      .catch(error => ({ok:false as const, error}))
    const entries = await toPromise(Effect.forEach([...new Set(ids)], id =>
      Effect.promise(async () => [id, await owner(id, catalog.ok === true
        ? Promise.resolve(catalog.bySession.get(id) ?? [])
        : Promise.reject(catalog.error))] as const),
    {concurrency:6}))
    return new Map(entries)
  }
  return lookup
}
