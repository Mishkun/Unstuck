import assert from "node:assert/strict"
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises"
import { join, resolve } from "node:path"
import { OpenCode } from "@opencode/client"
import { Service, type Endpoint } from "@opencode/client/service"
import { Goal } from "@opencode/schema/goal"
import { GoalFork, type ReadResult, type SetInput } from "../src/rpc"
import { TestGoalSet } from "./helper"

const done = {
  verdict: "done",
  reason: "The disposable evidence is complete.",
  outcome: { headline: "Disposable completion", verified: ["isolated API passed"], unconfirmed: [] },
}
const paused = {
  verdict: "paused",
  reason: "The user asked to pause.",
  outcome: {
    headline: "Paused by reviewer",
    verified: [],
    unconfirmed: ["remaining disposable work"],
    blocking: { criterion: "Finish disposable work", needed: "Resume explicitly", from: "user" },
  },
}

async function until<T>(probe: () => T | undefined | Promise<T | undefined>): Promise<T> {
  const end = Date.now() + 12_000
  while (Date.now() < end) {
    const value = await probe()
    if (value !== undefined) return value
    await Bun.sleep(50)
  }
  throw Error("Goal fork isolated verification timed out")
}

function fakeModel() {
  const waiting: (() => void)[] = []
  let held = true
  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
    const { model, messages, stream } = await request.json()
    assert.equal(model, "fake-model")
    const serialized = JSON.stringify(messages)
    const reviewer = serialized.includes("Stop acting as the assistant")
    if (!reviewer && held) await new Promise<void>(resolve => waiting.push(resolve))
    const answer = reviewer ? JSON.stringify(serialized.includes("Reviewer pause") ? paused : done) : "OK"
    const common = { id: "chatcmpl-fixed", created: 1, model }
    if (!stream) return Response.json({ ...common, object: "chat.completion", choices: [
      { index: 0, message: { role: "assistant", content: answer }, finish_reason: "stop" },
    ] })
    const chunks = [
      { index: 0, delta: { role: "assistant", content: answer }, finish_reason: null },
      { index: 0, delta: {}, finish_reason: "stop" },
    ].map(choice => `data: ${JSON.stringify({ ...common, object: "chat.completion.chunk", choices: [choice] })}\n\n`)
    return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
  } })
  return {
    server,
    release: () => { held = false; waiting.splice(0).forEach(resolve => resolve()) },
  }
}

