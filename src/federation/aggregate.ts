import { Effect } from "effect"
import type { Connection } from "../inbox/client"
import type { HistoryRow, Row } from "../inbox/model"
import type { ChecklistView } from "../checklist/schema"
import { validateReadItems, type ReadItem } from "../unread/service"
import { loopbackHost, portableEvidence, unavailableEvidence } from "../media/source"

export type InboxSource = {
  id: string
  label: string
  remote?: boolean
  discover: () => Promise<Connection>
  close?: () => Promise<void>
}
type Kind = "message" | "thread" | "session" | "native" | "reply" | "step" | "history"
export const identity = (host: string, kind: Kind, id: string) => JSON.stringify([host, kind, id])
export function parseIdentity(value: string, kind: Kind) {
  let parts: unknown
  try { parts = JSON.parse(value) } catch { throw Error("Invalid inbox identity") }
  if (!Array.isArray(parts) || parts.length !== 3 || parts[1] !== kind || !parts.every(p => typeof p === "string"))
    throw Error("Invalid inbox identity")
  return { host: parts[0] as string, id: parts[2] as string }
}
type TriageState = Awaited<ReturnType<Connection["triageState"]>>[number]
export type InboxAPI = Omit<Connection, "client" | "service" | "directory" | "sessionHistoryInbox" | "sessionHistoryNative">
export type SourceSnapshot = { sourceID: string; messages: Row[]; triage: TriageState[] }
const bounded = <T>(run: () => Promise<T>, timeout: number) =>
  Effect.runPromise(Effect.tryPromise({try: run, catch: e => e}).pipe(Effect.timeout(timeout)))

/** Source IDs are configuration identities, never service/session IDs. Every
 * boundary unwraps exactly one identity; raw IDs never fall back to local. */
