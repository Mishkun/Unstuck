import { expect, spyOn, test } from "bun:test"
import { Inbox } from "../../src/inbox/application"
import type { Delivery, Draft, MessageRecord, RecordStore } from "../../src/inbox/model"
import { Replies, startRecovery } from "../../src/replies/service"
import { Triage } from "../../src/triage/service"

const signal = new AbortController().signal
const answer: Draft = { kind: "answer", text: "Ship to Alpha", requestID: "human-1" }
function fixture() {
  const records = new Map<string, MessageRecord>()
  const store: RecordStore = {
    async get(id) {
      return structuredClone(records.get(id))
    },
    async set(r) {
      records.set(r.messageID, structuredClone(r))
    },
    async *all() {
      for (const r of records.values()) yield structuredClone(r)
    },
  }
  const inbox = new Inbox(store, async (title) => ({
    title,
    sessionStatus: "known",
    projectStatus: "ok",
    projects: [],
  }))
  const post = (priority: "async" | "ack", requestID = "q") =>
    inbox.publish("sid", { priority, requestID, body: "Original wording" })
  return { inbox, post }
}
test("atomic snapshot, author isolation, owner history, recovery after commit and after uncertain admission", async () => {
  const { inbox, post } = fixture()
  const { messageID: id } = await post("async")
  const down = new Replies(inbox, async () => {
    throw Error("offline")
  })
  await down.save(id, "owner", answer)
  await down.save(id, "other", { ...answer, text: "unpublished" })
  await inbox.update("sid", id, { body: "Edited while typing", priority: "blocking" })
  expect(await down.draft(id, "owner")).toEqual(answer)
  const reply = await down.submit(id, "owner", answer, AbortSignal.abort())
  expect(reply).toMatchObject({ revision: 2, wording: "Edited while typing", status: "pending" })
  expect(await down.draft(id, "owner")).toBeNull()
  expect((await down.draft(id, "other"))?.text).toBe("unpublished")
  const seen = new Map<string, Delivery>()
  let first = true
  const up = new Replies(inbox, async (delivery) => {
    const old = seen.get(delivery.id)
    if (old) expect(delivery).toEqual(old)
    seen.set(delivery.id, delivery)
    if (first) {
      first = false
      throw Error("admitted but response lost")
    }
    return "admitted"
  })
  await up.recover(signal)
  expect((await inbox.store.get(id))?.replies?.[0].status).toBe("pending")
  await up.recover(signal)
  expect((await up.submit(id, "owner", answer, signal)).status).toBe("admitted")
  expect(seen.size).toBe(1)
  await up.save(id, "owner", answer)
  expect(await up.draft(id, "owner")).toBeNull()
  await expect(up.submit(id, "owner", { ...answer, text: "conflicting retry" }, signal)).rejects.toThrow(
    "different content",
  )
  await expect(inbox.history(id, 1, undefined, "another")).rejects.toThrow()
  const firstPage = await inbox.history(id, 1, undefined, "sid")
  const next = await inbox.history(id, 1, firstPage.next, "sid")
  expect(next.items[0].activity?.type).toBe("reply")
  expect(JSON.stringify(await inbox.history(id))).not.toContain("unpublished")
  expect(JSON.stringify(next)).not.toContain("synthetic")
})
test("independent follow-ups, no-wake receipts and stale-target contention", async () => {
  const { inbox, post } = fixture()
  const { messageID: id } = await post("ack")
  let admissions = 0
  const replies = new Replies(inbox, async (p) => {
    admissions++
    return p.text.includes("second") ? "undeliverable" : "pending"
  })
  await Promise.all(
    ["first", "second"].map((text) =>
      replies.submit(id, "owner", { kind: "followup", text, requestID: text }, signal),
    ),
  )
  expect((await inbox.store.get(id))?.replies?.map((r) => r.status)).toEqual(["pending", "undeliverable"])
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  const receipts = await Promise.all([replies.acknowledge(id, "owner"), replies.acknowledge(id, "owner")])
  expect(receipts[1]).toEqual(receipts[0])
  expect(admissions).toBe(2)
  expect((await inbox.history(id)).items.filter((r) => r.activity?.type === "receipt")).toHaveLength(1)
  for (let i = 0; i < 8; i++) {
    const q = await post("async", "race" + i)
    const expire = () => inbox.update("sid", q.messageID, { disposition: "expired" })
    const send = () => replies.submit(q.messageID, "owner", answer, signal)
    const results = await Promise.allSettled(i % 2 ? [send(), expire()] : [expire(), send()])
    expect(results.filter((v) => v.status === "fulfilled")).toHaveLength(1)
  }
})
test("startup scans past 50 records; hot unload aborts active lease and transfers recovery", async () => {
  const { inbox, post } = fixture()
  for (let i = 0; i < 55; i++) await post("async", String(i))
  const { messageID: id } = await post("async", "last")
  const began = Promise.withResolvers<void>(),
    resumed = Promise.withResolvers<void>()
  const stalled = new Replies(inbox, async (_, signal) => {
    began.resolve()
    await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }))
    return "pending"
  })
  await stalled.submit(id, "user", answer, AbortSignal.abort())
  const stop1 = startRecovery(stalled, new AbortController())
  const stop2 = startRecovery(
    new Replies(inbox, async () => {
      resumed.resolve()
      return "admitted"
    }),
    new AbortController(),
  )
  try {
    await began.promise
    stop1()
    await resumed.promise
    await Bun.sleep(5)
    expect((await inbox.store.get(id))?.replies?.[0].status).toBe("admitted")
  } finally {
    stop1()
    stop2()
  }
})

