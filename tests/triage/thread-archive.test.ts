import { expect, test } from "bun:test"
import { Inbox } from "../../src/inbox/application"
import type { Message, MessageRecord, Publish } from "../../src/inbox/model"
import { Triage, type TriageState } from "../../src/triage/service"

test("archive clears existing thread updates, leaves requests, and never sweeps a later arrival on retry", async () => {
  const records = new Map<string, MessageRecord>()
  let beforeScan: (() => Promise<void>) | undefined
  const store = {
    get: async (id: string) => records.get(id),
    set: async (record: MessageRecord) => { records.set(record.messageID, record) },
    async *all() { await beforeScan?.(); yield* records.values() },
  }
  const inbox = new Inbox(store, async () => ({title:"Session", projects:[], projectStatus:"ok", sessionStatus:"known"}))
  let ledger: TriageState[] = []
  const triage = new Triage(store, {get: async () => ledger, set: async next => { ledger = next }})
  const publish = (name: string, threadID?: string, extra?: Partial<Publish>) =>
    inbox.publish("s", {requestID:name, body:name, priority:"info", threadID, ...extra})
  const anchor = await publish("old")
  const id = anchor.threadID
  const blocker = await publish("blocker", id, {priority:"blocking"})
  const ack = await publish("ack", id, {priority:"ack"})
  const question = await publish("question", id, {priority:"async", card:{kind:"question", brief:"What next?"}})
  const review = await publish("review", id, {card:{kind:"review", brief:"Review this", url:"https://example.org/review"}})
  const other = await publish("unrelated")
  const head = await publish("new", id, {card:{kind:"fyi", brief:"Completed"}})
  const item = (m: Message) => ({source:"message" as const, id:m.messageID, revision:m.revision})
  const hidden = async () => (await triage.state()).map(s => s.id).sort()
  await triage.set([item(blocker)], null)
  expect(await hidden()).toEqual([blocker.messageID])
  const started = Promise.withResolvers<void>(), finish = Promise.withResolvers<void>()
  beforeScan = async () => { started.resolve(); await finish.promise }
  const archive = triage.set([item(head)], null)
  await started.promise
  const publishing = publish("later", id)
  finish.resolve()
  await archive
  const later = await publishing
  beforeScan = undefined
  const archived = [anchor, head, blocker].map(m => m.messageID).sort()
  expect(await hidden()).toEqual(archived)
  await triage.set([item(head)], null)
  expect(await hidden()).toEqual(archived)
  await triage.set([item(head)], "restore")
  expect(await hidden()).toEqual([anchor.messageID, blocker.messageID].sort())
  await triage.set([item(head)], Date.now() + 60_000)
  expect(await hidden()).not.toContain(later.messageID)
  for (const shown of [ack, question, review, other]) expect(await hidden()).not.toContain(shown.messageID)
})
