import { test, expect } from "bun:test"
import { Inbox, type AttributionLookup } from "../../src/inbox/application"
import { Effect } from "effect"
import type { MessageRecord, RecordStore } from "../../src/inbox/model"
import { Unread, type Receipts } from "../../src/unread/service"
import { Replies } from "../../src/replies/service"
import { handoffRequestID } from "../../src/idle/notices"

function fixture() {
  const records = new Map<string, MessageRecord>()
  const store: RecordStore = {
    get: async id => structuredClone(records.get(id)),
    set: async r => { records.set(r.messageID, structuredClone(r)) },
    async *all() { yield* records.values() },
  }
  const create = () => new Inbox(store, async title => ({ title, sessionStatus: "known", projectStatus: "ok", projects: [{ path: "projects/a", name: "A" }, { path: ".archived/b", name: "B" }] }))
  return { a: create(), b: create(), records }
}
test("stored handoff notices stay in storage and do not appear in paginated history, queue or counts", async () => {
  const { a, records } = fixture()
  let receipts: Receipts = []
  const read = new Unread(a.store, { get: async () => receipts, set: async items => { receipts = items } })
  const replies = new Replies(a, async () => "admitted")
  const body = "Answer delivered · no result yet. This thread has not received an update from the session."
  const anchor = await a.publish("sid", { requestID: "thread", priority: "info", body: "Initial update" })
  const receipt = await replies.submit(anchor.messageID, "user", { kind: "followup", requestID: "answer", text: "Thanks!" }, new AbortController().signal)
  const genuine = await a.publish("sid", { requestID: "ordinary", priority: "info", threadID: anchor.threadID, body })
  const legacy = await a.publish("sid", { requestID: handoffRequestID("msg_pending", anchor.threadID),
    priority: "info", threadID: anchor.threadID, body: "A differently worded automated notice" })
  const expired = await a.publish("sid", { requestID: handoffRequestID("msg_missing", anchor.threadID), priority: "info",
    threadID: anchor.threadID, body: "Answer delivered · no result yet. The session returned after a reminder without posting an update here." })
  await a.update("sid", expired.messageID, { disposition: "expired" })
  expect((await a.list({ disposition: "all" })).items.map(row => row.messageID)).toEqual([genuine.messageID, anchor.messageID])
  const page1 = await a.history(anchor.threadID, 1)
  expect(page1.items.map(row => row.messageID)).toEqual([anchor.messageID])
  expect(page1.next).toBeDefined()
  const page2 = await a.history(anchor.threadID, 1, page1.next)
  expect(page2.items[0]?.activity).toMatchObject({ reply: { id: receipt.id, status: "admitted" } })
  expect(page2.next).toBeDefined()
  const page3 = await a.history(anchor.threadID, 1, page2.next)
  expect(page3.items[0]).toMatchObject({ messageID: genuine.messageID, body })
  expect(page3.next).toBeUndefined()
  expect(records.get(legacy.messageID)).toMatchObject({ disposition: "open", body: legacy.body })
  expect(records.get(expired.messageID)?.disposition).toBe("expired")
  expect(await read.counts([])).toEqual({ blockers: 0, others: 1 })
  await read.markRead([{source: "message", id: genuine.messageID, revision: genuine.revision}])
  expect(await read.counts([])).toEqual({ blockers: 0, others: 0 })
})
test("list carries bounded saved reply previews without drafts, image data or delivery envelopes", async () => {
  const { a, records } = fixture()
  const m = await a.publish("sid", { requestID: "preview", priority: "async", body: "Question" })
  const r = records.get(m.messageID)!
  r.privateDrafts = { human: { kind: "answer", text: "PRIVATE DRAFT", requestID: "draft" } }
  r.replies = Array.from({length: 12}, (_, i) => ({
    id: `reply-${i}`, requestID: `send-${i}`, kind: "answer" as const, text: "x".repeat(20000),
    author: "human", at: i + m.createdAt, revision: 1, wording: "PRIVATE ENVELOPE",
    status: "admitted" as const, images: [{name:"image.png",mime:"image/png" as const,data:"PRIVATE BASE64"}],
    delivery: { text: "PRIVATE DELIVERY" } as any,
  }))
  const page = await a.list()
  const preview = (page.items[0] as any).replyPreview
  expect(preview).toHaveLength(8)
  expect(preview[0].id).toBe("reply-4")
  expect(preview[0].text.length).toBeLessThanOrEqual(4096)
  expect(preview[0].truncated).toBe(true)
  expect(preview[0].images).toEqual([{name:"image.png",mime:"image/png"}])
  expect(JSON.stringify(page)).not.toContain("PRIVATE")
  expect((await a.history(m.threadID, 100)).items.filter(r => r.activity?.type === "reply")).toHaveLength(12)
})
test("owner, thread and request identities survive edits, expiry and conflicting retries", async () => {
  const { a, b } = fixture()
  const p = { requestID: "req1", priority: "async" as const, body: "Which target?" }
  const m = await a.publish("sidA", p)
  await expect(b.update("sidB", m.messageID, { body: "wrong owner" })).rejects.toThrow("owned")
  await expect(b.publish("sidB", { ...p, threadID: m.threadID })).rejects.toThrow("thread")
  const edits = await Promise.allSettled([a.update("sidA", m.messageID, { priority: "blocking", body: "Which release?", expectedRevision: 1 }), b.update("sidA", m.messageID, { body: "stale", expectedRevision: 1 })])
  expect(edits.map(e => e.status)).toEqual(["fulfilled", "rejected"])
  expect((await a.publish("sidA", p)).revision).toBe(2)
  await expect(a.publish("sidA", { ...p, body: "wrong retry" })).rejects.toThrow("request ID")
  const second = await a.publish("sidA", { ...p, threadID: m.threadID, requestID: "next" })
  expect(second.messageID).not.toBe(m.messageID)
  await a.update("sidA", m.messageID, { disposition: "expired" })
  expect((await a.list()).items.map(r => r.messageID)).toEqual([second.messageID])
  expect((await a.history(m.threadID)).items).toHaveLength(2)
})
test("keyset pages, exact project filter, private data excluded and edits preserved", async () => {
  const { a, records } = fixture()
  for (const priority of ["info","ack","blocking","async"] as const) await a.publish("sid", { requestID: priority, priority, body: priority })
  const page = await a.list({ limit: 2, project: ".archived/b" })
  expect(page.items.map(r => r.priority)).toEqual(["blocking","async"])
  expect((await a.list({ cursor: page.next, project: ".archived/b" })).items.map(r => r.priority)).toEqual(["ack","info"])
  await expect(a.list({ cursor: page.next, priority: "info" })).rejects.toThrow("cursor")
  const id = page.items[0].messageID
  await a.mutate(id, r => ({ next: { ...r, drafts: { human: "private" } }, result: null }))
  await a.update("sid", id, { body: "changed" })
  expect(JSON.stringify(records.get(id))).toContain("private")
  expect(JSON.stringify(await a.history(id))).not.toContain("private")
})

