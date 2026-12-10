// Run only with images-smoke.zsh: isolated HOME, local fake model, no real replies.
import assert from "node:assert/strict"
import { join } from "node:path"
import { spawn } from "node:child_process"
import { Service } from "@opencode/client/service"
import { connect } from "../../src/inbox/client"
import { InboxRpc } from "../../src/plugin/rpc"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import { createBridge } from "../../integrations/rune/bridge"
import { createRemoteTransport } from "../../src/remote"
import { REMOTE_BRIDGE } from "../../src/remote/bridge"

const root = process.cwd(), file = join(root, "state/opencode/service.json")
assert(root === process.env.HOME && root.includes("/inbox-images.") && process.env.XDG_STATE_HOME === join(root, "state"))
const image = { name: "fixture.png", mime: "image/png" as const,
  data: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEklEQVR4nGP4z8DAAMIM/4EAAB/uBfsL2WiLAAAAAElFTkSuQmCC" }
const secondImage = { ...image, id: "image-second",
  data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNg+M8AAAICAQB7CYF4AAAAAElFTkSuQmCC" }
const requests: any[] = []
const fake = Bun.serve({
  hostname: "127.0.0.1", port: 0,
  async fetch(req) {
    requests.push(await req.json())
    return new Response([
      `data: ${JSON.stringify({ id: "chat", created: 1, model: "fake-model", object: "chat.completion.chunk", choices: [{ index: 0, delta: { role: "assistant", content: "Fixture received" }, finish_reason: null }] })}\n\n`,
      `data: ${JSON.stringify({ id: "chat", created: 1, model: "fake-model", object: "chat.completion.chunk", choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\n\n`,
      "data: [DONE]\n\n",
    ].join(""), { headers: { "content-type": "text/event-stream" } })
  },
})
const config = {
  plugins: [join(import.meta.dir, "../..")], autoupdate: false, share: "disabled",
  model: "local/fake-model", small_model: "local/fake-model", enabled_providers: ["local"],
  provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Loopback",
    options: { baseURL: `http://127.0.0.1:${fake.port}/v1`, apiKey: "dummy" },
    models: { "fake-model": { name: "Fake", attachment: true, modalities: { input: ["text", "image"], output: ["text"] } } },
  } },
}
const transport = createRemoteTransport({ label: "fixture", sshHost: "example-host", directory: root }, {
  spawnSSH: () => spawn("/usr/bin/python3", ["-u", "-c", REMOTE_BRIDGE], { stdio: "pipe", env: { ...process.env } }),
  requestTimeoutMs: 10000,
})
const start = performance.now()
let bridge: ReturnType<typeof createBridge> | undefined
try {
  const endpoint = await Service.ensure({
    file,
    command: ["/usr/bin/sandbox-exec", "-p",
      `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`,
      Bun.which("opencode")!, "serve", "--service", "--hostname", "127.0.0.1", "--port", "0"],
    env: { OPENCODE_CONFIG_CONTENT: JSON.stringify(config) },
  })
  const local = await connect(root, endpoint)
  await local.list()
  const remote = await connect(root, await transport.endpoint())
  const inbox = aggregateInbox([
    { id: "local", label: "local", discover: async () => local },
    { id: "remote", label: "simulated SSH", remote: true, discover: async () => remote },
  ])
  bridge = createBridge({ inbox })
  let seq = 0
  async function request(method: string, params: object) {
    const response = await bridge!.handle({ id: String(++seq), method, params })
    assert(response.ok, JSON.stringify(response))
    return response.result as any
  }
  for (const host of ["local", "remote"]) {
    const c = host === "local" ? local : remote
    const rpc = c.client.rpc(InboxRpc), options = { location: { directory: root } }
    assert.deepEqual(await rpc.imageCapabilities({}, options), { version: 2, maxImages: 4, maxBytes: 2097152 })
    const session = await c.client.session.create({ title: "Image fixture", location: { directory: root }, model: { id: "fake-model", providerID: "local" } })
    const message = await rpc.publish({ sessionID: session.id, requestID: `post-${host}`, priority: "async", body: `Image fixture ${host}` }, options)
    const messageID = identity(host, "message", message.messageID)
    const draft = { kind: "answer", text: "Compare \uFFFC with \uFFFC, then discard \uFFFC.", requestID: `image-${host}`,
      images: [{ ...image, id: "image-first" }, secondImage, { ...image, id: "image-removed", name: "removed.png" }] }
    await request("draft.save", { messageID, draft })
    assert.deepEqual(await request("draft.get", { messageID }), draft)
    assert(!JSON.stringify(await c.history(message.threadID)).includes(image.data), "unsent bytes leaked")
    draft.images.pop()
    draft.text = "Compare \uFFFC with \uFFFC, page 4."
    await request("draft.save", { messageID, draft })
    const reply = await request("reply", { messageID, draft })
    assert.equal(reply.status, "admitted")
    assert.equal(await request("draft.get", { messageID }), null)
    await c.client.experimental.session.wait({ sessionID: session.id }, { signal: AbortSignal.timeout(15000) })
    const context = await c.client.session.context({ sessionID: session.id })
    const users = context.filter(message => message.type === "user")
    assert.equal(users.length, 1)
    assert(users[0]!.text.endsWith("Compare [attachment 1: fixture.png] with [attachment 2: fixture.png], page 4."))
    assert.deepEqual(users[0]!.files?.map(image => image.name), ["fixture.png", "fixture.png"])
    assert(!JSON.stringify(users).includes("removed.png"))
    const captured = JSON.stringify(requests.at(-1))
    const first = captured.indexOf(`data:image/png;base64,${image.data}`)
    const second = captured.indexOf(`data:image/png;base64,${secondImage.data}`)
    assert(first >= 0 && second > first, "model did not receive both PNGs in anchor order")
    const history = await c.history(message.threadID)
    const activity = history.find(row => row.activity?.type === "reply")?.activity
    assert(activity?.type === "reply")
    assert.equal(activity.reply.text, draft.text)
    assert.deepEqual(activity.reply.images, draft.images.map(({ id, name, mime, data }) => ({ id, name, mime, size: Buffer.byteLength(data, "base64") })))
    assert(!JSON.stringify(history).includes(image.data), "history leaked image bytes")
    await request("reply", { messageID, draft })
    assert.equal((await c.client.session.context({ sessionID: session.id })).filter(m => m.type === "user").length, 1)
    const followup = { ...draft, kind: "followup", requestID: `followup-${host}`, text: "\uFFFC", images: [secondImage] }
    assert.equal((await request("reply", { messageID, draft: followup })).status, "admitted")
    await c.client.experimental.session.wait({ sessionID: session.id }, { signal: AbortSignal.timeout(15000) })
    assert.equal((await c.client.session.context({ sessionID: session.id })).filter(m => m.type === "user").length, 2)
    console.log(`PASS ${host}: private restore/removal, ordered same-name PNG delivery, structured history, deduplication and image-only follow-up`)
  }
  console.log(`Image scenario passed in ${((performance.now() - start) / 1000).toFixed(1)}s`)
} finally {
  await bridge?.close()
  await transport.close()
  if (await Bun.file(file).exists()) await Service.stop({ file, pty: "clear" })
  fake.stop(true)
}
