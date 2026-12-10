import { expect, test } from "bun:test"
import { Inbox } from "../../src/inbox/application"
import type { MessageRecord, RecordStore } from "../../src/inbox/model"
import { Triage, MAX_TRIAGE_ITEMS, type TriageState } from "../../src/triage/service"
import { Unread, type ReadItem } from "../../src/unread/service"

function fixture() {
  const records = new Map<string, MessageRecord>()
  const messages: RecordStore = {
    get: async id => structuredClone(records.get(id)),
    set: async item => { records.set(item.messageID, structuredClone(item)) },
    async *all() { yield* records.values() },
  }
  const inbox = new Inbox(messages, async () => ({ title: "Test", projects: [], projectStatus: "ok", sessionStatus: "known" }))
  let ledger: TriageState[] = [], writes = 0, now = 100
  const store = {
    get: async () => structuredClone(ledger),
    set: async (items: TriageState[]) => { writes++; ledger = structuredClone(items) },
  }
  const events: string[] = []
  const make = () => new Triage(messages, store, async id => { events.push(id) }, () => now)
  const triage = make()
  const unread = new Unread(messages, { get: async () => [], set: async () => {} }, () => triage.state())
  const read = (id: string, revision = 1): ReadItem => ({ source: "message", id, revision })
  return { inbox, triage, unread, store, make, read, events, writes: () => writes, tick: (time: number) => { now = time } }
}

test("archive is private, revision-exact, idempotent and restored without read receipts", async () => {
  const f = fixture()
  const m = await f.inbox.publish("s", { requestID: "r", body: "content", priority: "blocking" })
  const items = [f.read(m.messageID), { source: "native", id: "form", revision: 1 } as ReadItem]
  await f.triage.set(items, null)
  await f.make().set(items, null)
  expect(f.writes()).toBe(1)
  expect(f.events).toHaveLength(1)
  expect(await f.unread.counts(["form"])).toEqual({ blockers: 0, others: 0 })
  expect((await f.inbox.list()).items[0]!.disposition).toBe("open")
  expect((await f.inbox.history(m.threadID)).items).toHaveLength(1)
  await f.inbox.update("s", m.messageID, { body: "new" })
  expect(await f.unread.counts(["form"])).toEqual({ blockers: 1, others: 0 })
  await f.triage.set([f.read(m.messageID, 2)], null)
  await f.triage.set([f.read(m.messageID, 1)], "restore")
  expect(await f.triage.state()).toHaveLength(2)
  await f.triage.set([f.read(m.messageID, 2), items[1]!], "restore")
  expect(await f.unread.counts(["form"])).toEqual({ blockers: 2, others: 0 })
})

test("future, missing, stale revisions never hide later content; snooze expires read-only", async () => {
  const f = fixture()
  const m = await f.inbox.publish("s", { requestID: "r", body: "v1", priority: "info" })
  await f.triage.set([f.read(m.messageID, 2), f.read("missing")], null)
  expect(f.writes()).toBe(0)
  await f.inbox.update("s", m.messageID, { body: "v2" })
  expect(await f.triage.state()).toEqual([])
  await f.triage.set([f.read(m.messageID)], null)
  expect(await f.triage.state()).toEqual([])
  await f.triage.set([f.read(m.messageID, 2)], 200)
  expect(await f.make().state()).toHaveLength(1)
  f.tick(200)
  expect(await f.triage.state()).toEqual([])
  expect(await f.unread.counts([])).toEqual({ blockers: 0, others: 1 })
  expect(f.writes()).toBe(1)
})

test("cross-instance concurrent writes merge; invalid batches and capacity fail atomically", async () => {
  const f = fixture()
  const item = (id: string): ReadItem => ({ source: "native", id, revision: 1 })
  await Promise.all(Array.from({ length: 30 }, (_, i) => f.make().set([item(String(i))], null)))
  expect(await f.triage.state()).toHaveLength(30)
  for (const bad of [0, NaN, Infinity, 100, -1]) await expect(f.triage.set([item("x")], bad)).rejects.toThrow()
  await expect(f.triage.set([item("x"), { ...item("bad"), revision: 2 }], null)).rejects.toThrow()
  await expect(f.triage.set(Array.from({ length: 501 }, () => item("x")), null)).rejects.toThrow()
  expect(await f.triage.state()).toHaveLength(30)
  await f.store.set(Array.from({ length: MAX_TRIAGE_ITEMS }, (_, i) => ({ ...item(String(i)), until: null })))
  await expect(f.triage.set([item("overflow")], null)).rejects.toThrow("capacity")
  expect(await f.store.get()).toHaveLength(MAX_TRIAGE_ITEMS)
})

test("settled posts can be archived; expiry has no writes or repeated watcher events", async () => {
  const f = fixture()
  const m = await f.inbox.publish("s", { requestID: "r", body: "test", priority: "info" })
  const settled = await f.inbox.update("s", m.messageID, { disposition: "expired" })
  await f.triage.set([f.read(m.messageID, settled.revision)], null)
  expect(await f.triage.state()).toHaveLength(1)
  await f.triage.set([f.read(m.messageID, settled.revision)], "restore")
  await f.triage.set([{ source: "native", id: "expiring", revision: 1 }], 200)
  f.tick(201)
  const writes = f.writes(), events = f.events.length
  for (let i = 0; i < 10; i++) expect(await f.triage.state()).toEqual([])
  expect(f.writes()).toBe(writes)
  expect(f.events).toHaveLength(events)
})
