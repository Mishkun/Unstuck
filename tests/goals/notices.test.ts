import { expect, test } from "bun:test"
import { Effect, Fiber, Stream } from "effect"
import { Inbox } from "../../src/inbox/application"
import type { MessageRecord } from "../../src/inbox/model"
import { GoalNotices, type GoalChange, type GoalDelivery, type GoalStorage } from "../../src/goals/service"
import type { GoalReader } from "../../src/goals/rpc"
import { startGoalNotices } from "../../src/goals/listener"

// Only the test boundary adapts async iterables and AbortSignal. Production and
// tests share the same scoped Effect stream consumer and transaction lifecycle.
function listenToGoals(
  source: AsyncIterable<GoalChange>, notices: GoalNotices,
  signal: AbortSignal, report: (stage: "event" | "stream") => void,
) {
  return Effect.runPromiseExit(Effect.scoped(Effect.gen(function*() {
    const fiber = yield* startGoalNotices(
      Stream.fromAsyncIterable(source, cause => cause), notices,
      stage => Effect.sync(() => report(stage)),
    )
    yield* Fiber.join(fiber)
  })), { signal }).then(() => {})
}

function fixture() {
  const records = new Map<string, MessageRecord>()
  const kv = new Map<string, unknown>()
  const deliveries: GoalDelivery[] = []
  const storage: GoalStorage = {
    get: async key => structuredClone(kv.get(key)),
    set: async (key, value) => { kv.set(key, structuredClone(value)) },
  }
  const inbox = new Inbox({
    get: async id => structuredClone(records.get(id)),
    set: async record => { records.set(record.messageID, structuredClone(record)) },
    async *all() { yield* records.values() },
  }, async () => ({ sessionStatus: "known", title: "Test", projectStatus: "ok", projects: [] }))
  const listener = (
    start = 100,
    read?: GoalReader,
    retry: { retries?: number; retryDelay?: number } = {},
  ) => new GoalNotices(storage, inbox, start, {
    ...(read ? { read } : {}),
    retries: retry.retries ?? 0,
    retryDelay: retry.retryDelay ?? 1,
    deliver: async delivery => { deliveries.push(structuredClone(delivery)) },
  })
  return { records, kv, deliveries, storage, inbox, listener }
}
function event(
  status: "active" | "paused" | "complete",
  at: number,
  options: { id?: string; goalID?: string; sid?: string; reason?: string; objective?: string } = {},
): GoalChange {
  return {
    id: options.id ?? `event-${at}-${status}`,
    type: "rpc.opencode.goal.changed",
    created: at,
    data: {
      sessionID: options.sid ?? "ses_disposable",
      goal: {
        id: options.goalID ?? "goal-1", status,
        objective: options.objective ?? "Finish the disposable test",
        ...(options.reason === undefined ? {} : { reason: options.reason }), updatedAt: at, boot: "test-boot",
        rounds: 1, maxRounds: 50,
      },
    },
  } as GoalChange
}

test("no old-goal replay, startup recovery, active or clear notification", async () => {
  const f = fixture(), n = f.listener()
  await n.accept(event("paused", 99))
  await n.accept(event("complete", 100))
  const stale = event("complete", 101)
  await n.accept({ ...stale, data: { ...stale.data, goal: { ...stale.data.goal!, updatedAt: 90 } } })
  await n.accept(event("paused", 102, { reason: "The server restarted while the goal was active" }))
  await n.accept(event("active", 103))
  await n.accept({ ...event("active", 104), data: { sessionID: "ses_disposable", goal: null } })
  expect(f.records.size).toBe(0)
})

test("fresh terminal writes notify without historical scans; actual SID owns compact goal cards", async () => {
  const f = fixture()
  await f.listener().accept(event("paused", 110, { sid: "ses_actualowner" }))
  await f.listener().accept(event("complete", 111, { sid: "ses_actualowner" }))
  const [paused, complete] = f.records.values()
  expect(paused.sessionID).toBe("ses_actualowner")
  expect(paused.priority).toBe("blocking")
  expect(paused.body).toBe("Native goal paused")
  expect(paused.card).toEqual({
    kind: "goal", status: "paused", goalID: "goal-1", objective: "Finish the disposable test",
  })
  expect(complete.priority).toBe("info")
  expect(complete.card?.kind).toBe("goal")
  expect(complete.card?.brief).toBeUndefined()
})