test("concurrent recovery and retries admit a durable reply only once", async () => {
  const { inbox, post } = fixture()
  const { messageID } = await post("async")
  let calls = 0
  const replies = new Replies(inbox, async () => {
    calls++
    await Bun.sleep(5)
    return "admitted"
  })
  await replies.submit(messageID, "owner", answer, AbortSignal.abort())
  await Promise.all([
    replies.recover(signal),
    new Replies(inbox, replies.admit).recover(signal),
    replies.submit(messageID, "owner", answer, signal),
  ])
  expect(calls).toBe(1)
  expect((await inbox.store.get(messageID))?.replies).toHaveLength(1)
})

test("delivery time is the first confirmed admission, including on recovery", async () => {
  const { inbox, post } = fixture()
  const { messageID } = await post("async")
  const time = spyOn(Date, "now").mockReturnValue(1000)
  let calls = 0
  const admit = async () => {
    calls++
    time.mockReturnValue(calls === 1 ? 2000 : 3000)
    if (calls === 1) throw Error("unknown outcome")
    return "admitted" as const
  }
  try {
    const replies = new Replies(inbox, admit)
    const pending = await replies.submit(messageID, "owner", answer, signal)
    expect(pending).toMatchObject({ status: "pending", at: 1000 })
    expect(pending).not.toHaveProperty("deliveredAt")
    const restarted = new Replies(inbox, admit)
    await restarted.recover(signal)
    time.mockReturnValue(4000)
    await restarted.recover(signal)
    const admitted = { ...pending, status: "admitted" as const, deliveredAt: 3000 }
    expect(await restarted.submit(messageID, "owner", answer, signal)).toEqual(admitted)
    const activity = (await inbox.history(messageID)).items.find(row => row.activity)?.activity
    expect(activity).toEqual({ type: "reply", reply: admitted })
    expect((await inbox.list({ disposition: "all" })).items[0].replyPreview?.[0])
      .toMatchObject({ at: 1000, deliveredAt: 3000, status: "admitted" })
    expect(calls).toBe(2)
    const second = await post("async", "direct")
    const direct = new Replies(inbox, async () => {
      time.mockReturnValue(5000)
      return "admitted"
    })
    expect(await direct.submit(second.messageID, "owner", answer, signal))
      .toMatchObject({ at: 4000, deliveredAt: 5000, status: "admitted" })
  } finally { time.mockRestore() }
})

