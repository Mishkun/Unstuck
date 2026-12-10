import { expect, test } from "bun:test"
import { Effect } from "effect"
import { Inbox } from "../../src/inbox/application"
import { recordStore, receiptStore } from "../../src/plugin/adapters"
import { Replies } from "../../src/replies/service"
import { Unread, MAX_READ_ITEMS, type ReadItem } from "../../src/unread/service"
import { pendingNativeIDs } from "../../src/unread/native"
import type { NativeForms } from "../../src/forms/native"
import type { FormInfo } from "@opencode/client"
import { Triage, type TriageState } from "../../src/triage/service"

function fixture() {
  const data = new Map<string, any>()
  let writes = 0, pages = 0
  const storage = {
    get: async (key: string) => structuredClone(data.get(key)),
    set: async (key: string, value: any) => { writes++; data.set(key, structuredClone(value)) },
    remove: async (key: string) => { data.delete(key) },
    scan: async ({ prefix, after, limit = 50 }: { prefix: string; after?: string; limit?: number }) => {
      pages++
      const keys = [...data.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
      return { entries: keys.slice(0, limit).map(key => ({ key, value: structuredClone(data.get(key)) })),
        ...(keys.length > limit ? { next: keys[limit - 1] } : {}) }
    },
  }
  const nativeStorage = {
    get: (key: string) => Effect.promise(() => storage.get(key)),
    set: (key: string, value: any) => Effect.promise(() => storage.set(key, value)),
    remove: (key: string) => Effect.promise(() => storage.remove(key)),
    scan: (options: Parameters<typeof storage.scan>[0]) => Effect.promise(() => storage.scan(options)),
  }
  const messages = recordStore(nativeStorage)
  const receipts = receiptStore(nativeStorage)
  const inbox = new Inbox(messages, async () => ({ title: "Test", projects: [], projectStatus: "ok", sessionStatus: "known" }))
  const unread = new Unread(messages, receipts)
  const read = (id: string, revision = 1): ReadItem => ({ source: "message", id, revision })
  return { data, storage, messages, receipts, inbox, unread, read, writes: () => writes, pages: () => pages }
}

test("read-state lookup returns only requested covered revisions across restart without writes or scans", async () => {
  const f = fixture()
  await f.receipts.set([
    [JSON.stringify(["message", "same"]), 3],
    [JSON.stringify(["native", "same"]), 1],
    [JSON.stringify(["message", "private"]), 99],
  ])
  const restarted = new Unread(f.messages, f.receipts)
  const items: ReadItem[] = [
    f.read("same", 1), f.read("same", 3), f.read("same", 4), f.read("missing"),
    {source: "native", id: "same", revision: 1},
  ]
  const before = f.writes(), pages = f.pages()
  expect(await restarted.readState(items)).toEqual([items[0], items[1], items[4]])
  expect(await restarted.readState([])).toEqual([])
  expect(f.writes()).toBe(before)
  expect(f.pages()).toBe(pages)
  for (const invalid of [
    {source: "other", id: "same", revision: 1}, {source: "message", id: "", revision: 1},
    {source: "message", id: 12, revision: 1}, {source: "message", id: "same", revision: 1.5},
    {source: "message", id: "same", revision: Number.MAX_SAFE_INTEGER + 1},
    {source: "native", id: "same", revision: 2}, null,
  ]) await expect(restarted.readState([items[0], invalid] as ReadItem[])).rejects.toThrow("Invalid")
  await expect(restarted.readState(Array(MAX_READ_ITEMS + 1).fill(items[0]))).rejects.toThrow("limit")
})

test("legacy posts, actionable per-post and FYI per-thread counts, pagination and privacy", async () => {
  const f = fixture()
  const first = await f.inbox.publish("s", { requestID: "first", body: "private-body", priority: "blocking" })
  for (let i = 0; i < 104; i++) await f.inbox.publish("s", {
    threadID: first.threadID, requestID: `${i}`, body: "secret", priority: ["async", "ack", "info"][i % 3] as "info",
  })
  const before = f.writes(), pages = f.pages()
  expect(await f.unread.counts(["f1", "f1", "f2"])).toEqual({ blockers: 3, others: 71 })
  expect(f.pages() - pages).toBe(3)
  expect(f.writes()).toBe(before)
  expect(JSON.stringify(await f.unread.counts([]))).not.toContain("secret")
  await f.inbox.list()
  expect(await f.unread.counts([])).toEqual({ blockers: 1, others: 71 })
  const batch = [f.read(first.messageID), { source: "native", id: "f1", revision: 1 } as ReadItem]
  await f.unread.markRead([...batch, ...batch])
  expect(f.writes()).toBe(before + 1)
  await f.unread.markRead(batch)
  expect(f.writes()).toBe(before + 1)
  expect(await f.unread.counts(["f1", "f2"])).toEqual({ blockers: 1, others: 71 })
  expect(JSON.stringify(await f.receipts.get())).not.toContain("private-body")
})

test("FYI head counts follow archive, restore, new posts and revisions without marking older posts read", async () => {
  const f = fixture()
  let ledger: TriageState[] = []
  const triage = new Triage(f.messages, { get: async () => ledger, set: async items => { ledger = items } })
  const unread = new Unread(f.messages, f.receipts, () => triage.state())
  const old = await f.inbox.publish("s", {requestID:"old", priority:"info", body:"old"})
  const publish = async (requestID: string, createdAt: number) => {
    const m = await f.inbox.publish("s", {requestID, threadID:old.threadID, priority:"info", body:requestID})
    await f.messages.set({... (await f.messages.get(m.messageID))!, createdAt})
    return m
  }
  const head = await publish("head", old.createdAt + 1)
  expect(await unread.counts([])).toEqual({blockers:0, others:1})
  await triage.set([f.read(head.messageID)], null)
  expect(await unread.counts([])).toEqual({blockers:0, others:0})
  expect(await unread.readState([f.read(old.messageID)])).toEqual([])
  await triage.set([f.read(old.messageID)], null)
  expect(await unread.counts([])).toEqual({blockers:0, others:0})
  await triage.set([f.read(old.messageID)], "restore")
  expect(await unread.counts([])).toEqual({blockers:0, others:1})
  await triage.set([f.read(head.messageID)], Date.now() + 60_000)
  expect(await unread.counts([])).toEqual({blockers:0, others:0})
  await triage.set([f.read(head.messageID)], "restore")
  expect(await unread.counts([])).toEqual({blockers:0, others:1})
  await unread.markRead([f.read(head.messageID)])
  expect(await unread.counts([])).toEqual({blockers:0, others:0})
  expect(await unread.readState([f.read(old.messageID)])).toEqual([])
  await triage.set([f.read(head.messageID)], null)
  const next = await publish("next", old.createdAt + 2)
  expect(await unread.counts([])).toEqual({blockers:0, others:1})
  await triage.set([f.read(next.messageID)], null)
  await f.inbox.update("s", next.messageID, {body:"revised"})
  expect(await unread.counts([])).toEqual({blockers:0, others:1})
  await f.inbox.update("s", next.messageID, {disposition:"expired"})
  expect(await unread.counts([])).toEqual({blockers:0, others:0})
})

test("monotonic receipts across location instances, revisions, future reads and deletion races", async () => {
  const f = fixture()
  const m = await f.inbox.publish("s", { requestID: "r", body: "v1", priority: "info" })
  await f.unread.markRead([f.read(m.messageID)])
  await f.inbox.update("s", m.messageID, { body: "v2" })
  const other = new Unread(f.messages, f.receipts)
  await other.markRead([f.read(m.messageID, 99)])
  expect(await other.counts([])).toEqual({ blockers: 0, others: 1 })
  await Promise.all([other.markRead([f.read(m.messageID, 2)]), f.unread.markRead([f.read(m.messageID, 1)])])
  expect(await new Unread(f.messages, f.receipts).counts([])).toEqual({ blockers: 0, others: 0 })
  await f.inbox.update("s", m.messageID, { body: "v3" })
  await f.unread.markRead([f.read(m.messageID, 2)])
  expect(await f.unread.counts([])).toEqual({ blockers: 0, others: 1 })
  f.data.delete(`messages/${m.messageID}`)
  await f.unread.markRead([f.read(m.messageID, 3), f.read("missing", 8)])
  expect((await f.receipts.get()).some(([key]) => key.includes("missing"))).toBe(false)
  expect((await f.receipts.get())[0]![1]).toBe(2)
})

test("settlement/expiration disappear; human followup does not create an unread revision", async () => {
  const f = fixture()
  const replies = new Replies(f.inbox, async () => "admitted")
  for (const priority of ["blocking", "async", "ack", "info"] as const) {
    const m = await f.inbox.publish("s", { requestID: priority, body: "test", priority })
    if (priority === "ack") await replies.acknowledge(m.messageID, "user")
    else if (priority === "blocking") await replies.submit(m.messageID, "user", { kind: "answer", text: "ok", requestID: "a" }, new AbortController().signal)
    else if (priority === "async") await f.inbox.update("s", m.messageID, { disposition: "expired" })
    else {
      await f.unread.markRead([f.read(m.messageID)])
      await replies.submit(m.messageID, "user", { kind: "followup", text: "thanks", requestID: "b" }, new AbortController().signal)
    }
  }
  expect(await f.unread.counts([])).toEqual({ blockers: 0, others: 0 })
})

test("duplicate storage rows counted once; malformed or oversized receipts cannot write", async () => {
  const f = fixture()
  const m = await f.inbox.publish("s", { requestID: "a", body: "a", priority: "info" })
  const unread = new Unread({ ...f.messages, async *all() {
    const record = (await f.messages.get(m.messageID))!
    yield record; yield record
  } }, f.receipts)
  expect(await unread.counts([])).toEqual({ blockers: 0, others: 1 })
  const before = f.writes()
  expect(() => unread.markRead([{ source: "native", id: "f", revision: 2 }])).toThrow()
  expect(() => unread.markRead(Array(MAX_READ_ITEMS + 1).fill(f.read(m.messageID)))).toThrow()
  expect(f.writes()).toBe(before)
})

test("update during receipt persistence remains unread; failed persistence is not retried", async () => {
  const f = fixture()
  const m = await f.inbox.publish("s", { requestID: "race", body: "old", priority: "info" })
  const racing = new Unread(f.messages, {
    get: () => f.receipts.get(),
    set: async receipts => {
      await f.inbox.update("s", m.messageID, { body: "unseen" })
      await f.receipts.set(receipts)
    },
  })
  await racing.markRead([f.read(m.messageID)])
  expect(await racing.counts([])).toEqual({ blockers: 0, others: 1 })
  let attempts = 0
  const failing = new Unread(f.messages, {
    get: () => f.receipts.get(),
    set: async () => { attempts++; throw Error("Unavailable") },
  })
  await expect(failing.markRead([f.read(m.messageID, 2)])).rejects.toThrow("Unavailable")
  expect(attempts).toBe(1)
  expect(await f.unread.counts([])).toEqual({ blockers: 0, others: 1 })
  await expect(new Unread(f.messages, { get: async () => { throw Error("Unavailable") }, set: f.receipts.set }).counts([]))
    .rejects.toThrow("Unavailable")
})

function native(): NativeForms {
  const form: FormInfo = { id: "form1", sessionID: "s1", title: "Test", fields: [{ key: "answer", type: "string" }], metadata: { kind: "question" } }
  return {
    active: async () => ["s1", "s2"],
    session: async id => ({ directory: id === "s1" ? "/a" : "/b" }),
    list: async () => [form, form, { ...form, id: "other", metadata: { kind: "other" } }],
    async *changes() {}, reply: async () => {}, detail: async () => ({ status: "pending" }),
  }
}
test("native IDs agree with pane discovery and failures never turn into zero counts", async () => {
  expect(await pendingNativeIDs(native())).toEqual(["form1"])
  for (const method of ["active", "session", "list"] as const) {
    const api = native()
    api[method] = async () => { throw Error("private diagnostic") }
    await expect(pendingNativeIDs(api)).rejects.toThrow("Native unread counts unavailable")
  }
})

test("native fanout is bounded across all active locations", async () => {
  const api = native()
  let running = 0, peak = 0, lists = 0
  api.active = async () => Array.from({ length: 60 }, (_, i) => `s${i}`)
  api.session = async id => {
    peak = Math.max(peak, ++running)
    await Bun.sleep(1)
    running--
    return { directory: id }
  }
  api.list = async directory => { lists++; return [{ id: directory, sessionID: directory, title: "Test", fields: [{ key: "answer", type: "string" }], metadata: { kind: "question" } }] }
  expect(await pendingNativeIDs(api)).toHaveLength(60)
  expect(peak).toBeLessThanOrEqual(8)
  expect(lists).toBe(60)
})

test("a failed receipt transaction releases the shared permit for another location", async () => {
  const f = fixture()
  const failure = new Error("receipt unavailable")
  const failing = new Unread(f.messages, {
    get: async () => { throw failure },
    set: async () => { throw Error("must not write") },
  })
  const item: ReadItem = { source: "native", id: "form", revision: 1 }
  const results = await Promise.allSettled([failing.markRead([item]), f.unread.markRead([item])])
  expect(results[0]).toEqual({ status: "rejected", reason: failure })
  expect(results[1].status).toBe("fulfilled")
  expect(await f.unread.counts(["form"])).toEqual({ blockers: 0, others: 0 })
})
