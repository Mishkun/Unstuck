import { z } from "zod"
import type { OpenCodeClient } from "@opencode/client"
import { captureRequestID, isLegacyReplyNotice } from "../idle/notices"
import { ATTACHMENT_ANCHOR } from "../replies/images"
import { publicationID, replyDisplay, type MessageRecord, type RecordStore } from "./model"

export const sessionHistoryInput = z.strictObject({
  sessionID: z.string().min(1),
  cursor: z.string().min(1).max(8192).optional(),
})
const historyItem = z.strictObject({
  id: z.string().min(1), role: z.enum(["user", "assistant", "inbox"]), text: z.string(), at: z.iso.datetime(),
})
export type SessionHistoryItem = z.infer<typeof historyItem>

// Only display fields and the identifiers needed to match a native message.
export const sessionHistoryInboxOutput = z.array(historyItem.extend({
  captureOf: z.string().optional(), deliveryID: z.string().optional(),
}))
type InboxItem = z.infer<typeof sessionHistoryInboxOutput>[number]
type NativeMessage = Awaited<ReturnType<OpenCodeClient["message"]["list"]>>["data"][number]
export const SESSION_HISTORY_PAGE_SIZE = 50
const MAX_SNAPSHOT_BYTES = 16 * 1024 * 1024

// Charge conservatively for retained strings and per-line bookkeeping.
const itemBytes = (item: InboxItem) => 256 + 2 * (
  item.id.length + item.at.length + item.text.length +
  (item.captureOf?.length ?? 0) + (item.deliveryID?.length ?? 0)
)
export class SessionHistoryTooLarge extends Error {
  constructor() { super("This session is too large to load in the history reader.") }
}

function collectLines<T extends InboxItem>() {
  const items = new Map<string, T>()
  let bytes = 0
  return {
    items,
    add(item: T) {
      const previous = items.get(item.id)
      bytes += itemBytes(item) - (previous ? itemBytes(previous) : 0)
      if (bytes > MAX_SNAPSHOT_BYTES) throw new SessionHistoryTooLarge()
      items.set(item.id, item)
    },
  }
}

function line(id: string, role: SessionHistoryItem["role"], text: string, at: number): SessionHistoryItem {
  return { id, role, text, at: new Date(at).toISOString() }
}

function captureOf(record: MessageRecord) {
  const { card, requestID, threadID } = record.publication
  if ((card?.kind !== "question" && card?.kind !== "fyi") || card.origin !== "capture") return
  const turnID = requestID.split(":")[1]
  if (!turnID?.startsWith("msg_") || record.messageID !== publicationID(record.sessionID, requestID)) return
  if (requestID === captureRequestID(turnID, threadID) ||
      (!threadID && requestID === captureRequestID(turnID, undefined, "final"))) return turnID
}

export async function sessionHistoryInbox(store: RecordStore, sessionID: string, signal: AbortSignal) {
  const {items, add} = collectLines<InboxItem>()
  for await (const record of store.all()) {
    signal.throwIfAborted()
    if (record.sessionID !== sessionID || isLegacyReplyNotice(record)) continue
    const brief = record.card?.brief
    const body = brief && brief !== record.body ? [record.body, brief].join("\n\n") : record.body
    const captured = captureOf(record)
    add({
      ...line(record.messageID, "inbox", body, record.createdAt),
      ...(captured && { captureOf: captured }),
    })
    for (const reply of record.replies ?? []) {
      const { text } = replyDisplay(reply)
      const readable = text.replaceAll(ATTACHMENT_ANCHOR, "[Image]")
      const answer = [reply.choice, readable].filter(part => part?.trim()).join("\n\n")
      add({
        ...line(reply.id, "user", answer || (reply.images?.length ? "[Image]" : ""), reply.at),
        deliveryID: reply.delivery.id,
      })
    }
  }
  return [...items.values()]
}

function nativeLine(message: NativeMessage): SessionHistoryItem | undefined {
  if (message.metadata?.hidden === true || message.metadata?.visibility === "hidden") return
  if (message.type !== "user" && message.type !== "assistant") return
  if (message.type === "user" && message.metadata?.source === "opencode-async-inbox" &&
      message.metadata.replyID === message.id) return
  let text: string
  if (message.type === "user") {
    text = message.text
    if (!text.trim() && message.files?.length) text = "[Attachment]"
  } else {
    text = message.content.flatMap(part =>
      part.type === "text" && part.text.trim() ? [part.text] : []).join("\n\n")
  }
  if (text.trim()) return line(message.id, message.type, text, message.time.created)
}

