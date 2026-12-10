// Disposable: print real permission request shapes for edit, webfetch, shell and an outside path.
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { OpenCode } from "@opencode/client"
import { Service, type Endpoint } from "@opencode/client/service"

const until = async <T>(probe: () => T | undefined | Promise<T | undefined>, ms = 15000): Promise<T> => {
  const end = Date.now() + ms
  while (Date.now() < end) { const v = await probe(); if (v !== undefined) return v; await Bun.sleep(50) }
  throw Error("timeout")
}
const calls: Record<string, [string, unknown]> = {
  EDIT: ["edit", { path: "REPLACE/src/app.ts", oldString: "const retries = 3", newString: "const retries = 5" }],
  FETCH: ["webfetch", { url: "https://docs.example.org/guide/permissions", format: "markdown" }],
  SHELL: ["shell", { command: "git fetch -q origin\ngit push --force-with-lease origin release/184", description: "Push the release branch" }],
  OUTSIDE: ["read", { path: "/etc/hosts" }],
}
let root = ""
let editParameters: string[] | undefined
const fake = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
  const body = await request.json()
  const output = body.messages.find((m: { role: string }) => m.role === "tool")
  const tag = JSON.stringify(body.messages).match(/MARK_(\w+)/)?.[1] ?? "SHELL"
  const [name, args] = calls[tag]!
  if (tag === "EDIT" && !output) {
    const edit = body.tools?.find((tool: { function?: { name: string } }) => tool.function?.name === name)
    editParameters = Object.keys(edit?.function.parameters?.properties ?? {})
  }
  const finalArgs = JSON.parse(JSON.stringify(args).replace("REPLACE", join(root, tag)))
  const common = { id: "c", created: 1, model: body.model }
  const choice = output ? { content: "OK" } : { tool_calls: [{ index: 0, id: "call_1", type: "function", function: { name, arguments: JSON.stringify(finalArgs) } }] }
  const chunks = [{ index: 0, delta: { role: "assistant", ...choice }, finish_reason: null }, { index: 0, delta: {}, finish_reason: output ? "stop" : "tool_calls" }]
    .map(c => `data: ${JSON.stringify({ ...common, object: "chat.completion.chunk", choices: [c] })}\n\n`)
  return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
} })
root = await mkdtemp(join(tmpdir(), "inbox-shapes-"))
let server: Bun.Subprocess | undefined
try {
  const env = { PATH: process.env.PATH!, HOME: join(root, "home"), TMPDIR: root, OPENCODE_DISABLE_UPDATE: "1",
    XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"), XDG_DATA_HOME: join(root, "data"),
    XDG_STATE_HOME: join(root, "state"), XDG_RUNTIME_DIR: join(root, "runtime") }
  for (const d of [env.HOME, env.XDG_RUNTIME_DIR, join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode")]) await mkdir(d, { recursive: true })
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    autoupdate: false, share: "disabled", model: "local/fake-model", small_model: "local/fake-model",
    permissions: [{ action: "*", resource: "*", effect: "ask" }],
    enabled_providers: ["local"], provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Local Fake",
      options: { baseURL: `http://127.0.0.1:${fake.port}/v1`, apiKey: "dummy" }, models: { "fake-model": { name: "Fake" } } } },
  }))
  const reserve = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
  const port = reserve.port!; await reserve.stop(true)
  const log = Bun.file(join(root, "service.log"))
  server = Bun.spawn([Bun.which("opencode")!, "serve", "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"], { cwd: root, env, stdout: log, stderr: log })
  const password = await until(async () => (await log.text()).match(/server password (\S+)/)?.[1])
  const endpoint: Endpoint = { url: `http://127.0.0.1:${port}`, auth: { type: "basic", username: "opencode", password } }
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  for (const tag of Object.keys(calls)) {
    const directory = join(root, tag)
    await mkdir(join(directory, "src"), { recursive: true })
    await writeFile(join(directory, "src/app.ts"), "export const name = 'demo'\nconst retries = 3\nexport default retries\n")
    const s = await client.session.create({ location: { directory }, title: tag, model: { providerID: "local", id: "fake-model" } })
    await client.session.prompt({ sessionID: s.id, delivery: "queue", text: `MARK_${tag}` })
  }
  const read = () => Promise.all(Object.keys(calls).map(async tag => (await client.permission.request.list({ location: { directory: join(root, tag) } })).data))
  const all = await until(async () => { const l = await read(); return l.every(x => x.length) ? l : undefined }, 20000).catch(read)
  console.log(JSON.stringify(all, null, 1).replaceAll(root, "<project>"))
  if (!editParameters || !Object.keys(calls.EDIT![1] as object).every(key => editParameters!.includes(key)))
    throw Error(`Edit call arguments do not match the advertised schema: ${JSON.stringify(editParameters)}`)
  console.log("Advertised edit parameters:", editParameters.join(", "))
  if (!all[0]?.some(request => request.action === "edit")) throw Error("No edit permission request captured")
} finally {
  server?.kill(); if (server) await server.exited
  await fake.stop(true)
  await rm(root, { force: true, recursive: true })
}
