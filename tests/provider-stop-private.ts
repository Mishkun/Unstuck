// Standalone OpenCode with disposable state and only loopback provider traffic.
import assert from "node:assert/strict"
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { OpenCode } from "@opencode/client"
import { InboxRpc } from "../src/plugin/rpc"

const start = Date.now()
const root = await realpath(await mkdtemp(join(tmpdir(), "inbox-provider-stop-")))
const primary = { providerID: "test-primary", id: "fixture-primary" }
const backup = { providerID: "test-backup", id: "fixture-backup" }
const quotaMessage = "Your balance is empty. Add balance or switch providers."
const calls: { model: string; messages: string; mode: string }[] = []
let mode: "quota" | "auth" | "success" | "transient" | "held" = "quota"
let release = () => {}
let held = Promise.resolve()
let transientAttempts = 0
const fake = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
  const body = await request.json() as { model: string; messages: unknown[]; stream: boolean }
  assert([primary.id, backup.id].includes(body.model))
  calls.push({ model: body.model, messages: JSON.stringify(body.messages), mode })
  if (body.model === primary.id) {
    if (mode === "held") await held
    if (mode === "quota")
      return Response.json({ error: { type: "insufficient_quota", code: "insufficient_quota", message: quotaMessage } }, { status: 429 })
    if (mode === "auth")
      return Response.json({ error: { type: "invalid_request_error", code: "invalid_api_key", message: "Credentials expired." } }, { status: 401 })
    if (mode === "transient" && ++transientAttempts === 1)
      return Response.json({ error: { type: "rate_limit_error", message: "Transient rate limit." } },
        { status: 429, headers: { "retry-after": "1" } })
  }
  const base = { id: "provider-stop-fixture", model: body.model, created: 1 }
  const text = "Provider stop fixture completed."
  if (!body.stream) return Response.json({ ...base, object: "chat.completion",
    choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }] })
  const chunks = [
    { index: 0, delta: { role: "assistant", content: text }, finish_reason: null },
    { index: 0, delta: {}, finish_reason: "stop" },
  ].map(c => `data: ${JSON.stringify({ ...base, object: "chat.completion.chunk", choices: [c] })}\n\n`)
  return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
} })

async function until<T>(name: string, probe: () => Promise<T | undefined>, timeout = 25000): Promise<T> {
  const end = Date.now() + timeout
  while (Date.now() < end) {
    const value = await probe()
    if (value !== undefined) return value
    await Bun.sleep(70)
  }
  throw Error(`Timed out: ${name}`)
}

const env = { HOME: root, TMPDIR: root, PATH: process.env.PATH!, OPENCODE_DISABLE_UPDATE: "1",
  XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"), XDG_DATA_HOME: join(root, "data"),
  XDG_RUNTIME_DIR: join(root, "runtime"), XDG_STATE_HOME: join(root, "state"), INBOX_PROJECT_ROOT: root }
let server: Bun.Subprocess | undefined
let generation = 0
let log: ReturnType<typeof Bun.file> | undefined
async function connect() {
  const reservation = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
  const port = reservation.port!
  await reservation.stop(true)
  const serverLog = log = Bun.file(join(root, `service-${++generation}.log`))
  server = Bun.spawn(["sandbox-exec", "-p",
    `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`,
    Bun.which("opencode")!, "serve", "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"],
  { cwd: root, env, stdout: serverLog, stderr: serverLog })
  const password = await until("private auth", async () => (await serverLog.text()).match(/server password (\S+)/)?.[1])
  const client = OpenCode.make({ baseUrl: `http://127.0.0.1:${port}`,
    headers: { authorization: `Basic ${Buffer.from("opencode:" + password).toString("base64")}` } })
  const inbox = client.rpc(InboxRpc)
  const requests = { signal: AbortSignal.timeout(180000), location: { directory: root } }
  await until("inbox registration", () => inbox.imageCapabilities({}, requests).catch(() => undefined))
  return { client, inbox, requests }
}

