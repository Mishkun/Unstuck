import { expect, test } from "bun:test"
import { Inbox } from "../../src/inbox/application"
import type { MessageRecord } from "../../src/inbox/model"
import type { ReviewRun } from "../../src/review/registry"
import { Replies } from "../../src/replies/service"

const link = "http://localhost:45555/"
function fixture() {
  const rows = new Map<string, MessageRecord>()
  const store = {
    get: async (id: string) => rows.get(id),
    set: async (r: MessageRecord) => { rows.set(r.messageID, r) },
    async *all() { yield* rows.values() },
  }
  const run = {pid:234, startedAt:Date.now() - 3000, url:link} as ReviewRun
  const registry = {
    bindReview: async (url: string) => url === link ? run : undefined,
    reviewEnded: async (_run: ReviewRun) => false,
  }
  const inbox = new Inbox(store, async () => ({title:"Test", projects:[], projectStatus:"ok", sessionStatus:"known"}), async () => {}, registry)
  const publish = (name: string, url = link) => inbox.publish("owner", {requestID:name, body:name, priority:"ack", card:{kind:"review", brief:"Please review", url}})
  const sweep = () => new Replies(inbox, async () => "admitted").recover(new AbortController().signal)
  return {inbox, rows, run, registry, publish, sweep}
}

test("ending a bound review expires just its open requests, keeping history and drafts", async () => {
  const f = fixture()
  const review = await f.publish("review"), other = await f.publish("web link", "https://example.org/review")
  const question = await f.inbox.publish("owner", {requestID:"ask", threadID:review.threadID, body:"Still need you", priority:"blocking"})
  const replies = new Replies(f.inbox, async () => "admitted")
  const draft = {kind:"followup" as const, text:"draft", requestID:"draft"}
  await replies.save(review.messageID, "user", draft)
  const acknowledged = await f.publish("already settled")
  await replies.acknowledge(acknowledged.messageID, "user")
  await f.sweep()
  expect(f.rows.get(review.messageID)?.disposition).toBe("open")
  f.registry.reviewEnded = async () => true
  await f.sweep()
  await f.sweep()
  expect(f.rows.get(review.messageID)).toMatchObject({disposition:"expired",revision:2})
  expect(await replies.draft(review.messageID, "user")).toEqual(draft)
  expect((await f.inbox.history(review.threadID)).items.map(r => r.disposition)).toEqual(["expired","open"])
  expect((await f.inbox.list()).items.map(r => r.messageID).sort()).toEqual([other,question].map(r => r.messageID).sort())
  expect(f.rows.get(acknowledged.messageID)?.disposition).toBe("acknowledged")
  expect(review).not.toHaveProperty("reviewRun")
})

test("a stale close result cannot expire a replaced link or bind a reused port to legacy history", async () => {
  const f = fixture()
  const post = await f.publish("rewrite")
  const snapshot = f.rows.get(post.messageID)!
  const started = Promise.withResolvers<void>(), finish = Promise.withResolvers<boolean>()
  f.registry.reviewEnded = () => { started.resolve(); return finish.promise }
  const pending = f.inbox.reconcileReview(snapshot)
  await started.promise
  await f.inbox.update("owner",post.messageID,{card:{kind:"review",brief:"Updated",url:"https://example.org/new"}})
  finish.resolve(true)
  await pending
  expect(f.rows.get(post.messageID)?.disposition).toBe("open")
  expect(f.rows.get(post.messageID)).not.toHaveProperty("reviewRun")
  const legacy = {...snapshot, createdAt:0}
  delete legacy.reviewRun
  f.rows.set(post.messageID, legacy)
  await f.sweep()
  expect(f.rows.get(post.messageID)).toEqual(legacy)
})
