import { expect, test } from "bun:test"
import { Effect, Exit, Scope, Stream } from "effect"
import plugin from "../../src/plugin/server"
import { AsyncBoundary, recordStore, syntheticAdmission, toPromise } from "../../src/plugin/adapters"

type Context = Parameters<typeof plugin.effect>[0]
function deferred<A = void>() {
  let resolve!: (value: A) => void
  const promise = new Promise<A>(done => { resolve = done })
  return { promise, resolve }
}

test("async boundary preserves typed errors and drains interrupted mutations", async () => {
  const error = { _tag: "Session.NotFoundError" }
  await expect(toPromise(Effect.fail(error))).rejects.toBe(error)
  const boundary = new AsyncBoundary()
  const started = deferred(), finish = deferred()
  let signal!: AbortSignal
  const operation = Effect.runPromise(boundary.effect(async value => {
    signal = value
    started.resolve()
    await finish.promise
    return "persisted"
  }))
  await started.promise
  let closed = false
  const closing = boundary.close().then(() => { closed = true })
  expect(signal.aborted).toBe(true)
  await Promise.resolve()
  expect(closed).toBe(false)
  await expect(boundary.track(async () => "late")).rejects.toThrow("closing")
  finish.resolve()
  expect(await operation).toBe("persisted")
  await closing
})

test("admission treats only definitive missing destination as undeliverable", async () => {
  const payload = {
    endpoint: "synthetic" as const, sessionID: "ses_test", id: "msg_test",
    text: "reply", description: "reply", delivery: "queue" as const,
    metadata: { source: "inbox", threadID: "t", messageID: "m", replyID: "r" },
  }
  for (const [effect, expected] of [
    [Effect.void, "admitted"],
    [Effect.fail({ _tag: "Session.NotFoundError" }), "undeliverable"],
    [Effect.fail(new Error("lost response")), "pending"],
  ] as const) {
    const ctx = { session: { synthetic: () => effect } } as unknown as Context
    expect(await syntheticAdmission(ctx)(payload, new AbortController().signal)).toBe(expected)
  }
  const controller = new AbortController()
  const started = deferred()
  const ctx = { session: { synthetic: () => Effect.sync(() => started.resolve()).pipe(Effect.andThen(Effect.never)) } } as unknown as Context
  const result = syntheticAdmission(ctx)(payload, controller.signal)
  await started.promise
  controller.abort()
  expect(await result).toBe("pending")
})

test("storage adapter awaits lazy Effects and scans the continuation page", async () => {
  const scanned: Array<string | undefined> = []
  const storage = {
    get: () => Effect.succeed(undefined),
    set: () => Effect.void,
    scan: ({ after }: { after?: string }) => Effect.sync(() => {
      scanned.push(after)
      return after
        ? { entries: [{ key: "messages/b", value: { messageID: "b" } }] }
        : { entries: [{ key: "messages/a", value: { messageID: "a" } }], next: "messages/a" }
    }),
  } as unknown as Context["storage"]
  const ids = []
  for await (const record of recordStore(storage).all()) ids.push(record.messageID)
  expect(ids).toEqual(["a", "b"])
  expect(scanned).toEqual([undefined, "messages/a"])
})

function fixture(failTools = false) {
  const order: string[] = []
  const writeStarted = deferred(), writeFinished = deferred()
  const streamStarted = deferred(), providerStreamStarted = deferred()
  let handlers: any
  const rpc = Object.assign(() => ({ events: { subscribe: () =>
    Stream.fromEffect(Effect.sync(() => streamStarted.resolve())).pipe(
      Stream.flatMap(() => Stream.never),
      Stream.ensuring(Effect.sync(() => { order.push("stream closed") })),
    ),
  } }), {
    register: (definition: { id: string }, value: unknown) => Effect.acquireRelease(
      Effect.sync(() => {
        if (definition.id === "async_inbox") handlers = value
        return { events: { emit: () => Effect.void }, dispose: Effect.void }
      }),
      () => Effect.sync(() => { order.push(definition.id === "async_inbox" ? "rpc disposed" : "guard disposed") }),
    ),
  })
  const ctx = {
    rpc, options: {}, location: { directory: "/unused" },
    event: { subscribe: () => Stream.fromEffect(Effect.sync(() => providerStreamStarted.resolve())).pipe(
      Stream.flatMap(() => Stream.never),
      Stream.ensuring(Effect.sync(() => { order.push("provider stream closed") })),
    ) },
    storage: {
      get: () => Effect.succeed(undefined),
      set: () => Effect.promise(async () => {
        writeStarted.resolve()
        await writeFinished.promise
        order.push("write complete")
      }),
      scan: () => Effect.succeed({ entries: [] }),
    },
    tool: { transform: () => failTools ? Effect.die("registration failed") : Effect.acquireRelease(
      Effect.succeed({ dispose: Effect.void }),
      () => Effect.sync(() => { order.push("tools disposed") }),
    ) },
  } as unknown as Context
  return { ctx, order, writeStarted, writeFinished, streamStarted, providerStreamStarted, handlers: () => handlers }
}

test("plugin scope interrupts stream and drains active RPC writes before RPC disposal", async () => {
  const f = fixture()
  const scope = await Effect.runPromise(Scope.make())
  await Effect.runPromise(plugin.effect(f.ctx).pipe(Scope.provide(scope)))
  await Promise.all([f.streamStarted.promise, f.providerStreamStarted.promise])
  const operation = Effect.runPromise(f.handlers().markRead({ items: [{ source: "native", id: "x", revision: 1 }] }))
  await f.writeStarted.promise
  const closing = Effect.runPromise(Scope.close(scope, Exit.void))
  await Bun.sleep(10)
  expect(f.order).not.toContain("rpc disposed")
  f.writeFinished.resolve()
  await operation
  await closing
  expect(f.order).toContain("stream closed")
  expect(f.order).toContain("provider stream closed")
  expect(f.order.indexOf("provider stream closed")).toBeLessThan(f.order.indexOf("rpc disposed"))
  expect(f.order.indexOf("write complete")).toBeLessThan(f.order.indexOf("rpc disposed"))
  await expect(Effect.runPromise(f.handlers().projectRoot({}))).rejects.toThrow("closing")
})

test("partial setup failure releases RPC registration", async () => {
  const f = fixture(true)
  await expect(Effect.runPromise(Effect.scoped(plugin.effect(f.ctx)))).rejects.toThrow("registration failed")
  expect(f.order).toEqual(["rpc disposed"])
})

test("native publication finishes its atomic write before plugin scope releases RPC", async () => {
  const f = fixture()
  const scope = await Effect.runPromise(Scope.make())
  await Effect.runPromise(plugin.effect(f.ctx).pipe(Scope.provide(scope)))
  const operation = Effect.runPromiseExit(f.handlers().publish({
    sessionID: "ses_native", requestID: "native", priority: "info", body: "result",
  }))
  await f.writeStarted.promise
  const closing = Effect.runPromise(Scope.close(scope, Exit.void))
  await Bun.sleep(10)
  expect(f.order).not.toContain("rpc disposed")
  f.writeFinished.resolve()
  await operation
  await closing
  expect(f.order.indexOf("write complete")).toBeLessThan(f.order.indexOf("rpc disposed"))
})