test("a failed decision answer reopens atomically on recovery and keeps its archive and private retry", async () => {
  const { inbox } = fixture()
  const { messageID, revision } = await inbox.publish("sid", {
    requestID: "decision", priority: "blocking", body: "Which target?",
    card: { kind: "decision", brief: "Identify the target", recommendation: "Alpha",
      choices: [{ label: "Alpha", consequence: "First" }, { label: "Beta", consequence: "Second" }] },
  })
  const draft: Draft = { ...answer, choice: null, text: "See \uFFFC",
    images: [{ id: "image-one", name: "target.png", mime: "image/png",
      data: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEklEQVR4nGP4z8DAAMIM/4EAAB/uBfsL2WiLAAAAAElFTkSuQmCC" }] }
  let ledger: Awaited<ReturnType<Triage["state"]>> = []
  const triage = new Triage(inbox.store, {
    async get() { return ledger },
    async set(items) { ledger = items },
  })
  let calls = 0
  const initial = new Replies(inbox, async () => { throw Error("offline") })
  await initial.save(messageID, "owner", draft)
  await initial.submit(messageID, "owner", draft, signal)
  await triage.set([{ source: "message", id: messageID, revision }], null)
  expect(await initial.draft(messageID, "owner")).toBeNull()
  expect((await inbox.store.get(messageID))?.disposition).toBe("answered")

  const restarted = new Replies(inbox, async () => ++calls === 1 ? "undeliverable" : "admitted")
  await restarted.recover(signal)
  const record = await inbox.store.get(messageID)
  const retry = await restarted.draft(messageID, "owner")
  expect(record).toMatchObject({ disposition: "open", revision, replies: [{ status: "undeliverable" }] })
  expect(record?.replies?.[0]).not.toHaveProperty("deliveredAt")
  expect(await triage.state()).toEqual([{ source: "message", id: messageID, revision, until: null }])
  expect(retry).toEqual({ ...draft, requestID: expect.any(String) })
  expect(retry?.requestID).not.toBe(draft.requestID)
  expect(record?.privateDrafts?.owner).toEqual(retry!)
  await restarted.recover(signal)
  expect((await restarted.submit(messageID, "owner", draft, signal)).status).toBe("undeliverable")
  expect(calls).toBe(1)
  await triage.set([{ source: "message", id: messageID, revision }], "restore")
  expect((await restarted.submit(messageID, "owner", retry!, signal)).status).toBe("admitted")
  expect(calls).toBe(2)
  expect((await inbox.store.get(messageID))?.disposition).toBe("answered")
})

test("definitive failure preserves a newer draft saved while admission was in flight", async () => {
  const { inbox, post } = fixture()
  const { messageID } = await post("async")
  const began = Promise.withResolvers<void>(), finish = Promise.withResolvers<void>()
  const replies = new Replies(inbox, async () => {
    began.resolve()
    await finish.promise
    return "undeliverable"
  })
  const submit = replies.submit(messageID, "owner", answer, signal)
  await began.promise
  const newer = { ...answer, requestID: "newer", text: "Ship to Beta" }
  await replies.save(messageID, "owner", newer)
  finish.resolve()
  expect((await submit).status).toBe("undeliverable")
  expect((await inbox.store.get(messageID))?.disposition).toBe("open")
  expect(await replies.draft(messageID, "owner")).toEqual(newer)
})

test("a late failed answer cannot undo an expiry, an edited question, or a newer admitted answer", async () => {
  const { inbox, post } = fixture()
  for (const change of ["expiry", "edit", "answer"]) {
    const { messageID } = await post("async", change)
    const began = Promise.withResolvers<void>(), finish = Promise.withResolvers<void>()
    const replies = new Replies(inbox, async () => {
      began.resolve()
      await finish.promise
      return "undeliverable"
    })
    const submit = replies.submit(messageID, "owner", answer, signal)
    await began.promise

    // Simulate the concurrent record having moved on while admission was blocked.
    await inbox.mutate(messageID, r => {
      const next = { ...r }
      if (change === "expiry") next.disposition = "expired"
      if (change === "edit") { next.revision++; next.body = "Which other target?" }
      if (change === "answer") next.replies = [...r.replies!, {
        ...r.replies![0], id: "newer", requestID: "newer", text: "Ship to Beta", status: "admitted", deliveredAt: Date.now(),
      }]
      return { next, result: null }
    })
    const previous = (await inbox.store.get(messageID))!
    finish.resolve()
    expect((await submit).status).toBe("undeliverable")
    expect(await inbox.store.get(messageID)).toEqual({ ...previous,
      replies: [{ ...previous.replies![0], status: "undeliverable" }, ...previous.replies!.slice(1)] })
  }
})

test("shutdown interrupts uncooperative admission and external abort transfers the scoped worker", async () => {
  const { inbox, post } = fixture()
  const { messageID } = await post("async")
  const began = Promise.withResolvers<void>()
  const delivered = Promise.withResolvers<void>()
  let admissionSignal: AbortSignal | undefined
  const stalled = new Replies(inbox, async (_, signal) => {
    admissionSignal = signal
    began.resolve()
    return new Promise(() => {})
  })
  await stalled.submit(messageID, "owner", answer, AbortSignal.abort())
  const lifetime = new AbortController()
  const stop1 = startRecovery(stalled, lifetime)
  const stop2 = startRecovery(new Replies(inbox, async () => {
    delivered.resolve()
    return "admitted"
  }), new AbortController())
  try {
    await began.promise
    lifetime.abort()
    await delivered.promise
    await Bun.sleep(5)
    expect(admissionSignal?.aborted).toBe(true)
    expect((await inbox.store.get(messageID))?.replies?.[0].status).toBe("admitted")
  } finally { stop1(); stop2() }
})

test("periodic recovery retries uncertain admission with the same envelope", async () => {
  const { inbox, post } = fixture()
  const { messageID } = await post("async")
  const retried = Promise.withResolvers<void>()
  const envelopes: Delivery[] = []
  const replies = new Replies(inbox, async delivery => {
    envelopes.push(delivery)
    if (envelopes.length === 1) throw Error("uncertain admission")
    retried.resolve()
    return "admitted"
  })
  await replies.submit(messageID, "owner", answer, AbortSignal.abort())
  const stop = startRecovery(replies, new AbortController())
  try {
    await retried.promise
    await Bun.sleep(5)
    expect(envelopes).toHaveLength(2)
    expect(envelopes[1]).toEqual(envelopes[0])
    expect((await inbox.store.get(messageID))?.replies?.[0].status).toBe("admitted")
  } finally { stop() }
}, 20000)