export function aggregateInbox(sources: InboxSource[], timeout = 12000) {
  if (!sources.length || new Set(sources.map(s => s.id)).size !== sources.length) throw Error("Inbox sources must have unique IDs")
  const states = new Map(sources.map(source => [source.id, {
    source, connection: undefined as Connection | undefined,
    pending: undefined as Promise<Connection> | undefined,
    stop: undefined as (() => void) | undefined, generation: 0,
  }]))
  const warnings = new Map<string, string>()
  const triageCache = new Map<string, TriageState[]>()
  const listeners = new Set<() => void>()
  const bindings = new Set<(source: InboxSource, connection?: Connection) => void>()
  let closed = false
  const notify = () => { if (!closed) for (const fn of listeners) fn() }
  const warning = () => [...warnings.values()].join(" · ") || undefined
  function state(id: string) {
    const result = states.get(id)
    if (!result) throw Error("Unknown inbox source")
    return result
  }
  async function disconnect(id: string) {
    const s = state(id)
    s.generation++
    s.stop?.(); s.stop = undefined
    s.connection = undefined; s.pending = undefined
    for (const fn of bindings) fn(s.source)
    if (s.source.close) await bounded(s.source.close, timeout).catch(() => {})
  }
  async function get(id: string): Promise<Connection> {
    if (closed) throw Error("Inbox closed")
    const s = state(id)
    if (s.connection) return s.connection
    if (s.pending) return s.pending
    const generation = s.generation
    const discovery = s.source.discover().then(async connection => {
      if (closed || generation !== s.generation) {
        if (closed) await s.source.close?.()
        throw Error("Inbox discovery expired")
      }
      s.stop = connection.watch(notify)
      s.connection = connection
      for (const fn of bindings) fn(s.source, connection)
      return connection
    })
    s.pending = bounded(() => discovery, timeout)
    try { return await s.pending }
    catch (error) {
      if (generation === s.generation) await disconnect(id)
      throw error
    } finally { if (generation === s.generation) s.pending = undefined }
  }
  async function read<T>(id: string, operation: (connection: Connection) => Promise<T>, lane: string): Promise<T> {
    let used: Connection | undefined
    try {
      const result = await bounded(async () => { used = await get(id); return operation(used) }, timeout)
      warnings.delete(`${id}:${lane}`)
      return result
    } catch (error) {
      warnings.set(`${id}:${lane}`, `${state(id).source.label} unavailable (${lane}) · showing available sources only`)
      if (used && state(id).connection === used) await disconnect(id)
      throw error
    }
  }
  function route(value: string, kind: Kind) {
    const result = parseIdentity(value, kind)
    state(result.host)
    return result
  }
  const stepID = (host: string, message: string, step: string) => identity(host, "step", JSON.stringify([message, step]))
  function checklist(host: string, message: string, view: ChecklistView): ChecklistView {
    return {...view, steps: view.steps.map(step => ({...step, id: stepID(host, message, step.id)}))}
  }
  function row<T extends Row | HistoryRow>(source: InboxSource, original: T): T {
    let card = original.card
    if (card?.kind === "checklist")
      card = {...card, steps: card.steps.map(step => ({...step, id: stepID(source.id, original.messageID, step.id)}))}
    if (source.remote && card?.evidence) card = {...card, evidence: card.evidence.map(item =>
      item.kind === "mermaid" || portableEvidence(item.source) ? item : {...item, source: unavailableEvidence(source.label)})}
    // A localhost review belongs to the originating machine. Removing the
    // actionable review kind also protects the follow-up composer's shortcut.
    if (source.remote && card?.kind === "review") {
      const url = new URL(card.url)
      if (loopbackHost(url.hostname)) {
        card = {kind: "fyi", brief: `${card.brief}\n\nReview unavailable here: this link is local to ${source.label}.`, evidence: card.evidence}
      }
    }
    const activity = "activity" in original ? original.activity : undefined
    return {...original, card,
      // An unavailable remote review is still an independent queue item.
      ...(original.card?.kind === "review" && card?.kind === "fyi" ? {queueIndependent: true} : {}),
      messageID: identity(source.id, "message", original.messageID),
      threadID: identity(source.id, "thread", original.threadID),
      sessionID: identity(source.id, "session", original.sessionID),
      title: `[${source.label}] ${original.title}`,
      ...(original.replyPreview ? {replyPreview: original.replyPreview.map(reply => ({
        ...reply, id: identity(source.id, "reply", reply.id),
      }))} : {}),
      ...(activity?.type === "reply" ? {activity: {...activity, reply: {...activity.reply, id: identity(source.id, "reply", activity.reply.id)}}} : {}),
    }
  }
  async function message<T>(id: string, operation: (connection: Connection, raw: string) => Promise<T>) {
    const target = route(id, "message")
    // Mutations are never retried; an ambiguous response stays ambiguous.
    return operation(await get(target.host), target.id)
  }
  async function batches(items: ReadItem[], operation: (connection: Connection, items: ReadItem[], host: string) => Promise<void>) {
    const groups = new Map<string, ReadItem[]>()
    // Validate the entire batch before performing any write.
    for (const item of items) {
      const target = route(item.id, item.source)
      const group = groups.get(target.host) ?? []
      group.push({...item, id: target.id}); groups.set(target.host, group)
    }
    const results = await Promise.allSettled([...groups].map(async ([host, group]) => operation(await get(host), group, host)))
    const failed = results.find(r => r.status === "rejected")
    if (failed?.status === "rejected") throw failed.reason
  }
  async function countSnapshot() {
    const values = await Promise.all(sources.map(async source => {
      try {
        const value = await read(source.id, c => c.unreadCounts(), "counts")
        if (![value.blockers, value.others].every(n => Number.isSafeInteger(n) && n >= 0)) throw Error("Invalid counts")
        return value
      } catch { return undefined }
    }))
    const available = values.filter(value => value !== undefined)
    const counts = available.reduce((sum, value) => ({
      blockers: sum.blockers + value.blockers, others: sum.others + value.others,
    }), {blockers: 0, others: 0})
    return { status: available.length === sources.length ? "ok" as const : available.length ? "partial" as const : "unavailable" as const,
      counts, available: available.length, total: sources.length }
  }
  const api: InboxAPI = {
    list: async filters => (await Promise.all(sources.map(async source => {
      try { return (await read(source.id, c => c.list(filters), "messages")).map(r => row(source, r)) } catch { return [] }
    }))).flat(),
    history: async id => {
      const target = route(id, "thread")
      return (await read(target.host, c => c.history(target.id), "history")).map(r => row(state(target.host).source, r))
    },
    senderStatus: async id => {
      const {host, id: sessionID} = route(id, "session")
      // An unavailable status must not take the inbox feed offline.
      try { return await bounded(async () => (await get(host)).senderStatus(sessionID), timeout) }
      catch { return "unknown" }
    },
    attribution: async (id, signal) => {
      const target = route(id, "session")
      // Attribution is auxiliary: an unavailable lookup cannot evict a
      // healthy connection while its queue, forms or receipts are in flight.
      const attribution = await bounded(async () => (await get(target.host)).attribution(target.id, signal), timeout)
      return {...attribution, title: `[${state(target.host).source.label}] ${attribution.title}`}
    },
    unreadCounts: async () => {
      const values = await Promise.all(sources.map(async source => {
        try { return await read(source.id, c => c.unreadCounts(), "counts") } catch { return undefined }
      }))
      return values.reduce<{blockers: number; others: number}>((sum, value) => ({
        blockers: sum.blockers + (value?.blockers ?? 0), others: sum.others + (value?.others ?? 0),
      }), {blockers: 0, others: 0})
    },
    markRead: items => batches(items, (c, group) => c.markRead(group)),
    readState: async items => {
      validateReadItems(items)
      const groups = new Map<string, ReadItem[]>()
      for (const item of items) {
        const target = route(item.id, item.source)
        const group = groups.get(target.host) ?? []
        group.push({...item, id: target.id}); groups.set(target.host, group)
      }
      const results = await Promise.allSettled([...groups].map(async ([host, group]) => {
        const lane = `${host}:read status`
        try {
          const values = await bounded(async () => {
            const connection = await get(host)
            if (!connection.readState) throw Error("Read status unsupported")
            return connection.readState(group)
          }, timeout)
          validateReadItems(values)
          const requested = new Set(group.map(item => JSON.stringify([item.source, item.id, item.revision])))
          if (values.some(item => !requested.has(JSON.stringify([item.source, item.id, item.revision]))))
            throw Error("Unexpected read receipt")
          warnings.delete(lane)
          return values.map(item => ({...item, id: identity(host, item.source, item.id)}))
        } catch (error) {
          // Capability/read failures do not disconnect a usable message queue.
          warnings.set(lane, `${state(host).source.label} read status unknown`)
          throw error
        }
      }))
      const failed = results.find(result => result.status === "rejected")
      // Partial success cannot identify which missing items are unread vs unknown.
      if (failed?.status === "rejected") throw failed.reason
      return results.flatMap(result => result.status === "fulfilled" ? result.value : [])
    },
    triageState: async () => (await Promise.all(sources.map(async source => {
      try {
        const values = await read(source.id, c => c.triageState(), "archive/snooze")
        triageCache.set(source.id, values.map(value => ({...value, id: identity(source.id, value.source, value.id)})))
      } catch {
        // Keep the last confirmed hide state. The source warning makes an
        // initial missing snapshot explicit rather than implying it was empty.
      }
      return triageCache.get(source.id) ?? []
    }))).flat(),
    setTriage: (items, until) => batches(items, async (c, group, host) => {
      await c.setTriage(group, until)
      const cache = new Map((triageCache.get(host) ?? []).map(item => [item.id, item]))
      for (const item of group) {
        const id = identity(host, item.source, item.id)
        if (until === "restore") cache.delete(id)
        else cache.set(id, {...item, id, until})
      }
      triageCache.set(host, [...cache.values()])
    }),
    getDraft: id => message(id, (c, raw) => c.getDraft(raw)),
    saveDraft: (id, draft) => message(id, (c, raw) => c.saveDraft(raw, draft)),
    discardDraft: id => message(id, (c, raw) => c.discardDraft(raw)),
    acknowledge: id => message(id, (c, raw) => c.acknowledge(raw)),
    reply: (id, draft) => message(id, async (c, raw) => {
      const result = await c.reply(raw, draft)
      return {...result, id: identity(route(id, "message").host, "reply", result.id)}
    }),
    getChecklist: id => message(id, async (c, raw) => checklist(route(id, "message").host, raw, await c.getChecklist(raw))),
    getQuestions: id => message(id, (c, raw) => c.getQuestions(raw)),
    sendQuestions: (id, input) => message(id, async (c, raw) => {
      const result = await c.sendQuestions(raw, input)
      return {...result, id: identity(route(id, "message").host, "reply", result.id)}
    }),
    setChecklistStep: (id, step, patch) => message(id, async (c, raw) => {
      const target = route(id, "message"), parsed = route(step, "step")
      const [owner, rawStep] = JSON.parse(parsed.id)
      if (target.host !== parsed.host || owner !== raw || typeof rawStep !== "string") throw Error("Checklist step belongs to another request")
      return checklist(target.host, raw, await c.setChecklistStep(raw, rawStep, patch))
    }),
    sendChecklist: (id, input) => message(id, async (c, raw) => {
      const result = await c.sendChecklist(raw, input)
      return {...result, id: identity(route(id, "message").host, "reply", result.id)}
    }),
    watch: fn => { listeners.add(fn); return () => { listeners.delete(fn) } },
  }
  return {
    api, get, warning, sources, countSnapshot,
    /** A refresh-local result: never reuse warning lanes or cached triage from
     * another request. Messages and hide state are one authoritative unit. */
    async snapshotSources(ready: (view: SourceSnapshot) => void) {
      const results = await Promise.all(sources.map(async source => {
        try {
          const connection = await get(source.id)
          const [messages, triage] = await Promise.allSettled([
            bounded(() => connection.list({ disposition: "all", limit: 100 }), timeout),
            bounded(() => connection.triageState(), timeout),
          ])
          if (messages.status === "rejected" || triage.status === "rejected")
            throw Error("Source snapshot incomplete")
          const view = {
            sourceID: source.id,
            messages: messages.value.map(value => row(source, value)),
            triage: triage.value.map(value => ({ ...value, id: identity(source.id, value.source, value.id) })),
          }
          ready(view)
          return { view }
        } catch {
          return { warning: `${source.label}: messages or archive/snooze unavailable` }
        }
      }))
      return {
        messages: results.flatMap(result => result.view?.messages ?? []),
        triage: results.flatMap(result => result.view?.triage ?? []),
        completeMessageSources: results.flatMap(result => result.view ? [result.view.sourceID] : []),
        warnings: results.flatMap(result => result.warning ? [result.warning] : []),
      }
    },
    bind(fn: (source: InboxSource, connection?: Connection) => void) {
      bindings.add(fn)
      for (const s of states.values()) if (s.connection) fn(s.source, s.connection)
      return () => { bindings.delete(fn) }
    },
    localSession(id: string) {
      const target = route(id, "session")
      if (state(target.host).source.remote) throw Error(`Open session unavailable: this session runs on ${state(target.host).source.label}.`)
      return target.id
    },
    async close() {
      if (closed) return
      closed = true; listeners.clear()
      await Promise.all(sources.map(s => disconnect(s.id)))
      bindings.clear()
    },
  }
}