const base = "/private/var/folders/ld/qhn6pnb56qz_cc_2c1dt5h9r0000gn/T/opencode"
await mkdir(base, { recursive: true })
const root = await mkdtemp(join(base, "goal-fork-"))
const model = fakeModel()
let server: Bun.Subprocess | undefined
try {
  const env = {
    PATH: process.env.PATH!, HOME: join(root, "home"), TMPDIR: root, OPENCODE_DISABLE_UPDATE: "1",
    XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"), XDG_DATA_HOME: join(root, "data"),
    XDG_STATE_HOME: join(root, "state"), XDG_RUNTIME_DIR: join(root, "runtime"),
  }
  for (const dir of [env.HOME, env.XDG_RUNTIME_DIR, join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode")]) {
    await mkdir(dir, { recursive: true })
  }
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    plugins: ["-opencode.goal", resolve(import.meta.dir, ".."), resolve(import.meta.dir, "helper")],
    autoupdate: false, share: "disabled", model: "local/fake-model", small_model: "local/fake-model",
    enabled_providers: ["local"], provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Local Fake",
      options: { baseURL: `http://127.0.0.1:${model.server.port}/v1`, apiKey: "dummy" },
      models: { "fake-model": { name: "Fake Model" } } } },
  }))
  const reserve = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
  const port = reserve.port!
  await reserve.stop(true)
  const profile = `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${model.server.port}"))`
  const log = Bun.file(join(root, "service.log"))
  server = Bun.spawn(["sandbox-exec", "-p", profile, Bun.which("opencode")!, "serve",
    "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"], { cwd: root, env, stdout: log, stderr: log })
  const password = await until(async () => (await log.text()).match(/server password (\S+)/)?.[1])
  const endpoint: Endpoint = { url: `http://127.0.0.1:${port}`, auth: { type: "basic", username: "opencode", password } }
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  const options = { location: { directory: root } }
  const nativeGet = (sessionID: string) => client.rpc(Goal.Definition).get({ sessionID }, options)
  const read = async (sessionID: string, goal: Goal.State, status = goal.status, updatedAt = goal.updatedAt) =>
    await client.rpc(GoalFork.Definition).read({ sessionID, goalID: goal.id, status, updatedAt }, options) as ReadResult | null
  const set = (input: Omit<SetInput, "capability"> & { capability?: string }) =>
    input.capability
      ? client.rpc(GoalFork.Definition).set(input as SetInput, options)
      : client.rpc(TestGoalSet.Definition).set(input, options)
  const create = (title: string) => client.session.create({
    location: { directory: root }, title, model: { providerID: "local", id: "fake-model" },
  })

  const events: unknown[] = []
  const off = client.rpc(Goal.Definition).events.on("changed", event => { events.push(event.data) })
  const captain = await create("Disposable captain")
  const leaf = await create("Disposable leaf")
  const inventory = await until(async () => {
    const value = await client.plugin.list({ location: { directory: root } })
    return value.data.some(plugin => plugin.id === "opencode.async-inbox.goal" && plugin.state.status === "active") ? value : undefined
  })
  assert.equal(inventory.data.find(plugin => plugin.id === "opencode.goal"), undefined)

  await assert.rejects(() => set({
    capability: "x".repeat(43), sessionID: leaf.id, objective: "Must not be written", expected: null,
    setter: { sessionID: captain.id, messageID: "msg_bad", toolCallID: "call_bad" },
  }))
  assert.equal(await nativeGet(leaf.id), null)

  const active = await set({
    sessionID: leaf.id, objective: "Cross session outcome", expected: null,
    setter: { sessionID: captain.id, messageID: "msg_captain", toolCallID: "call_captain" },
  }) as { goal: Goal.State }
  const activeGoal = (await nativeGet(leaf.id))!
  assert.equal(activeGoal.id, active.goal.id)
  const activeRead = await read(leaf.id, activeGoal)
  assert.equal(activeRead?.kind, "tool")
  if (activeRead?.kind !== "tool") throw Error("missing tool attribution")
  assert.equal(activeRead.setter.sessionID, captain.id)
  assert.notEqual(activeRead.setter.sessionID, leaf.id)
  assert.equal(activeRead.outcome, undefined)
  assert.equal(await read(leaf.id, activeGoal, activeGoal.status, activeGoal.updatedAt + 1), null)
  await assert.rejects(() => set({
    sessionID: leaf.id, objective: "Conflicting replacement", expected: null,
    setter: { sessionID: captain.id, messageID: "msg_conflict", toolCallID: "call_conflict" },
  }))
  assert.equal((await nativeGet(leaf.id))!.id, activeGoal.id)

  await client.session.command({ sessionID: leaf.id, name: "goal", text: "pause" })
  const userPaused = (await nativeGet(leaf.id))!
  assert.equal(userPaused.status, "paused")
  const pausedRead = await read(leaf.id, userPaused)
  assert.equal(pausedRead?.kind, "tool")
  assert.equal(pausedRead.outcome, undefined)

  await client.session.command({ sessionID: leaf.id, name: "goal", text: "resume" })
  model.release()
  await client.session.prompt({ sessionID: leaf.id, text: "Produce the disposable evidence." })
  const completed = await until(async () => {
    const goal = await nativeGet(leaf.id)
    return goal?.status === "complete" ? goal : undefined
  })
  assert.equal(Object.hasOwn(completed, "outcome"), false)
  const completedRead = await read(leaf.id, completed)
  assert.equal(completedRead?.kind, "tool")
  assert.deepEqual(completedRead?.outcome, done.outcome)
  assert.equal(await read(leaf.id, activeGoal), null)
  assert.equal((await read(leaf.id, userPaused))?.kind, "tool")

  await client.session.command({ sessionID: leaf.id, name: "goal", text: "clear" })
  assert.equal(await nativeGet(leaf.id), null)
  assert.deepEqual((await read(leaf.id, completed))?.outcome, done.outcome)
  await set({
    sessionID: leaf.id, objective: "Replacement after terminal history", expected: null,
    setter: { sessionID: captain.id, messageID: "msg_replace", toolCallID: "call_replace" },
  })
  assert.deepEqual((await read(leaf.id, completed))?.outcome, done.outcome)

  const native = await create("Disposable native")
  await client.session.command({ sessionID: native.id, name: "goal", text: "Native user pause" })
  await client.session.command({ sessionID: native.id, name: "goal", text: "pause" })
  const nativeGoal = (await nativeGet(native.id))!
  const nativeRead = await read(native.id, nativeGoal)
  assert.equal(nativeRead?.kind, "native")
  assert.equal(nativeRead.outcome, undefined)

  await client.session.command({ sessionID: native.id, name: "goal", text: "clear" })
  await client.session.command({ sessionID: native.id, name: "goal", text: "Reviewer pause" })
  await client.session.prompt({ sessionID: native.id, text: "Reviewer pause" })
  const reviewerPaused = await until(async () => {
    const goal = await nativeGet(native.id)
    return goal?.status === "paused" ? goal : undefined
  })
  const reviewerRead = await read(native.id, reviewerPaused)
  assert.equal(reviewerRead?.kind, "native")
  assert.deepEqual(reviewerRead?.outcome, paused.outcome)

  off()
  for (const event of events) {
    assert.equal(Object.hasOwn(event as object, "outcome"), false)
    assert.equal(Object.hasOwn(event as object, "setter"), false)
  }
  console.log("Verified v2.4.6 disposable fork: loader, native command, atomic set/read, exact revisions, reviewer outcomes, native event shape.")
} catch (error) {
  const diagnostic = await Bun.file(join(root, "service.log")).text()
  console.error(diagnostic.replaceAll(/server password \S+/g, "server password [redacted]"))
  throw error
} finally {
  model.release()
  server?.kill()
  if (server) await server.exited
  await model.server.stop(true)
  await rm(root, { force: true, recursive: true })
}
