// Private service + fake model only. No real threads, forms, or shared-service writes.
import assert from "node:assert/strict"
import { mkdir } from "node:fs/promises"
import { join, resolve } from "node:path"
import { connect } from "../../src/inbox/client"
import { InboxRpc } from "../../src/plugin/rpc"
import { until, withFormsService } from "../forms/isolated"

const start = performance.now()
await withFormsService(async ({ root, endpoint, client }) => {
  const directory = join(root, "first")
  const second = join(root, "second")
  await Promise.all([mkdir(directory), mkdir(second)])
  const one = await connect(directory, endpoint)
  const two = await connect(second, endpoint)
  assert.deepEqual(await one.unreadCounts(), { blockers: 0, others: 0 })
  const session = await client.session.create({
    location: { directory }, title: "Disposable unread integration",
    model: { providerID: "local", id: "fake-model" },
  })
  const rpc = client.rpc(InboxRpc)
  const options = { location: { directory }, signal: AbortSignal.timeout(10000) }
  const first = await rpc.publish({ sessionID: session.id, requestID: "first", priority: "info", body: "Disposable info" }, options)
  for (let i = 0; i < 101; i++) await rpc.publish({
    sessionID: session.id, requestID: `page-${i}`, threadID: first.threadID,
    priority: "info", body: "Disposable paginated post",
  }, options)
  assert.deepEqual(await two.unreadCounts(), { blockers: 0, others: 102 })
  await one.markRead([{ source: "message", id: first.messageID, revision: first.revision }])
  assert.deepEqual(await two.unreadCounts(), { blockers: 0, others: 101 })
  await rpc.update({ sessionID: session.id, messageID: first.messageID, body: "Changed revision" }, options)
  await one.markRead([{ source: "message", id: first.messageID, revision: 1 }])
  assert.deepEqual(await two.unreadCounts(), { blockers: 0, others: 102 })

  await client.session.prompt({ sessionID: session.id, delivery: "queue", text: "ASK_SINGLE" })
  const form = await until(async () => (await client.session.form.list({ sessionID: session.id }))[0])
  assert.deepEqual(await two.unreadCounts(), { blockers: 1, others: 102 })
  await two.markRead([{ source: "native", id: form.id, revision: 1 }])
  assert.deepEqual(await one.unreadCounts(), { blockers: 0, others: 102 })
  await client.session.form.reply({ sessionID: session.id, formID: form.id, answer: { [form.fields[0]!.key]: "Mars" } })
  await until(async () => (await client.session.form.get({ sessionID: session.id, formID: form.id })).state.status === "answered" ? true : undefined)
  assert.deepEqual(await one.unreadCounts(), { blockers: 0, others: 102 })
  console.log(`PASS unread: cold RPC, shared receipts across locations, 3 KV pages, stale revisions, native question/read/settlement; ${((performance.now() - start) / 1000).toFixed(1)}s`)
}, resolve(import.meta.dir, "../.."))