test("cross-instance dedupe, repeated writes, stale events, resume then pause again", async () => {
  const f = fixture(), a = f.listener(), b = f.listener()
  const paused = event("paused", 110)
  await Promise.all([a.accept(paused), b.accept(paused)])
  await b.accept(event("paused", 111))
  expect(f.records.size).toBe(1)
  await a.accept(event("active", 112))
  await b.accept(paused)
  await a.accept(event("active", 109))
  const again = event("paused", 113)
  await Promise.all([a.accept(again), b.accept(again)])
  expect(f.records.size).toBe(2)
  await a.accept(event("complete", 114))
  await f.listener(120).accept(event("complete", 114))
  expect(f.records.size).toBe(3)
})

test("separate goal and session identities and project-augmented objectives", async () => {
  const f = fixture(), n = f.listener()
  const objective = "Ship the project.\nПроект pj: projects/example. gate.passed=true"
  await n.accept(event("complete", 110, { objective }))
  await n.accept(event("complete", 111, { goalID: "goal-2" }))
  await n.accept(event("complete", 112, { sid: "ses_other" }))
  expect(f.records.size).toBe(3)
  expect([...f.records.values()][0].card).toMatchObject({ kind: "goal", objective })
  expect([...f.records.values()][0].body).toBe("Native goal complete")
})

test("every published pause is blocking without inventing outcome evidence", async () => {
  for (const reason of [
    "Need the user to choose a deployment target",
    "Paused by the user", "Stopped by the user",
    "The session failed: provider unavailable",
    "Reached the limit of 50 rounds",
    "The goal reviewer gave no usable verdict",
  ]) {
    const f = fixture()
    await f.listener().accept(event("paused", 110, { reason }))
    const [record] = f.records.values()
    expect(record.priority).toBe("blocking")
    expect(record.card).toMatchObject({ kind: "goal", status: "paused", reason })
    expect(record.card?.kind === "goal" && record.card.outcome).toBeUndefined()
  }
})

test("legacy pauses stay blocking for blank, raw and overlong reasons with a maximum upstream objective", async () => {
  const raw = "  Preserve internal\n\nspacing and surrounding whitespace  "
  const cases = [
    { reason: "", mode: "omit" },
    { reason: " \n\t  ", mode: "omit" },
    { reason: raw, mode: "raw" },
    { reason: "x".repeat(17000), mode: "truncate" },
  ] as const
  for (const [index, item] of cases.entries()) {
    const f = fixture(), objective = "o".repeat(4000)
    await f.listener().accept(event("paused", 110, {
      goalID: `goal-${index}`, objective, reason: item.reason,
    }))
    const [record] = f.records.values()
    expect(record.priority).toBe("blocking")
    const card = record.card
    if (card?.kind !== "goal") throw Error("Expected a goal card")
    expect(card.objective).toBe(objective)
    if (item.mode === "omit") expect(card.reason).toBeUndefined()
    if (item.mode === "raw") expect(card.reason).toBe(raw)
    if (item.mode === "truncate") {
      expect(card.reason).toHaveLength(16000)
      expect(card.reason).toEndWith("\n\n… [reason truncated]")
      expect(card.reason).not.toBe(item.reason)
    }
  }
})

test("structured native reads pass reviewer outcome through and query the exact revision", async () => {
  const f = fixture()
  const e = event("paused", 110, { sid: "ses_native", reason: "Choose the next step" })
  const complete = event("complete", 111, { sid: "ses_native" })
  const outcome = {
    headline: "Implementation is verified",
    verified: ["Focused tests pass"],
    unconfirmed: ["Deployment is unchecked"],
    blocking: { criterion: "A target is selected", needed: "Choose staging", from: "Release owner" },
  }
  const reads: unknown[] = []
  const read: GoalReader = async input => {
    reads.push(input)
    const changed = input.status === "paused" ? e : complete
    return { kind: "result", result: { kind: "native", goal: changed.data.goal!, setter: null, outcome } }
  }
  const n = f.listener(100, read)
  await n.accept(e)
  await n.accept(complete)
  expect(reads).toEqual([
    { sessionID: "ses_native", goalID: "goal-1", status: "paused", updatedAt: 110 },
    { sessionID: "ses_native", goalID: "goal-1", status: "complete", updatedAt: 111 },
  ])
  const [record, done] = f.records.values()
  expect(record.priority).toBe("blocking")
  expect(record.body).toBe(outcome.headline)
  expect(record.card).toMatchObject({ kind: "goal", goalID: "goal-1", outcome })
  expect(record.card?.kind === "goal" && record.card.brief).toBeUndefined()
  expect(done.priority).toBe("info")
  expect(done.body).toBe(outcome.headline)
  expect(done.card).toMatchObject({ kind: "goal", status: "complete", outcome })
  expect(f.deliveries).toHaveLength(0)
})