try {
  for (const dir of [join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode"), env.XDG_RUNTIME_DIR])
    await mkdir(dir, { recursive: true })
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  const provider = (id: string) => ({ npm: "@ai-sdk/openai-compatible", name: "Loopback fixture",
    options: { apiKey: "fixture", baseURL: `http://127.0.0.1:${fake.port}/v1` }, models: { [id]: { name: id } } })
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    plugins: [{ package: resolve(import.meta.dir, ".."),
      options: { projectRoot: root, idleHandoff: false, idleHandoffTrustedDirectories: [] } }],
    model: `${primary.providerID}/${primary.id}`, enabled_providers: [primary.providerID, backup.providerID],
    provider: { [primary.providerID]: provider(primary.id), [backup.providerID]: provider(backup.id) },
    autoupdate: false, share: "disabled",
  }))
  let { client, inbox, requests } = await connect()
  const create = (title: string, parentID?: string, model = primary) =>
    client.session.create({ title, parentID, model, location: { directory: root } })
  const context = (sessionID: string) => client.session.context({ sessionID })
  async function terminal(sessionID: string, outcome: "failed" | "succeeded" | "interrupted", since = 0) {
    return until(`session ${outcome}`, async () => {
      const current = await client.session.get({ sessionID })
      if (current.outcome !== outcome || (current.time.idle ?? 0) <= since ||
          (current.time.busy ?? 0) > (current.time.idle ?? 0)) return
      const message = (await context(sessionID)).findLast(m => m.type === "idle")
      if (message?.type === "idle" && message.outcome === outcome && message.time.created === current.time.idle) return message
    })
  }
  const rows = async (sessionID: string) => (await inbox.list({ disposition: "all", limit: 100 }, requests)).items
    .filter(r => r.sessionID === sessionID)
  const row = (sessionID: string, disposition: "open" | "answered" | "expired", revision = 1) =>
    until(`inbox ${disposition} revision ${revision}`, async () =>
      (await rows(sessionID)).find(r => r.disposition === disposition && r.revision >= revision))
  const prompt = (sessionID: string, text: string) => client.session.prompt({ sessionID, text, delivery: "queue" })
  async function fail(sessionID: string, expected = "provider.quota", since = 0) {
    await prompt(sessionID, "Run the provider-stop fixture.")
    const idle = await terminal(sessionID, "failed", since)
    assert.equal(idle.error?.type, expected, JSON.stringify(idle.error))
    return idle
  }
  const reply = (messageID: string, requestID: string, choice?: string, text = "") =>
    inbox.reply({ messageID, requestID, kind: "answer", choice, text }, requests)
  async function heldCall(action: () => Promise<unknown>) {
    mode = "held"
    const received = calls.length
    held = new Promise<void>(resolve => { release = resolve })
    await action()
    await until("provider entered", async () => calls.length > received ? true : undefined)
  }

  const parent = await create("Private provider stop parent")
  const child = await create("Quota child, classifier disabled", parent.id)
  const firstIdle = await fail(child.id)
  const first = await row(child.id, "open")
  assert.equal(first.priority, "blocking")
  assert.equal(first.card?.kind, "decision")
  assert.equal(first.body, "Stopped: balance empty (test-primary/fixture-primary)")
  assert(first.card.brief.includes(quotaMessage))
  assert.deepEqual(first.card.choices.map(c => c.label), ["Switch to test-backup/fixture-backup and continue", "Retry", "Stop"])
  assert.equal((await rows(child.id)).length, 1)
  console.log("PASS quota on child / classifier disabled", child.id, first.messageID)

  // An external run immediately hides the notice. If that run also fails and
  // no answer was sent, the same notice is refreshed and reappears.
  await heldCall(() => prompt(child.id, "Manually retry fixture."))
  assert.equal((await row(child.id, "expired", 2)).messageID, first.messageID)
  // This request was already received by the fixture. The second terminal
  // failure comes from the next HTTP response in that same request.
  mode = "auth"
  release()
  const secondIdle = await terminal(child.id, "failed", firstIdle.time.created)
  assert.equal(secondIdle.error?.type, "provider.auth")
  const second = await row(child.id, "open", 3)
  assert.equal(second.messageID, first.messageID)
  assert.equal((await rows(child.id)).length, 1)
  assert(second.card?.brief?.includes("Credentials expired."))
  console.log("PASS new run expires item; second terminal failure updates same ID", second.messageID, second.revision)

  server!.kill()
  await server!.exited
  ;({ client, inbox, requests } = await connect())
  const restored = await row(child.id, "open")
  assert.equal(restored.messageID, first.messageID)
  mode = "quota"
  const thirdIdle = await fail(child.id, "provider.quota", secondIdle.time.created)
  assert.equal((await row(child.id, "open", 4)).messageID, first.messageID)
  assert.equal((await rows(child.id)).length, 1)
  const switched = await reply(restored.messageID, "switch", "Switch to test-backup/fixture-backup and continue")
  assert.equal(switched.status, "admitted")
  await terminal(child.id, "succeeded", thirdIdle.time.created)
  const model = (await client.session.get({ sessionID: child.id })).model
  assert.equal(model?.providerID, backup.providerID)
  assert.equal(model?.id, backup.id)
  assert(calls.some(c => c.model === backup.id && c.messages.includes("Model switched to test-backup/fixture-backup")))
  assert.equal((await row(child.id, "answered")).messageID, first.messageID)
  assert.equal((await reply(restored.messageID, "switch", "Switch to test-backup/fixture-backup and continue")).id, switched.id)
  assert.equal((await context(child.id)).filter(m => m.id === switched.id).length, 1)
  console.log("PASS restart, switch, resume, settled item, idempotent answer", child.id, restored.messageID, switched.id)

  for (const choice of ["Retry", "Stop", undefined] as const) {
    mode = "quota"
    const session = await create(choice ?? "Free text")
    const idle = await fail(session.id)
    const item = await row(session.id, "open")
    const before = calls.length
    mode = "success"
    const sent = await reply(item.messageID, "answer", choice, choice ? "" : "Use the original model and continue.")
    assert.equal(sent.status, "admitted")
    if (choice === "Stop") {
      await Bun.sleep(350)
      assert.equal(calls.length, before)
      assert.equal((await client.session.get({ sessionID: session.id })).time.idle, idle.time.created)
      assert(!(await context(session.id)).some(m => m.id === sent.id))
    } else {
      await terminal(session.id, "succeeded", idle.time.created)
      assert(calls.slice(before).some(c => c.model === primary.id &&
        c.messages.includes(choice ? "human asked to retry" : "Use the original model and continue.")))
    }
    assert.equal((await row(session.id, "answered")).messageID, item.messageID)
    console.log("PASS", choice ?? "free text", session.id, item.messageID, sent.id)
  }

  const transient = await create("Transient automatic retry")
  mode = "transient"
  await prompt(transient.id, "Run fixture with a transient failure.")
  await terminal(transient.id, "succeeded")
  assert(transientAttempts >= 2)
  assert.deepEqual(await rows(transient.id), [])
  console.log("PASS transient 429 retried automatically", transient.id, transientAttempts)

  const interrupted = await create("Interrupted by the user")
  await heldCall(() => prompt(interrupted.id, "Run fixture until interrupted."))
  await client.session.interrupt({ sessionID: interrupted.id })
  release()
  await terminal(interrupted.id, "interrupted")
  assert.deepEqual(await rows(interrupted.id), [])
  console.log("PASS user interrupt", interrupted.id)

  mode = "quota"
  const completed = await create("Manual resume clears permanently")
  const idle = await fail(completed.id)
  const old = await row(completed.id, "open")
  mode = "success"
  await prompt(completed.id, "Resume successfully outside the inbox.")
  await terminal(completed.id, "succeeded", idle.time.created)
  assert.equal((await row(completed.id, "expired")).messageID, old.messageID)
  console.log("PASS successful external execution closes the item", completed.id, old.messageID)

  const missing = { ...primary, id: "fixture-with-no-route" }
  const unroutable = await create("Model without a route", undefined, missing)
  await fail(unroutable.id, "provider.no-route")
  const noRoute = await row(unroutable.id, "open")
  assert.equal(noRoute.body, "Stopped: model unavailable (test-primary/fixture-with-no-route)")
  assert.equal((await rows(unroutable.id)).length, 1)
  console.log("PASS no-route before a provider call", unroutable.id, noRoute.messageID)
  console.log(`PASS private provider-stop (${((Date.now() - start) / 1000).toFixed(1)}s)`)
} catch (error) {
  if (log) console.error((await log.text()).split("\n").filter(l =>
    l.includes("provider-stop:") || l.includes("session.execution.failed") || /ERROR.*plugin/.test(l))
    .filter(l => !/password|authorization/i.test(l)).slice(-10).map(l => l.slice(0, 400)))
  throw error
} finally {
  release()
  server?.kill()
  if (server) await server.exited
  await fake.stop(true)
  await rm(root, { recursive: true, force: true })
}
