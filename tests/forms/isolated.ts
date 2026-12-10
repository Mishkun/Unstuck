// macOS: bun tests/forms/isolated.ts. Private service, two locations, fake model only.
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import assert from "node:assert/strict"
import { OpenCode, type OpenCodeClient } from "@opencode/client"
import { Service, type Endpoint } from "@opencode/client/service"
import { nativeForms, settleQuestion, watchQuestions, type Questions } from "../../src/forms/native"

type ToolSelection = (prompt: unknown, tools: string[]) => { name: string; args: object } | undefined
function fakeModel(toolOutputs: string[], fixedAnswer?:string, selectTool?: ToolSelection) {
  return Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
    const { model, messages, stream, tools } = await request.json()
    assert.equal(model, "fake-model")
    const user = messages.findLastIndex((m: { role: string }) => m.role === "user")
    const output = (selectTool ? messages.slice(user + 1) : messages).find((m: { role: string }) => m.role === "tool")
    if (output) toolOutputs.push(String(output.content))
    const common = { id: "chatcmpl-fixed", created: 1, model }
    if (!stream) return Response.json({ ...common, object: "chat.completion", choices: [
      { index: 0, message: { role: "assistant", content: fixedAnswer ?? "OK" }, finish_reason: "stop" },
    ] })
    const selection = selectTool && !fixedAnswer && !output
      ? selectTool(messages[user]?.content, tools?.map((t: { function: { name: string } }) => t.function.name) ?? [])
      : undefined
    const stop = !!fixedAnswer || !!output || (!!selectTool && !selection)
    const choice = stop ? { content: fixedAnswer ?? "OK" } : selection ? {
      tool_calls: [{ index: 0, id: `call_${crypto.randomUUID()}`, type: "function",
        function: { name: selection.name, arguments: JSON.stringify(selection.args) } }],
    } : { tool_calls: [{ index: 0, id: "call_question", type: "function",
      function: { name: "question", arguments: JSON.stringify({ questions: [{
        header: "Region", question: "Which region?", multiple: JSON.stringify(messages).includes("ASK_MULTI"),
        options: [{ label: "Earth", description: "Local" }, { label: "Mars", description: "Remote" }],
      }] }) },
    }] }
    const chunks = [
      { index: 0, delta: { role: "assistant", ...choice }, finish_reason: null },
      { index: 0, delta: {}, finish_reason: stop ? "stop" : "tool_calls" },
    ].map(c => `data: ${JSON.stringify({ ...common, object: "chat.completion.chunk", choices: [c] })}\n\n`)
    return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
  } })
}

export async function until<T>(probe: () => T | undefined | Promise<T | undefined>): Promise<T> {
  const end = Date.now() + 12000
  while (Date.now() < end) {
    const value = await probe()
    if (value !== undefined) return value
    await Bun.sleep(50)
  }
  throw Error("Isolated verification timed out")
}

interface Fixture {
  root: string
  client: OpenCodeClient
  endpoint: Endpoint
  toolOutputs: string[]
}

export async function withFormsService(run: (fixture: Fixture) => Promise<void>, plugin?: string, fixedAnswer?:string,
  options: { inspectLocalProcesses?: boolean; selectTool?: ToolSelection } = {}) {
  const root = await mkdtemp(join(tmpdir(), "inbox-forms-"))
  const toolOutputs: string[] = []
  const fake = fakeModel(toolOutputs,fixedAnswer,options.selectTool)
  let server: Bun.Subprocess | undefined
  try {
    const env = { PATH: process.env.PATH!, HOME: join(root, "home"), TMPDIR: root, OPENCODE_DISABLE_UPDATE: "1",
      XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"), XDG_DATA_HOME: join(root, "data"),
      XDG_STATE_HOME: join(root, "state"), XDG_RUNTIME_DIR: join(root, "runtime"),
      INBOX_PROJECT_ROOT: join(root, "vault") }
    for (const dir of [env.HOME, env.XDG_RUNTIME_DIR, join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode")]) {
      await mkdir(dir, { recursive: true })
    }
    await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
    await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
      ...(plugin ? { plugins: [plugin] } : {}),
      autoupdate: false, share: "disabled", model: "local/fake-model", small_model: "local/fake-model",
      enabled_providers: ["local"], provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Local Fake",
        options: { baseURL: `http://127.0.0.1:${fake.port}/v1`, apiKey: "dummy" },
        models: { "fake-model": { name: "Fake Model" } } } },
    }))
    const reserve = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
    const port = reserve.port!
    await reserve.stop(true)
    const profile = `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`
    const log = Bun.file(join(root, "service.log"))
    // macOS forbids executing /bin/ps from sandbox-exec even with (allow default).
    // Review lifetime tests need the same process-identity check as the installed service.
    const wrapper = options.inspectLocalProcesses ? [] : ["sandbox-exec", "-p", profile]
    server = Bun.spawn([...wrapper, Bun.which("opencode")!, "serve",
      "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"], { cwd: root, env, stdout: log, stderr: log })
    const password = await until(async () => (await log.text()).match(/server password (\S+)/)?.[1])
    const endpoint: Endpoint = { url: `http://127.0.0.1:${port}`, auth: { type: "basic", username: "opencode", password } }
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    await run({ root, client, endpoint, toolOutputs })
  } finally {
    server?.kill()
    if (server) await server.exited
    await fake.stop(true)
    await rm(root, { force: true, recursive: true })
  }
}

if (import.meta.main) await withFormsService(async ({ root, client, toolOutputs }) => {
  let watching: Promise<void> | undefined
  let stop = new AbortController()
  try {
    const api = nativeForms(client)
    let latest: Questions | undefined
    const listen = () => watchQuestions(api, view => { latest = view }, stop.signal)
    watching = listen()
    await until(() => latest)
    for (const tag of ["SINGLE", "MULTI"]) {
      const directory = join(root, tag)
      await mkdir(directory)
      const session = await client.session.create({ location: { directory }, title: tag, model: { providerID: "local", id: "fake-model" } })
      await client.session.prompt({ sessionID: session.id, delivery: "queue", text: `ASK_${tag}` })
    }
    const rows = await until(() => latest?.rows.length === 2 ? latest.rows : undefined)
    assert.equal(new Set(rows.map(r => r.directory)).size, 2)
    stop.abort()
    await watching
    stop = new AbortController()
    latest = undefined
    watching = listen()
    await until(() => latest?.rows.length === 2 ? latest : undefined)
    for (const row of rows) {
      const value = row.sessionTitle === "MULTI" ? ["Earth", "custom"] : "Mars"
      const answer = { [row.fields[0].key]: value }
      assert.equal(await settleQuestion(api, row, answer), "submitted")
      assert.equal(await settleQuestion(api, row, answer), "already-settled")
      assert.deepEqual(await api.detail(row), { status: "answered", answer })
      await until(() => latest && !latest.rows.some(r => r.id === row.id) ? latest : undefined)
    }
    await until(() => toolOutputs.some(output => output.includes("Mars")) &&
      toolOutputs.some(output => output.includes("Earth, custom")) ? true : undefined)
    console.log("Verified: two locations, reconnect, single and multi/custom replies, duplicates, disappearance, waiting tools received answers.")
  } finally {
    stop.abort()
    await watching
  }
})