test("tool attribution delivers pause and completion only to the verified setter revision", async () => {
  const f = fixture()
  const paused = event("paused", 110, { sid: "ses_leaf", goalID: "goal-shared" })
  const complete = event("complete", 111, { sid: "ses_leaf", goalID: "goal-shared" })
  const setter = {
    source: "pj.workspace.server/goal.manage" as const,
    sessionID: "ses_captain", messageID: "msg_captain", toolCallID: "call_goal", setAt: 50,
  }
  const outcome = { headline: "Leaf finished", verified: ["Unit test passed"], unconfirmed: [] }
  const read: GoalReader = async input => ({
    kind: "result",
    result: {
      kind: "tool",
      goal: (input.status === "paused" ? paused : complete).data.goal!,
      setter,
      outcome,
    },
  })
  await Promise.all([f.listener(100, read).accept(paused), f.listener(100, read).accept(paused)])
  expect(f.deliveries).toHaveLength(1)
  await f.listener(100, read).accept(complete)
  expect(f.records.size).toBe(0)
  expect(f.deliveries).toHaveLength(2)
  expect(f.deliveries[0]).toMatchObject({
    sessionID: "ses_captain", delivery: "queue", description: "Native goal paused",
    metadata: {
      source: "opencode-async-inbox/goal", goalID: "goal-shared", ownerSessionID: "ses_leaf",
      status: "paused", updatedAt: 110, setterMessageID: "msg_captain", setterToolCallID: "call_goal",
    },
  })
  expect(f.deliveries[1]).toMatchObject({ description: "Native goal complete", metadata: { status: "complete", updatedAt: 111 } })
  expect(f.deliveries[0].id).not.toBe(f.deliveries[1].id)
  expect(f.deliveries[0].text).toStartWith(outcome.headline)
  expect(f.deliveries[0].text).toContain("Objective: Finish the disposable test")
  expect(f.deliveries[0].text).toContain('"verified": [')
  expect(f.deliveries[0].text).toContain('"Leaf finished"')
})

test("null, lookup errors and revision mismatches publish nothing and remain retryable", async () => {
  const f = fixture(), e = event("paused", 110)
  let mode: "null" | "error" | "mismatch" | "native" = "null"
  const read: GoalReader = async () => {
    if (mode === "error") throw Error("lookup unavailable")
    if (mode === "null") return { kind: "result", result: null }
    return {
      kind: "result",
      result: {
        kind: "native", setter: null,
        goal: mode === "mismatch" ? { ...e.data.goal!, updatedAt: 109 } : e.data.goal!,
      },
    }
  }
  const n = f.listener(100, read)
  await expect(n.accept(e)).rejects.toThrow("not yet available")
  expect(f.records.size).toBe(0)
  expect(f.kv.has("goals/v1/ses_disposable")).toBe(false)
  mode = "error"
  await expect(n.accept(e)).rejects.toThrow("lookup unavailable")
  expect(f.records.size).toBe(0)
  mode = "mismatch"
  await expect(n.accept(e)).rejects.toThrow("revision mismatch")
  expect(f.records.size).toBe(0)
  mode = "native"
  await n.accept(e)
  expect(f.records.size).toBe(1)
  expect(f.deliveries).toHaveLength(0)
})

test("tool delivery retries after checkpoint failure keep the exact native message ID", async () => {
  const f = fixture(), e = event("complete", 110, { sid: "ses_leaf" })
  const read: GoalReader = async () => ({
    kind: "result",
    result: {
      kind: "tool", goal: e.data.goal!,
      setter: {
        source: "pj.workspace.server/goal.manage", sessionID: "ses_setter",
        messageID: "msg_set", toolCallID: "call_set", setAt: 50,
      },
    },
  })
  let fails = true
  const n = new GoalNotices({
    ...f.storage,
    set: async (key, value) => {
      if (fails) throw Error("checkpoint failed")
      return f.storage.set(key, value)
    },
  }, f.inbox, 100, {
    read,
    retries: 0,
    deliver: async delivery => { f.deliveries.push(structuredClone(delivery)) },
  })
  await expect(n.accept(e)).rejects.toThrow("checkpoint failed")
  fails = false
  await n.accept(e)
  expect(f.records.size).toBe(0)
  expect(f.deliveries).toHaveLength(2)
  expect(f.deliveries[0].id).toBe(f.deliveries[1].id)
  expect(f.deliveries[0]).toEqual(f.deliveries[1])
})