test("list resolves only page owners, deduplicated and bounded, including cursor pages", async () => {
  const { a } = fixture()
  for (let i = 0; i < 20; i++) await a.publish(`sid${i >> 1}`, { requestID: `r${i}`, priority: "info", body: "row" })
  const calls: string[] = []
  let active = 0, peak = 0
  const b = new Inbox(a.store, async title => {
    calls.push(title); peak = Math.max(peak, ++active)
    await Bun.sleep(2)
    active--
    return { title, sessionStatus: "known", projectStatus: "ok", projects: [] }
  })
  const first = await b.list({ limit: 3 })
  expect(calls.sort()).toEqual([...new Set(first.items.map(r => r.sessionID))].sort())
  calls.length = 0
  const second = await b.list({ limit: 3, cursor: first.next })
  expect(calls.sort()).toEqual([...new Set(second.items.map(r => r.sessionID))].sort())
  expect(second.items.some(r => first.items.some(f => f.messageID === r.messageID))).toBe(false)
  await b.list({ limit: 100 })
  expect(peak).toBeGreaterThan(1)
  expect(peak).toBeLessThanOrEqual(6)
})

test("project filtering precedes pagination and retains full ordering and cursor scope", async () => {
  const { a } = fixture()
  for (let i = 0; i < 15; i++) await a.publish(`sid${i}`, { requestID: `r${i}`, priority: i % 2 ? "info" : "async", body: "row" })
  const b = new Inbox(a.store, async title => ({
    title, sessionStatus: "known", projectStatus: "ok",
    projects: Number(title.slice(3)) % 3 ? [] : [{ path: ".archived/target", name: "target" }],
  }))
  const all = await b.list({ limit: 100 })
  const expected = all.items.filter(r => r.projects.length)
  const first = await b.list({ project: ".archived/target", limit: 2 })
  const second = await b.list({ project: ".archived/target", limit: 100, cursor: first.next })
  expect([...first.items, ...second.items]).toEqual(expected)
  await expect(b.list({ project: "projects/other", cursor: first.next })).rejects.toThrow("cursor")
})

test("list uses batch attribution for just the selected owners, never the single-owner fallback", async () => {
  const { a } = fixture()
  for (let i = 0; i < 10; i++) await a.publish(`sid${i}`, { requestID: `r${i}`, priority: "info", body: "row" })
  const batches: string[][] = []
  const lookup: AttributionLookup = async () => { throw Error("single-owner lookup should not run") }
  lookup.batch = async ids => {
    batches.push(ids)
    return new Map(ids.map(title => [title, {title,sessionStatus:"known",projectStatus:"ok",projects:[]}]))
  }
  const b = new Inbox(a.store, lookup)
  const page = await b.list({limit:2})
  expect(batches).toEqual([page.items.map(r => r.sessionID)])
  await b.list({priority:"blocking"})
  expect(batches).toHaveLength(1)
  await expect(b.list({limit:0})).rejects.toThrow("page size")
  expect(batches).toHaveLength(1)
})

test("original failures and interrupted writes retain cross-instance serialization", async () => {
  const { a, b } = fixture()
  const message = await a.publish("sid", { requestID: "serial", priority: "info", body: "before" })
  const failure = new Error("storage unavailable")
  const set = a.store.set.bind(a.store)
  a.store.set = async () => { throw failure }
  await expect(a.update("sid", message.messageID, { body: "failed" })).rejects.toBe(failure)
  await expect(a.mutate(message.messageID, () => { throw failure })).rejects.toBe(failure)
  const entered = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  let writing = false
  let overlap = false
  a.store.set = async r => {
    overlap ||= writing
    writing = true
    if (r.body === "first") { entered.resolve(); await release.promise }
    await set(r)
    writing = false
  }
  const controller = new AbortController()
  const first = Effect.runPromiseExit(a.mutateEffect(message.messageID, r => ({
    next: { ...r, body: "first", revision: r.revision + 1 }, result: null,
  })), { signal: controller.signal })
  await entered.promise
  controller.abort()
  const second = b.update("sid", message.messageID, { body: "second" })
  await Bun.sleep(5)
  expect(writing).toBe(true)
  release.resolve()
  await first
  expect((await second).revision).toBe(3)
  expect(overlap).toBe(false)
})
