import { expect, test } from "bun:test"
import { PassThrough } from "node:stream"
import { runStdio, type createBridge } from "./bridge"

const deferred = () => Promise.withResolvers<void>()

test("a project preview can paint while live activity and the selected detail are still loading", async () => {
  const slow = deferred(), started = deferred(), painted = deferred()
  const bridge = {
    watchChanged: () => () => {},
    close: async () => {},
    handle: async (request: any, _: unknown, after?: Promise<void>) => {
      await after
      if (request.method === "projects.list") { started.resolve(); await slow.promise }
      if (request.method === "projects.preview") painted.resolve()
      return {id:request.id,ok:true,result:[]}
    },
  } as unknown as ReturnType<typeof createBridge>
  const input = new PassThrough()
  const running = runStdio(bridge,input,()=>{})
  try {
    input.write('{"id":"live","method":"projects.list"}\n')
    await started.promise
    input.write('{"id":"preview","method":"projects.preview"}\n')
    await Promise.race([painted.promise,Bun.sleep(1000).then(()=>{throw Error("Preview blocked by live catalog")})])
  } finally {slow.resolve(); input.end(); await running}
})

test("history bypasses a slow draft read but cannot overtake a prior mutation", async () => {
  const draft = deferred(), draftStarted = deferred(), history = deferred(), mutation = deferred(), mutationStarted = deferred()
  const events: string[] = []
  const bridge = {
    watchChanged: () => () => {},
    close: async () => {},
    handle: async (request: any, _: unknown, after?: Promise<void>) => {
      await after
      events.push(request.id)
      if (request.method === "draft.get") { draftStarted.resolve(); await draft.promise }
      if (request.method === "reply") { mutationStarted.resolve(); await mutation.promise }
      if (request.method === "history") history.resolve()
      return { id: request.id, ok: true as const, result: [] }
    },
  } as unknown as ReturnType<typeof createBridge>
  const input = new PassThrough()
  const running = runStdio(bridge, input, () => {})
  const send = (id: string, method: string) => input.write(JSON.stringify({ id, method }) + "\n")
  try {
    send("draft", "draft.get")
    await draftStarted.promise
    send("fast-history", "history")
    await Promise.race([history.promise, Bun.sleep(1000).then(() => { throw Error("History blocked by draft read") })])
    expect(events).toEqual(["draft", "fast-history"])
    draft.resolve()
    send("reply", "reply")
    await mutationStarted.promise
    send("ordered-history", "history")
    // Let stdin scheduling reach the read barrier without depending on RPC timing.
    await Bun.sleep(10)
    expect(events).not.toContain("ordered-history")
    mutation.resolve()
    input.end()
    await running
    expect(events).toEqual(["draft", "fast-history", "reply", "ordered-history"])
  } finally {
    draft.resolve(); mutation.resolve(); input.end()
    await running
  }
})
