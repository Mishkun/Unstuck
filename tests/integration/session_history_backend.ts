// Run from the checkout with a local OpenCode binary: bun tests/integration/session_history_backend.ts
import assert from "node:assert/strict"
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { createInterface } from "node:readline"
import { spawn } from "node:child_process"
import { once } from "node:events"
import { Service } from "@opencode/client/service"
import { OpenCode } from "@opencode/client"
import { identity } from "../../src/federation/aggregate"
import { publicationID } from "../../src/inbox/model"
import { InboxRpc } from "../../src/plugin/rpc"
import { FixtureRpc } from "./session_history_fixture_plugin"
import type { SessionHistoryItem } from "../../src/inbox/session-history"

const binary = Bun.which("opencode")
assert(binary, "OpenCode is required")
const scratch = await realpath(await mkdtemp(join(tmpdir(), "inbox-history.")))
const repo = join(import.meta.dir, "../..")
const version = Bun.spawnSync([binary, "--version"]).stdout.toString().trim().replace(/^opencode v/, "")
const directory = join(scratch, "vault")
const meter = join(scratch, "scans")
const plugin = join(scratch, "fixture-plugin")
const registration = join(scratch, "state/opencode/service.json")
const proxyRegistration = join(scratch, "proxy.json")
const base = 1_700_000_000_000
const baseline = process.argv.includes("--baseline")
const layout = Object.fromEntries(["config", "cache", "data", "state"].map(name =>
  [`XDG_${name.toUpperCase()}_HOME`, join(scratch, name)]))
const env = { ...layout, HOME: scratch, TMPDIR: join(scratch, "tmp"), PATH: process.env.PATH!,
  INBOX_PROJECT_ROOT: directory, SESSION_HISTORY_FIXTURE_METER: meter, OPENCODE_DISABLE_UPDATE: "1",
  OPENCODE_CONFIG_CONTENT: JSON.stringify({
    plugins: [plugin],
    autoupdate: false, share: "disabled",
  }),
}
const previousEnv = process.env
let proxy: ReturnType<typeof Bun.serve> | undefined
const children = new Set<ReturnType<typeof startBridge>>()
let startedService = false
try {
  for (const path of [...Object.values(layout), env.TMPDIR, directory, plugin, join(scratch, "cache/opencode")])
    await mkdir(path, {recursive: true})
  await writeFile(join(scratch, "cache/opencode/models.json"), "{}")
  await writeFile(meter, "")
  await writeFile(join(plugin, "package.json"), JSON.stringify({name: "inbox-history-fixture", type: "module", exports: "./index.ts"}))
  await writeFile(join(plugin, "index.ts"), `export { default } from ${JSON.stringify(join(import.meta.dir, "session_history_fixture_plugin.ts"))}
`)
  // Service.ensure starts with clean state. On macOS, deny external network for the private Core.
  process.env = env
  const serve = [binary, "serve", "--service", "--hostname", "127.0.0.1", "--port", "0"]
  if (process.platform === "darwin") serve.unshift("/usr/bin/sandbox-exec", "-p", '(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:*"))')
  startedService = true
  const endpoint = await Service.ensure({file: registration, version, command: serve, env})
  const client = OpenCode.make({baseUrl: endpoint.url, headers: Service.headers(endpoint)})
  const options = {location: {directory}, signal: AbortSignal.timeout(30_000)}
  const other = await client.session.create({location: {directory}, title: "Other fixture"})
  const original = await client.session.create({location: {directory}, title: "History fixture"})
  const sessionID = "ses_HistoryFixtureImported"
  const native = Array.from({length: 2400}, (_, index) => ({
    type: "user", id: `msg_${String(index).padStart(5, "0")}`, text: `Native fixture ${index}`,
    time: {created: index === 0 ? base + 5000 : base + Math.floor(index / 3)},
  }))
  const imported = await client.experimental.session.import({
    info: {...original, id: sessionID}, messages: native,
  }, options)
  assert.equal(imported.id, sessionID)
  for (let attempt = 0;; attempt++) {
    try { await client.rpc(FixtureRpc).seed({sessionID, otherID: other.id}, options); break }
    catch (error) {
      if (attempt === 24 || (error as {type?: string}).type !== "rpc.unavailable") throw error
      await Bun.sleep(125)
    }
  }
  await writeFile(meter, "")
  const counts = {nativePages: 0, nativeRows: 0, inboxRPC: 0, inboxRows: 0}
  let newestTimestampPage: number | undefined
  const nativePath = `/api/session/${sessionID}/message`
  proxy = Bun.serve({hostname: "127.0.0.1", port: 0, async fetch(request) {
    const url = new URL(request.url)
    const upstream = await fetch(new URL(url.pathname + url.search, endpoint.url), {
      method: request.method, headers: request.headers,
      body: request.body, signal: request.signal,
    })
    const nativeRead = url.pathname === nativePath
    const inboxRead = url.pathname.endsWith("/sessionHistoryInbox")
    if (!nativeRead && !inboxRead) return upstream
    const payload = await upstream.json()
    if (nativeRead) {
      counts.nativePages++
      counts.nativeRows += payload.data?.length ?? 0
      if (payload.data?.some((item: {id: string}) => item.id === native[0]!.id)) newestTimestampPage ??= counts.nativePages
    } else {
      counts.inboxRPC++
      counts.inboxRows += payload.output?.length ?? 0
    }
    return Response.json(payload, {status: upstream.status})
  }})
  await writeFile(proxyRegistration, JSON.stringify({
    ...JSON.parse(await Bun.file(registration).text()), url: proxy.url.origin,
  }), {mode: 0o600})
  const bridge = startBridge()
  children.add(bridge)
  const scope = identity("local", "session", sessionID)
  const expected = [...native.map(m => ({id: m.id, text: m.text, role: "user", at: new Date(m.time.created).toISOString()})),
    ...Array.from({length: 200}, (_, index) => ({
      id: publicationID(sessionID, `fixture-${index}`), text: `Inbox fixture ${index}`,
      role: "inbox", at: new Date(base + Math.floor(index / 3)).toISOString(),
    })),
  ].sort((a, b) => a.at < b.at ? -1 : a.at > b.at ? 1 : a.id < b.id ? -1 : 1)
    .map(item => ({...item, id: identity("local", "history", item.id)}))
  async function measure() {
    const scans = (await Bun.file(meter).text()).trim().split("\n").filter(Boolean).map(Number)
    return {...counts, inboxScans: scans.length, inboxScannedRows: scans.reduce((a, b) => a + b, 0)}
  }
  const read = async (cursor?: string) => {
    const answer = await bridge.ask(scope, cursor)
    if (!answer.ok) throw Error(JSON.stringify(answer))
    return answer.result
  }
  const initial = await measure()
  const first = await read()
  const expanded = await measure()
  assert.deepEqual(first.items, expected.slice(-50))
  assert.equal(first.items.at(-1)?.text, "Native fixture 0")
  assert.equal(newestTimestampPage, 24, "Latest timestamp lives on the oldest nonempty Core page")
  assert(first.cursor)
  const older = await read(first.cursor)
  const paged = await measure()
  assert.deepEqual(older.items, expected.slice(-100, -50))
  const delta = (a: Awaited<ReturnType<typeof measure>>, b: Awaited<ReturnType<typeof measure>>) =>
    Object.fromEntries(Object.keys(a).map(raw => {
      const key = raw as keyof typeof a
      return [key, b[key] - a[key]]
    }))
  console.log(JSON.stringify({version, baseline, expand: delta(initial, expanded), loadOlder: delta(expanded, paged)}))
  assert.deepEqual(delta(initial, expanded), {
    nativePages: 25, nativeRows: 2400, inboxRPC: 1, inboxRows: 200, inboxScans: 44, inboxScannedRows: 2200,
  })
  assert.deepEqual(delta(expanded, paged), baseline ? delta(initial, expanded) : {
    nativePages: 0, nativeRows: 0, inboxRPC: 0, inboxRows: 0, inboxScans: 0, inboxScannedRows: 0,
  })
  if (!baseline) {
    const requestID = "fixture-fresh"
    await client.rpc(InboxRpc).publish({sessionID, requestID, priority: "info", body: "Fresh Inbox fixture"}, options)
    assert.deepEqual(await read(first.cursor), older)
    const fresh = await read()
    assert.equal(fresh.items.at(-1)?.text, "Fresh Inbox fixture")
    let cursor = older.cursor
    let end = expected.length - 100
    while (cursor) {
      const page = await read(cursor)
      assert.deepEqual(page.items, expected.slice(Math.max(0, end - 50), end))
      end -= page.items.length
      cursor = page.cursor
    }
    assert.equal(end, 0)
    const restart = startBridge()
    children.add(restart)
    assert.deepEqual(await restart.ask(scope, first.cursor), {ok: false, code: "history_cursor_unavailable"})
  }
} finally {
  await Promise.all([...children].map(child => child.close()))
  proxy?.stop(true)
  try {
    if (startedService && await Bun.file(registration).exists()) await Service.stop({file: registration, pty: "clear"})
  } finally {
    process.env = previousEnv
    await rm(scratch, {recursive: true, force: true})
  }
}

