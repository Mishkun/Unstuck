// macOS: bun tests/permissions/isolated.ts. Private service, two locations, fake model only.
// Proves discovery across locations, live events, once/reject outcomes reaching
// the tool, duplicates, and an answer given elsewhere.
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import assert from "node:assert/strict"
import { OpenCode } from "@opencode/client"
import { Service, type Endpoint } from "@opencode/client/service"
import { nativePermissions, permissionQuestion, scanPermissions, settlePermission } from "../../src/permissions/native"

const started = Date.now()
const until = async <T>(probe: () => T | undefined | Promise<T | undefined>, ms = 15000): Promise<T> => {
  const end = Date.now() + ms
  while (Date.now() < end) { const v = await probe(); if (v !== undefined) return v; await Bun.sleep(50) }
  throw Error("Isolated permission verification timed out")
}
const outputs: string[] = []
const fake = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
  const body = await request.json()
  const output = body.messages.find((m: { role: string }) => m.role === "tool")
  if (output) outputs.push(String(output.content))
  const marker = JSON.stringify(body.messages).match(/MARK_(\w+)/)?.[1] ?? "none"
  const common = { id: "c", created: 1, model: body.model }
  const choice = output ? { content: "OK" } : { tool_calls: [{ index: 0, id: "call_1", type: "function",
    function: { name: "shell", arguments: JSON.stringify({ command: `echo ran-${marker}`, description: "Print a marker" }) } }] }
  const chunks = [
    { index: 0, delta: { role: "assistant", ...choice }, finish_reason: null },
    { index: 0, delta: {}, finish_reason: output ? "stop" : "tool_calls" },
  ].map(c => `data: ${JSON.stringify({ ...common, object: "chat.completion.chunk", choices: [c] })}\n\n`)
  return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
} })
const root = await mkdtemp(join(tmpdir(), "inbox-permissions-"))
let server: Bun.Subprocess | undefined
const controller = new AbortController()
try {
  const env = { PATH: process.env.PATH!, HOME: join(root, "home"), TMPDIR: root, OPENCODE_DISABLE_UPDATE: "1",
    XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"), XDG_DATA_HOME: join(root, "data"),
    XDG_STATE_HOME: join(root, "state"), XDG_RUNTIME_DIR: join(root, "runtime") }
  for (const d of [env.HOME, env.XDG_RUNTIME_DIR, join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode")]) await mkdir(d, { recursive: true })
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    autoupdate: false, share: "disabled", model: "local/fake-model", small_model: "local/fake-model",
    permissions: [{ action: "shell", resource: "*", effect: "ask" }],
    enabled_providers: ["local"], provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Local Fake",
      options: { baseURL: `http://127.0.0.1:${fake.port}/v1`, apiKey: "dummy" }, models: { "fake-model": { name: "Fake" } } } },
  }))
  const reserve = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
  const port = reserve.port!; await reserve.stop(true)
  const log = Bun.file(join(root, "service.log"))
  // No sandbox-exec: it blocks the shell tool from spawning, so an approval could never run.
  server = Bun.spawn([Bun.which("opencode")!, "serve", "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"],
    { cwd: root, env, stdout: log, stderr: log })
  const password = await until(async () => (await log.text()).match(/server password (\S+)/)?.[1])
  const endpoint: Endpoint = { url: `http://127.0.0.1:${port}`, auth: { type: "basic", username: "opencode", password } }
  const api = nativePermissions(OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) }))
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  let events = 0
  const watching = (async () => { try { for await (const _ of api.changes(controller.signal)) events++ } catch {} })()

  const tags = ["ONCE", "REJECT", "ELSEWHERE"]
  for (const tag of tags) {
    const directory = join(root, tag)
    await mkdir(directory)
    const session = await client.session.create({ location: { directory }, title: tag, model: { providerID: "local", id: "fake-model" } })
    await client.session.prompt({ sessionID: session.id, delivery: "queue", text: `MARK_${tag}` })
  }
  const rows = await until(async () => {
    const view = await scanPermissions(api)
    return view.rows.length === 3 ? view.rows : undefined
  })
  assert.equal(new Set(rows.map(row => row.directory)).size, 3, "one request per location")
  assert.ok(events >= 3, "permission.asked events arrive on one stream across locations")
  const by = (tag: string) => rows.find(row => row.sessionTitle === tag)!
  const shown = permissionQuestion(by("ONCE"))
  assert.equal(shown.body, "Run a shell command: echo ran-ONCE")
  assert.deepEqual((shown.permission as any).resources, ["echo ran-ONCE"])

  const target = (tag: string) => ({ id: by(tag).id, sessionID: by(tag).sessionID })
  assert.equal(await settlePermission(api, target("ONCE"), { decision: "once" }), "submitted")
  assert.equal(await settlePermission(api, target("ONCE"), { decision: "once" }), "already-settled")
  assert.equal(await settlePermission(api, target("REJECT"), { decision: "reject", message: "Not on this host" }), "submitted")
  // Answered elsewhere through OpenCode, then from the Inbox.
  await client.permission.reply({ sessionID: by("ELSEWHERE").sessionID, requestID: by("ELSEWHERE").id, decision: "reject" })
  assert.equal(await settlePermission(api, target("ELSEWHERE"), { decision: "always" }), "already-settled")
  await until(async () => (await scanPermissions(api)).rows.length === 0 ? true : undefined)
  await until(() => outputs.length >= 2 ? true : undefined).catch(error => { console.error("outputs", JSON.stringify(outputs)); throw error })
  assert.ok(outputs.some(output => output.includes("ran-ONCE")), "approved tool ran")
  assert.ok(outputs.some(output => output.includes("permission.rejected") && output.includes("Not on this host")), "rejection message reached the tool")
  assert.ok(!outputs.some(output => output.includes("ran-REJECT") || output.includes("ran-ELSEWHERE")), "rejected tools did not run")
  assert.ok(events >= 6, "permission.replied events arrive")
  controller.abort(); await watching
  console.log(`Verified in ${((Date.now() - started) / 1000).toFixed(1)} s: three locations, live events, once ran, reject message reached the tool, duplicate and elsewhere-answered requests are already settled, list empties.`)
} finally {
  controller.abort()
  server?.kill(); if (server) await server.exited
  await fake.stop(true)
  await rm(root, { force: true, recursive: true })
}
