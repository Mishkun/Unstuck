import { expect, test } from "bun:test"
import { scanQuestions, settleQuestion, watchQuestions, type NativeForms, type Question } from "../../src/forms/native"

const options = [{ label: "Alpha", value: "A", description: "First" }, { label: "Beta", value: "B" }]
const question: Question = {
  id: "frm_example", sessionID: "ses_example", title: "Questions", directory: "/one",
  metadata: { kind: "question" },
  fields: [
    { key: "q0", title: "Target", type: "string", custom: true, options },
    { key: "q1", title: "Regions", type: "multiselect", custom: true, options },
  ],
}

function fake(overrides: Partial<NativeForms> = {}): NativeForms {
  return {
    active: async () => [question.sessionID],
    session: async () => ({ directory: question.directory }),
    list: async () => [question],
    changes: async function* () {},
    detail: async () => ({ status: "pending" }),
    reply: async () => {},
    ...overrides,
  }
}

test("partial coverage preserves old rows; successful lists replace them and filter/deduplicate", async () => {
  const other: Question = { ...question, id: "frm_other", sessionID: "ses_other", directory: "/two" }
  const api = fake({
    active: async () => [question.sessionID, other.sessionID],
    session: async sid => ({ directory: sid === other.sessionID ? "/two" : "/one" }),
    list: async dir => {
      if (dir === "/two") throw Error("offline")
      return [question, question, { ...question, id: "frm_login", metadata: { kind: "login" } }]
    },
  })
  const result = await scanQuestions(api, [other])
  expect(result.rows.map(q => q.id).sort()).toEqual([question.id, other.id].sort())
  expect(result.unavailable).toEqual([{ scope: "location", target: "/two" }])
})

test("subscribe before discovery, rescan when invalidated mid-read, reconnect lists missed state", async () => {
  const stop = new AbortController()
  const listed = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  let connection = 0, reads = 0
  const api = fake({
    changes: async function* () {
      connection++
      yield "connected"
      if (connection === 1) {
        await listed.promise
        yield "changed"
        release.resolve()
      } else {
        await new Promise(resolve => stop.signal.addEventListener("abort", resolve, { once: true }))
      }
    },
    list: async () => {
      if (++reads === 1) { listed.resolve(); await release.promise; return [] }
      return connection === 1 ? [question] : []
    },
  })
  const visible: number[] = []
  await watchQuestions(api, view => {
    if (!view.unavailable.length) visible.push(view.rows.length)
    if (connection === 2) stop.abort()
  }, stop.signal)
  expect(visible).toEqual([1, 0])
  expect(reads).toBe(3)
})

test("uncertain write checks exact detail once without sending another answer", async () => {
  for (const status of ["answered", "cancelled", "pending", "unavailable"] as const) {
    let writes = 0, reads = 0
    const api = fake({
      reply: async () => { writes++; throw Error("timeout") },
      detail: async target => {
        expect(target).toEqual(question)
        reads++
        if (status === "unavailable") throw Error("offline")
        return status === "answered" ? { status, answer: { q0: "other user's answer" } } : { status }
      },
    })
    expect(await settleQuestion(api, question, { q0: "A" })).toBe(
      status === "unavailable" ? "unknown" : status === "pending" ? "pending" : "already-settled")
    expect([writes, reads]).toEqual([1, 1])
  }
})

test("stop interrupts pending discovery and subscription without publishing late results", async () => {
  const stop = new AbortController()
  const started = Promise.withResolvers<void>()
  const release = Promise.withResolvers<string[]>()
  let subscriptionSignal: AbortSignal | undefined
  let returned = 0, published = 0
  const api = fake({
    active: () => { started.resolve(); return release.promise },
    changes: signal => {
      subscriptionSignal = signal
      let first = true
      return {
        [Symbol.asyncIterator]() {
          return {
            next: () => first
              ? (first = false, Promise.resolve({ value: "connected", done: false as const }))
              : new Promise<IteratorResult<unknown>>(() => {}),
            return: async () => { returned++; return { value: undefined, done: true } },
          }
        },
      }
    },
  })
  const watching = watchQuestions(api, () => { published++ }, stop.signal)
  await started.promise
  stop.abort()
  await watching
  expect(subscriptionSignal?.aborted).toBe(true)
  expect(returned).toBe(1)
  release.resolve([question.sessionID])
  await Bun.sleep(10)
  expect(published).toBe(0)
})

test("discovery bounds parallel session and location reads to eight", async () => {
  let inFlight = 0, maximum = 0
  const read = async () => {
    maximum = Math.max(maximum, ++inFlight)
    await Bun.sleep(1)
    inFlight--
  }
  const result = await scanQuestions(fake({
    active: async () => Array.from({ length: 20 }, (_, i) => String(i)),
    session: async id => { await read(); return { directory: `/${id}` } },
    list: async () => { await read(); return [] },
  }))
  expect(maximum).toBe(8)
  expect(result).toEqual({ rows: [], unavailable: [] })
})

test("service and session gaps retain rows until an authoritative location scan replaces them", async () => {
  const offline = async (): Promise<never> => { throw Error("offline") }
  expect(await scanQuestions(fake({ active: offline }), [question])).toEqual({
    rows: [question], unavailable: [{ scope: "service", target: "active sessions" }],
  })
  expect(await scanQuestions(fake({ session: offline }), [question])).toEqual({
    rows: [question], unavailable: [{ scope: "session", target: question.sessionID }],
  })
  expect(await scanQuestions(fake({
    active: async () => [question.sessionID, "ses_neighbor"],
    session: async id => id === question.sessionID ? offline() : { directory: question.directory },
    list: async () => [],
  }), [question])).toEqual({
    rows: [], unavailable: [{ scope: "session", target: question.sessionID }],
  })
})

test("polling reconciles missed events and stops with the watcher", async () => {
  const stop = new AbortController()
  let reads = 0
  const sizes: number[] = []
  await watchQuestions(fake({
    changes: async function* (signal) {
      yield "connected"
      await new Promise(resolve => signal.addEventListener("abort", resolve, { once: true }))
    },
    list: async () => ++reads === 1 ? [question] : [],
  }), view => {
    sizes.push(view.rows.length)
    if (reads === 2) stop.abort()
  }, stop.signal)
  expect(sizes).toEqual([1, 0])
  expect(reads).toBe(2)
}, 8000)