const compare = (a: string, b: string) => a < b ? -1 : a > b ? 1 : 0

export async function collectSessionHistory(inbox: InboxItem[], native: AsyncIterable<NativeMessage>) {
  const inboxIDs = new Set(inbox.flatMap(item => item.deliveryID ? [item.id, item.deliveryID] : [item.id]))
  const {items, add} = collectLines<SessionHistoryItem>()
  for await (const message of native) {
    if (inboxIDs.has(message.id)) continue
    const item = nativeLine(message)
    if (item) add(item)
  }
  for (const {captureOf, deliveryID: _, ...item} of inbox) {
    if (item.text.trim() && !(captureOf && items.get(captureOf)?.role === "assistant")) add(item)
  }
  // Core's cursor orders by transcript sequence, not time.created. A newer
  // timestamp (or the native original of a capture) can be on any Core page.
  return [...items.values()].sort((a, b) => compare(a.at, b.at) || compare(a.id, b.id))
}

export class SessionHistoryCursorError extends Error {
  constructor() { super("History has expired or is unavailable. Collapse and reopen to reload it.") }
}

type Snapshot = {
  scope: string
  items: SessionHistoryItem[]
  expiresAt: number
  expiry: ReturnType<typeof setTimeout>
}

const cursorPattern = /^([a-f0-9-]{36})\.([1-9][0-9]*)$/

/** Captures a fresh view each time the row is expanded. Continuations read the
 * same projection even if the native transcript or Inbox changes meanwhile. */
export class SessionHistoryReader {
  private snapshots = new Map<string, Snapshot>()
  private lifetime = new AbortController()
  private pending = new Set<Promise<SessionHistoryItem[]>>()

  constructor(private ttlMs = 10 * 60_000, private maxSnapshots = 4) {}

  async page(
    scope: string, cursor: string | undefined, load: (signal: AbortSignal) => Promise<SessionHistoryItem[]>,
  ) {
    if (cursor !== undefined) {
      const match = cursorPattern.exec(cursor)
      if (!match) throw new SessionHistoryCursorError()
      const [, id, offset] = match
      const snapshot = this.snapshots.get(id!)
      if (!snapshot || snapshot.scope !== scope || snapshot.expiresAt <= performance.now()) throw new SessionHistoryCursorError()
      const end = Number(offset)
      if (!Number.isSafeInteger(end) || end >= snapshot.items.length ||
          (snapshot.items.length - end) % SESSION_HISTORY_PAGE_SIZE !== 0) throw new SessionHistoryCursorError()
      return this.slice(id!, snapshot.items, end)
    }

    // Independent expansions can overlap, but must not share a stale view
    // when an Inbox edit or a native arrival happened after the first began.
    if (this.pending.size >= 2) throw Error("Too many concurrent history reads")
    // A long SSH transcript can take over ten seconds to collect before slicing page one.
    const signal = AbortSignal.any([this.lifetime.signal, AbortSignal.timeout(30_000)])
    signal.throwIfAborted()
    const pending = load(signal)
    this.pending.add(pending)
    let items
    try { items = await pending }
    finally { this.pending.delete(pending) }
    signal.throwIfAborted()
    if (items.length <= SESSION_HISTORY_PAGE_SIZE) return {items, cursor: null}

    const id = crypto.randomUUID()
    if (this.snapshots.size >= this.maxSnapshots) this.drop(this.snapshots.keys().next().value!)
    const expiry = setTimeout(() => this.drop(id), this.ttlMs)
    expiry.unref()
    this.snapshots.set(id, {scope, items, expiry, expiresAt: performance.now() + this.ttlMs})
    return this.slice(id, items, items.length)
  }

  private slice(id: string, items: SessionHistoryItem[], end: number) {
    const start = Math.max(0, end - SESSION_HISTORY_PAGE_SIZE)
    return {items: items.slice(start, end), cursor: start ? `${id}.${start}` : null}
  }

  private drop(id: string) {
    clearTimeout(this.snapshots.get(id)?.expiry)
    this.snapshots.delete(id)
  }

  async close() {
    this.lifetime.abort()
    for (const id of this.snapshots.keys()) this.drop(id)
    await Promise.allSettled(this.pending)
  }
}