test("publication and checkpoint failures can redeliver the identical event safely", async () => {
  const f = fixture(), e = event("paused", 110)
  let fails = true
  const n = new GoalNotices(f.storage, {
    publish: async (...args) => {
      if (fails) throw Error("offline")
      return f.inbox.publish(...args)
    },
  }, 100, { retries: 0 })
  await expect(n.accept(e)).rejects.toThrow("offline")
  fails = false
  await n.accept(e)
  expect(f.records.size).toBe(1)
  const g = fixture()
  const brokenStorage: GoalStorage = {
    ...g.storage,
    set: async () => { throw Error("checkpoint failed") },
  }
  await expect(new GoalNotices(brokenStorage, g.inbox, 100, { retries: 0 }).accept(e)).rejects.toThrow("checkpoint")
  await g.listener().accept(e)
  expect(g.records.size).toBe(1)
})

test("bounded retries resolve an exact-version read race without replay or fallback", async () => {
  const f = fixture(), e = event("paused", 110)
  let attempts = 0
  const read: GoalReader = async () => {
    attempts++
    return attempts < 3
      ? { kind: "result", result: null }
      : { kind: "result", result: { kind: "native", goal: e.data.goal!, setter: null } }
  }
  await f.listener(100, read, { retries: 2, retryDelay: 1 }).accept(e)
  expect(attempts).toBe(3)
  expect(f.records.size).toBe(1)
  expect(f.deliveries).toHaveLength(0)
})

test("transient lookup retries stop at the bound without a row or checkpoint", async () => {
  const f = fixture(), e = event("paused", 110)
  let attempts = 0
  const read: GoalReader = async () => { attempts++; throw Error("lookup offline") }
  await expect(f.listener(100, read, { retries: 2, retryDelay: 1 }).accept(e)).rejects.toThrow("lookup offline")
  expect(attempts).toBe(3)
  expect(f.records.size).toBe(0)
  expect(f.kv.has("goals/v1/ses_disposable")).toBe(false)
})

test("retry backoff does not hold the global mutex or stall another session", async () => {
  const f = fixture(), firstEvent = event("paused", 110, { sid: "ses_retry" }), secondEvent = event("paused", 111, { sid: "ses_other" })
  const failed = Promise.withResolvers<void>()
  let attempts = 0
  const firstRead: GoalReader = async () => {
    attempts++
    if (attempts === 1) { failed.resolve(); throw Error("retry lookup") }
    return { kind: "result", result: { kind: "native", goal: firstEvent.data.goal!, setter: null } }
  }
  const secondRead: GoalReader = async () => ({
    kind: "result", result: { kind: "native", goal: secondEvent.data.goal!, setter: null },
  })
  let firstDone = false
  const first = f.listener(100, firstRead, { retries: 1, retryDelay: 40 }).accept(firstEvent).then(() => { firstDone = true })
  await failed.promise
  await f.listener(100, secondRead).accept(secondEvent)
  expect(firstDone).toBe(false)
  expect([...f.records.values()].map(record => record.sessionID)).toEqual(["ses_other"])
  await first
  expect(attempts).toBe(2)
  expect(f.records.size).toBe(2)
})

test("native delivery retry reuses the exact revision message ID", async () => {
  const f = fixture(), e = event("complete", 110, { sid: "ses_leaf" })
  const read: GoalReader = async () => ({
    kind: "result",
    result: {
      kind: "tool", goal: e.data.goal!,
      setter: {
        source: "pj.workspace.server/goal.manage", sessionID: "ses_setter",
        messageID: "msg_set", toolCallID: "call_set", setAt: 50,
      },
    },
  })
  let attempts = 0
  const n = new GoalNotices(f.storage, f.inbox, 100, {
    read, retries: 1, retryDelay: 1,
    deliver: async delivery => {
      attempts++
      f.deliveries.push(structuredClone(delivery))
      if (attempts === 1) throw Error("delivery outcome unknown")
    },
  })
  await n.accept(e)
  expect(attempts).toBe(2)
  expect(f.deliveries.map(delivery => delivery.id)).toEqual([f.deliveries[0].id, f.deliveries[0].id])
  expect(f.records.size).toBe(0)
})

