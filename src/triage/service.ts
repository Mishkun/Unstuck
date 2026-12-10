import { Effect } from "effect"
import { messageMutations } from "../inbox/application"
import type { RecordStore } from "../inbox/model"
import { isThreadUpdate } from "../inbox/queue"
import { MAX_READ_ITEMS, type ReadItem } from "../unread/service"

export type TriageState = { source: "message" | "native"; id: string; revision: number; until: number | null }
export interface TriageStore {
  get(): Promise<TriageState[]>
  set(items: TriageState[]): Promise<void>
}
export const MAX_TRIAGE_ITEMS = 10000
export const MAX_TRIAGE_BYTES = 900000
export const triageKey = (item: Pick<ReadItem, "source" | "id">) => JSON.stringify([item.source, item.id])
const io = <A>(run: () => Promise<A>) => Effect.tryPromise({ try: run, catch: cause => cause })

export class Triage {
  constructor(
    private messages: RecordStore,
    private store: TriageStore,
    private changed: (id: string) => Promise<void> = async () => {},
    private now: () => number = Date.now,
  ) {}

  async state(): Promise<TriageState[]> {
    const now = this.now()
    const result: TriageState[] = []
    for (const item of await this.store.get()) {
      if (item.until !== null && item.until <= now) continue
      if (item.source === "message") {
        const message = await this.messages.get(item.id)
        if (!message || message.revision !== item.revision) continue
      }
      result.push(item)
    }
    return result
  }

  async set(items: ReadItem[], until: number | null | "restore"): Promise<void> {
    if (!Array.isArray(items) || items.length > MAX_READ_ITEMS) throw Error("Triage batch exceeds limit")
    if (until !== null && until !== "restore" && (!Number.isSafeInteger(until) || until <= this.now()))
      throw Error("Snooze must be a future epoch millisecond timestamp")
    for (const item of items) {
      if (!item || !["message", "native"].includes(item.source) || typeof item.id !== "string" ||
        !item.id || item.id.length > 4096 || !Number.isSafeInteger(item.revision) || item.revision < 1 ||
        (item.source === "native" && item.revision !== 1)) throw Error("Invalid triage item")
    }
    const self = this
    // Order the archive snapshot with publishes and edits, including across locations.
    const changed = await Effect.runPromise(messageMutations.withPermit(Effect.gen(function*() {
      const previous = yield* io(() => self.store.get())
      const ledger = new Map(previous.map(item => [triageKey(item), item]))
      const changed = new Set<string>()
      const archiveThreads = new Set<string>()
      function hide(item: ReadItem, deadline: number | null) {
        const key = triageKey(item)
        const prior = ledger.get(key)
        if (prior && (prior.revision > item.revision || (prior.revision === item.revision && prior.until === deadline))) return
        ledger.set(key, {...item, until:deadline})
        changed.add(item.id)
      }
      for (const item of items) {
        const key = triageKey(item)
        const prior = ledger.get(key)
        if (prior && prior.revision > item.revision) continue
        if (item.source === "message") {
          const current = yield* io(() => self.messages.get(item.id))
          // Never store a future revision or let a stale view replace current triage.
          if (!current || current.revision !== item.revision) continue
          // A retry of an already archived selection cannot sweep later arrivals.
          if (until === null && isThreadUpdate(current) && !(prior?.revision === current.revision && prior.until === null))
            archiveThreads.add(current.threadID)
        }
        if (until === "restore") {
          if (ledger.delete(key)) changed.add(item.id)
        } else hide(item, until)
      }
      if (archiveThreads.size) yield* io(async () => {
        for await (const post of self.messages.all()) {
          if (archiveThreads.has(post.threadID) && isThreadUpdate(post))
            hide({source:"message", id:post.messageID, revision:post.revision}, null)
        }
      })
      if (!changed.size) return []
      // Remove expired entries only on an explicit write. Never reset on startup.
      const next = [...ledger.values()].filter(item => item.until === null || item.until > self.now())
      if (next.length > MAX_TRIAGE_ITEMS || new TextEncoder().encode(JSON.stringify(next)).length > MAX_TRIAGE_BYTES)
        return yield* Effect.fail(Error("Triage capacity exceeded"))
      yield* io(() => self.store.set(next))
      return [...changed]
    }).pipe(Effect.uninterruptible)))
    // The existing event invalidates the queue, not a row cache. One notification
    // per atomic batch avoids hundreds of redundant refreshes on group actions.
    if (changed[0]) await this.changed(changed[0])
  }
}
