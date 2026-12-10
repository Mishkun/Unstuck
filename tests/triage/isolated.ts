// Private service only: isolated data/config and loopback network, no deployment.
import assert from "node:assert/strict"
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { connect } from "../../src/inbox/client"
import { InboxRpc } from "../../src/plugin/rpc"
import { until, withFormsService } from "../forms/isolated"

const start = performance.now()
const root = await mkdtemp(join(tmpdir(), "inbox-triage-"))
let server: Bun.Subprocess | undefined
try {
  const env = { PATH: process.env.PATH!, HOME: join(root, "home"), TMPDIR: root, OPENCODE_DISABLE_UPDATE: "1",
    XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"),
    XDG_DATA_HOME: join(root, "data"), XDG_STATE_HOME: join(root, "state"), XDG_RUNTIME_DIR: join(root, "runtime") }
  for (const dir of [env.HOME, env.XDG_RUNTIME_DIR, join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode")])
    await mkdir(dir, { recursive: true })
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    plugins: [resolve(import.meta.dir, "../..")], autoupdate: false, share: "disabled",
  }))
  async function boot(round: number) {
    const reserve = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
    const port = reserve.port!
    await reserve.stop(true)
    const log = Bun.file(join(root, `service-${round}.log`))
    server = Bun.spawn(["sandbox-exec", "-p", "(version 1)(allow default)(deny network-outbound)", Bun.which("opencode")!,
      "serve", "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"], { cwd: root, env, stdout: log, stderr: log })
    const password = await until(async () => (await log.text()).match(/server password (\S+)/)?.[1])
    return connect(root, { url: `http://127.0.0.1:${port}`, auth: { type: "basic", username: "opencode", password } })
  }
  const one = await boot(1)
  assert.deepEqual(await one.triageState(), [])
  const session = await one.client.session.create({ location: { directory: root }, title: "Disposable triage" })
  const rpc = one.client.rpc(InboxRpc)
  const options = { location: { directory: root } }
  const older = await rpc.publish({ sessionID: session.id, requestID: "one", body: "Earlier update", priority: "info" }, options)
  const message = await rpc.publish({ sessionID: session.id, threadID: older.threadID, requestID: "two", body: "Latest update", priority: "info" }, options)
  const question = await rpc.publish({sessionID:session.id, threadID:older.threadID, requestID:"ask", body:"Still needs you", priority:"blocking"}, options)
  await one.markRead([{source:"message",id:message.messageID,revision:message.revision}])
  const item = { source: "message" as const, id: message.messageID, revision: message.revision }
  await one.setTriage([item], null)
  assert.deepEqual(await one.unreadCounts(), { blockers: 1, others: 0 })
  assert.equal((await one.list()).length, 3)
  server!.kill()
  await server!.exited
  const two = await boot(2)
  assert.deepEqual((await two.triageState()).map(s => s.id).sort(), [item.id, older.messageID].sort())
  assert.deepEqual(await two.unreadCounts(), { blockers: 1, others: 0 })
  await two.setTriage([{source:"message", id:question.messageID, revision:question.revision}], null)
  await two.setTriage([item], "restore")
  assert.deepEqual(await two.unreadCounts(), { blockers: 0, others: 0 })
  await two.setTriage([item], Date.now() + 1500)
  await until(async () => (await two.triageState()).some(s => s.id === item.id) ? undefined : true)
  assert.deepEqual(await two.unreadCounts(), { blockers: 0, others: 0 })
  assert.equal((await two.history(message.threadID))[0]!.disposition, "open")
} finally {
  server?.kill()
  if (server) await server.exited
  await rm(root, { recursive: true, force: true })
}

await withFormsService(async ({ root, endpoint, client }) => {
  const connection = await connect(root, endpoint)
  const session = await client.session.create({ location: { directory: root }, title: "Disposable native triage",
    model: { providerID: "local", id: "fake-model" } })
  await client.session.prompt({ sessionID: session.id, delivery: "queue", text: "ASK_SINGLE" })
  const form = await until(async () => (await client.session.form.list({ sessionID: session.id }))[0])
  await connection.setTriage([{ source: "native", id: form.id, revision: 1 }], null)
  assert.deepEqual(await connection.unreadCounts(), { blockers: 0, others: 0 })
  assert.equal((await client.session.form.get({ sessionID: session.id, formID: form.id })).state.status, "pending")
  await connection.setTriage([{ source: "native", id: form.id, revision: 1 }], "restore")
  assert.deepEqual(await connection.unreadCounts(), { blockers: 1, others: 0 })
}, resolve(import.meta.dir, "../.."))
console.log(`PASS triage: fresh install, RPC/SDK, private restart persistence, restore, snooze expiry, untouched list/history, native stays pending; ${((performance.now() - start) / 1000).toFixed(1)}s`)