type Page = {items: SessionHistoryItem[]; cursor: string | null}
type Reply = {ok: true; result: Page} | {ok: false; code: string}
function startBridge() {
  const child = spawn(process.execPath, ["run", join(repo, "integrations/rune/bridge.ts")], {
    cwd: directory, env: {...env, ASYNC_INBOX_SERVICE_FILE: proxyRegistration},
    stdio: ["pipe", "pipe", "inherit"],
  })
  const exited = once(child, "exit")
  const lines = createInterface({input: child.stdout})
  let sequence = 0
  return {
    async ask(sessionID: string, cursor?: string): Promise<Reply> {
      const id = String(++sequence)
      const pending = new Promise<Reply>((resolve, reject) => {
        const onLine = (line: string) => {
          const packet = JSON.parse(line)
          if (packet.id !== id) return
          cleanup()
          resolve(packet.ok ? {ok: true, result: packet.result} : {ok: false, code: packet.error.code})
        }
        const onClose = () => { cleanup(); reject(Error("Bridge closed before responding")) }
        const timeout = setTimeout(() => { cleanup(); reject(Error("Bridge response timed out")) }, 20_000)
        function cleanup() {
          clearTimeout(timeout)
          lines.off("line", onLine).off("close", onClose)
        }
        lines.on("line", onLine).once("close", onClose)
      })
      child.stdin.write(JSON.stringify({id, method: "session.history", params: {sessionID, cursor}}) + "\n")
      return pending
    },
    async close() {
      child.stdin.end()
      const timer = setTimeout(() => child.kill("SIGKILL"), 2000)
      try { await exited }
      finally { clearTimeout(timer); lines.close() }
    },
  }
}
