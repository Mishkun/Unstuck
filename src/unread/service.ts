import type { MessageRecord, RecordStore } from "../inbox/model"
import { queueHeads } from "../inbox/queue"
import { isLegacyReplyNotice } from "../idle/notices"
import { Effect, Semaphore, Stream } from "effect"
import type { TriageState } from "../triage/service"

export type ReadItem = { source: "message" | "native"; id: string; revision: number }
export type Counts = { blockers: number; others: number }
export type Receipts = [string, number][]
export interface ReceiptStore {
  get(): Promise<Receipts>
  set(receipts: Receipts): Promise<void>
}
export const MAX_READ_ITEMS = 500
export const MAX_NATIVE_ITEMS = 10000
export const MAX_RECEIPTS = 50000
const key = (item: Pick<ReadItem, "source" | "id">) => JSON.stringify([item.source, item.id])
// All location instances of the plugin share its KV namespace and this queue.
const queueKey = Symbol.for("opencode-async-inbox/read-receipts/semaphore/v1")
const queues = globalThis as typeof globalThis & { [queueKey]?: Semaphore.Semaphore }
const mutex = queues[queueKey] ??= Semaphore.makeUnsafe(1)
const error = (cause: unknown) => cause instanceof Error ? cause : new Error(String(cause))
const io = <A>(run: () => PromiseLike<A>) => Effect.tryPromise({ try: run, catch: error })

export function validateReadItems(items: ReadItem[]): void {
  if (!Array.isArray(items) || items.length > MAX_READ_ITEMS) throw Error("Read receipt batch exceeds limit")
  for (const item of items) {
    if (!item || !["message", "native"].includes(item.source) || typeof item.id !== "string" || !item.id ||
      !Number.isSafeInteger(item.revision) || item.revision < 1 ||
      (item.source === "native" && item.revision !== 1)) throw Error("Invalid read receipt")
  }
}

/** Counts never mutate receipts. Only explicitly observed revisions can advance
 * the high-water mark; neither a later update nor disappearance can advance it. */
export class Unread {
  constructor(private messages: RecordStore, private receipts: ReceiptStore,
    private triage: () => Promise<TriageState[]> = async () => []) {}

  async counts(nativeIDs: string[]): Promise<Counts> {
    if (nativeIDs.length > MAX_NATIVE_ITEMS) throw Error("Native unread scan exceeds limit")
    const self = this
    return Effect.runPromise(Effect.gen(function*() {
      const read = new Map(yield* io(() => self.receipts.get()))
      const triage = yield* io(() => self.triage())
      const hidden = new Map(triage.map(item => [key(item), item.revision]))
      const result = { blockers: 0, others: 0 }
      const messages = new Map<string, MessageRecord>()
      yield* Stream.fromAsyncIterable(self.messages.all(), error).pipe(Stream.runForEach(message => Effect.sync(() => {
        if (isLegacyReplyNotice(message)) return
        const prior = messages.get(message.messageID)
        if (!prior || message.revision >= prior.revision) messages.set(message.messageID, message)
      })))
      // Restored posts, new revisions and new updates can represent the thread.
      // Snooze and read still apply to the head rather than promoting older posts.
      for (const item of triage) {
        if (item.source === "message" && item.until === null && messages.get(item.id)?.revision === item.revision)
          messages.delete(item.id)
      }
      for (const message of queueHeads(messages.values())) {
        const id = message.messageID
        if (hidden.get(key({ source: "message", id })) === message.revision) continue
        if (message.disposition !== "open" || message.revision <= (read.get(key({ source: "message", id })) ?? 0)) continue
        result[message.priority === "blocking" ? "blockers" : "others"]++
      }
      for (const id of new Set(nativeIDs)) {
        if (hidden.get(key({ source: "native", id })) === 1) continue
        if (!(read.get(key({ source: "native", id })) ?? 0)) result.blockers++
      }
      return result
    }))
  }

  /** Return only requested revisions covered by a receipt, never the ledger. */
  async readState(items: ReadItem[]): Promise<ReadItem[]> {
    validateReadItems(items)
    if (!items.length) return []
    const read = new Map(await this.receipts.get())
    return items.filter(item => item.revision <= (read.get(key(item)) ?? 0))
      .map(item => ({source: item.source, id: item.id, revision: item.revision}))
  }

  markRead(items: ReadItem[]): Promise<void> {
    validateReadItems(items)
    const self = this
    return Effect.runPromise(mutex.withPermit(Effect.gen(function*() {
      const read = new Map(yield* io(() => self.receipts.get()))
      let changed = false
      for (const item of items) {
        const id = key(item)
        if (item.revision <= (read.get(id) ?? 0)) continue
        if (item.source === "message") {
          const current = yield* io(() => self.messages.get(item.id))
          // Do not clamp a future revision to the current revision, or leave a
          // tombstone for a missing ID that could later be published.
          if (!current || item.revision > current.revision) continue
        }
        read.set(id, item.revision)
        changed = true
      }
      // Bound the single KV value without silently evicting read state. A full
      // ledger fails explicitly; counts remain usable and no receipt is lost.
      if (read.size > MAX_RECEIPTS) return yield* Effect.fail(Error("Read receipt capacity exceeded"))
      if (changed) yield* io(() => self.receipts.set([...read]))
    }).pipe(Effect.uninterruptible)))
  }
}
