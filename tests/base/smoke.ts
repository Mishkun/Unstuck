import assert from "node:assert/strict"
import { mkdir, rename, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { Service } from "@opencode/client/service"
import { connect } from "../../src/inbox/client"
import { InboxRpc } from "../../src/plugin/rpc"

const root = process.cwd(), repo = join(import.meta.dir, "../..")
assert(root === process.env.HOME && root.includes("/inbox-base.") && process.env.XDG_STATE_HOME === join(root, "state"))
const started = performance.now()
let toolCalls = 0
const fake = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(req) {
  const body = await req.json()
  assert.equal(body.model, "fake-model")
  const calls = body.tools?.some((t: {function:{name:string}}) => t.function.name === "inbox_publish") && !body.messages.some((m: {role:string}) => m.role === "tool")
  const info = body.messages.some((m: {content:unknown}) => JSON.stringify(m.content).includes("INFO_MARK"))
  const args = { requestID: "original", priority: info ? "info" : "async", body: info ? "Build passed" : "Which release?" }
  const delta = calls ? { role: "assistant", tool_calls: [{ index: 0, id: "call_inbox", type: "function", function: { name: "inbox_publish", arguments: JSON.stringify(args) } }] } : { role: "assistant", content: "Done" }
  if (calls) toolCalls++
  const chunks = [[delta, null], [{}, calls ? "tool_calls" : "stop"]].map(([delta, finish_reason]) => `data: ${JSON.stringify({ id: "chat", model: "fake-model", created: 1, object: "chat.completion.chunk", choices: [{index: 0, delta, finish_reason}] })}\n\n`)
  return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
} })
const config = {
  plugins: [repo], autoupdate: false, share: "disabled", model: "local/fake-model", small_model: "local/fake-model", enabled_providers: ["local"],
  provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Loopback", options: { baseURL: `http://127.0.0.1:${fake.port}/v1`, apiKey: "dummy" }, models: { "fake-model": {name:"Fake model"} } } },
}
const file = join(root, "state/opencode/service.json")
const profile = `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`
const opencode = Bun.which("opencode")!
const version = Bun.spawnSync([opencode, "--version"]).stdout.toString().trim().replace(/^opencode v/, "")
const ensure = () => Service.ensure({ file, version, command: ["/usr/bin/sandbox-exec", "-p", profile, opencode, "serve", "--service", "--hostname", "127.0.0.1", "--port", "0"], env: { OPENCODE_CONFIG_CONTENT: JSON.stringify(config) } })
try {
  const endpoint = await ensure()
  const reader = await connect(join(root, "reader"), endpoint)
  const rpc = reader.client.rpc(InboxRpc)
  const options = { location: {directory: reader.directory}, signal: AbortSignal.timeout(30000) }
  assert.deepEqual(await reader.list(), [])
  const sids: string[] = []
  for (const name of ["a", "b"]) {
    const directory = join(root, name)
    const s = await reader.client.session.create({ location: {directory}, title: `Session ${name}`, model: {providerID: "local", id: "fake-model"} })
    assert.equal(s.location.directory, directory)
    sids.push(s.id)
    await reader.client.session.prompt({ sessionID: s.id, text: name === "b" ? "INFO_MARK" : "ASYNC_MARK" })
    await reader.client.experimental.session.wait({sessionID: s.id}, { signal: AbortSignal.timeout(15000) })
  }
  assert.equal(toolCalls, 2)
  for (const path of ["projects/current", ".archived/former"]) {
    const dir = join(root, "vault", path)
    await mkdir(dir, {recursive:true})
    await writeFile(join(dir, "README.md"), `---\ntype: project\ntitle: "${path}"\nstatus: in-progress\nareas: []\nopencode_sessions: ["[${sids[0]}](raycast://script-commands/opencode-session?arguments=${sids[0]})"]\nupdated: 2026-12-01\n---\n# ${path}\n`)
  }
  const [question, info] = await reader.list()
  assert.equal(question.body, "Which release?")
  assert.equal(info.body, "Build passed")
  assert.equal(question.sessionID, sids[0])
  assert.deepEqual(question.projects.map(p => p.path).sort(), [".archived/former", "projects/current"])
  assert.equal(info.projectStatus, "ok")
  assert.equal(info.sessionStatus, "known")
  const retry = await rpc.publish({sessionID:sids[0], requestID:"original", priority:"async", body:question.body}, options)
  assert.equal(retry.messageID, question.messageID)
  const follow = await rpc.publish({sessionID:sids[0], requestID:"continuation", threadID:question.threadID, priority:"ack", body:"Confirm selection"}, options)
  const page = await rpc.list({limit:1,project:".archived/former"}, options)
  assert.equal((await rpc.list({cursor:page.next,limit:1,project:".archived/former"}, options)).items[0].messageID,follow.messageID)
  assert.equal((await rpc.list({priority:"info"},options)).items.length,1)
  async function menuCounts() {
    const process = Bun.spawn([Bun.which("bun")!,join(repo,"src/menubar/counts.ts")],{cwd:reader.directory,stdout:"pipe",stderr:"pipe"})
    assert.equal(await process.exited,0,"menu-bar count reader must reach the private service")
    return JSON.parse(await new Response(process.stdout).text())
  }
  assert.deepEqual(await menuCounts(),{blockers:0,others:3})
  await reader.markRead([{ source: "message", id: question.messageID, revision: question.revision }])
  assert.deepEqual(await menuCounts(), { blockers: 0, others: 2 })
  assert((await reader.history(question.threadID)).some(row => row.body === "Confirm selection"))
  await rpc.update({sessionID:sids[0],messageID:question.messageID,body:"Which target?",priority:"blocking"},options)
  assert((await reader.list()).some(row => row.messageID === question.messageID && row.body === "Which target?"))
  await rpc.update({sessionID:sids[1],messageID:info.messageID,disposition:"expired"},options)
  assert(!(await reader.list()).some(row => row.messageID === info.messageID))
  const beforeRestart=await menuCounts()
  await Service.stop({ file, pty:"clear" })
  const reopened = await connect(join(root,"reader"), await ensure())
  assert.deepEqual(await reopened.unreadCounts(),beforeRestart)
  assert.deepEqual((await reopened.list()).map(r => r.messageID), [question.messageID,follow.messageID])
  assert.equal((await reopened.history(info.threadID))[0].disposition,"expired")
  await reopened.client.session.remove({sessionID:sids[1]})
  const deleted = (await reopened.history(info.threadID))[0]
  assert.equal(deleted.sessionStatus, "missing", deleted.title)
  await rename(join(root,"vault"), join(root,"offline-vault"))
  assert.equal((await reopened.history(question.threadID))[0].projectStatus, "unavailable")
  console.log(`PASS: two real tool calls, two locations, archived + active pj, idempotency, filtered second page, read receipts, history, update and expiry, service restart, deleted session and unavailable project; ${((performance.now()-started)/1000).toFixed(1)}s`)
} finally {
  if (await Bun.file(file).exists()) await Service.stop({file,pty:"clear"})
  fake.stop(true)
}