test("bad payload and stream failures are reported; later valid events survive", async () => {
  const f = fixture(), reports: string[] = []
  async function* source() {
    yield { ...event("paused", 110), data: { sessionID: "ses_disposable", goal: { status: "paused" } } } as GoalChange
    yield event("complete", 111)
    throw Error("stream disconnected")
  }
  await listenToGoals(source(), f.listener(), new AbortController().signal, stage => reports.push(stage))
  expect(reports).toEqual(["event", "stream"])
  expect(f.records.size).toBe(1)
})

test("aborted listener admits nothing and reports no intentional shutdown failure", async () => {
  const f = fixture(), controller = new AbortController(), reports: string[] = []
  controller.abort()
  async function* source() { yield event("complete", 111) }
  await listenToGoals(source(), f.listener(), controller.signal, stage => reports.push(stage))
  expect(f.records.size).toBe(0)
  expect(reports).toEqual([])
})

test("event identity distinguishes a same-millisecond resume and second pause", async () => {
  const f = fixture(), a = f.listener(), b = f.listener()
  await a.accept(event("paused", 110, { id: "pause-first" }))
  await a.accept(event("active", 110, { id: "resume" }))
  await b.accept(event("paused", 110, { id: "pause-first" }))
  await b.accept(event("paused", 110, { id: "pause-second" }))
  expect(f.records.size).toBe(2)
})

test("native Effect subscription closes once with the owning scope", async () => {
  const f = fixture(), calls: string[] = [], reports: string[] = []
  const entered = Promise.withResolvers<void>()
  const source = Stream.fromEffect(Effect.acquireRelease(
    Effect.sync(() => { calls.push("subscribe"); entered.resolve() }),
    () => Effect.sync(() => { calls.push("unsubscribe") }),
  )).pipe(Stream.flatMap(() => Stream.fromEffect(Effect.never)))
  await Effect.runPromise(Effect.scoped(Effect.gen(function*() {
    yield* startGoalNotices(source, f.listener(), stage => Effect.sync(() => { reports.push(stage) }))
    yield* Effect.promise(() => entered.promise)
    expect(calls).toEqual(["subscribe"])
    // Leaving the scope, rather than a bespoke stop callback, owns cleanup.
  })))
  expect(calls).toEqual(["subscribe", "unsubscribe"])
  expect(reports).toEqual([])
  expect(f.records.size).toBe(0)
})

test("abort interrupts a stalled stream pull and closes its iterator", async () => {
  const f = fixture(), controller = new AbortController(), reports: string[] = []
  const pulling = Promise.withResolvers<void>()
  let closed = 0
  const source: AsyncIterable<GoalChange> = {
    [Symbol.asyncIterator]() {
      return {
        next: () => { pulling.resolve(); return new Promise(() => {}) },
        return: async () => { closed++; return { done: true, value: undefined } },
      }
    },
  }
  const done = listenToGoals(source, f.listener(), controller.signal, stage => reports.push(stage))
  await pulling.promise
  controller.abort()
  await done
  expect(closed).toBe(1)
  expect(reports).toEqual([])
  expect(f.records.size).toBe(0)
}, 1000)

test("shutdown drains an admitted publication and checkpoint without consuming another event", async () => {
  const f = fixture(), controller = new AbortController()
  const entered = Promise.withResolvers<void>(), release = Promise.withResolvers<void>()
  const notices = new GoalNotices(f.storage, {
    publish: async (...args) => {
      entered.resolve()
      await release.promise
      return f.inbox.publish(...args)
    },
  }, 100)
  async function* source() {
    yield event("paused", 110)
    yield event("complete", 111)
  }
  let stopped = false
  const done = listenToGoals(source(), notices, controller.signal, () => {}).then(() => { stopped = true })
  await entered.promise
  controller.abort()
  await Promise.resolve()
  expect(stopped).toBe(false)
  release.resolve()
  await done
  expect(f.records.size).toBe(1)
  // The committed checkpoint also prevents a later instance from republishing.
  await f.listener().accept(event("paused", 110))
  expect(f.records.size).toBe(1)
}, 1000)
