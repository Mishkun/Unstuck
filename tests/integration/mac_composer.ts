// macOS: see mac-composer.md. Run --service-only without starting a desktop app.
import assert from "node:assert/strict"
import { createHash, randomUUID } from "node:crypto"
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises"
import { tmpdir, userInfo } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import { Service } from "@opencode/client/service"
import { InboxRpc } from "../../src/plugin/rpc"
import { connect } from "../../src/inbox/client"
import type { ModelMessage } from "./mac_fixture_model"

const repo = resolve(import.meta.dir, "../..")
const size = [1080, 760] as const
const question = "Which build should we ship?"
const oldCopy = "Answer delivered · no result yet. This thread has not received an update from the session."
const legacyName = "Retired handoff notice (synthetic)"
const authoredUpdate = "Build comparison is ready."
const answerParts = ["Compare ", " with ", " before rollout."]
const anchor = "\uFFFC"
const plain = answerParts.join("")
const full = answerParts.join(anchor)
const filenames = ["build-184-before.png", "build-184-after.png"]

function usage(message?: string): never {
  if (message) console.error(message)
  console.error("bun tests/integration/mac_composer.ts --service-only | --app '/path/to/Async Inbox Native.app' --out /new/evidence-directory")
  process.exit(message ? 2 : 0)
}

const args = process.argv.slice(2)
if (args.includes("--help")) usage()
const serviceOnly = args.length === 0 || (args.length === 1 && args[0] === "--service-only")
if (!serviceOnly && (args.length !== 4 || args[0] !== "--app" || args[2] !== "--out")) usage("Pass an explicit installed bundle and a new output directory.")
assert.equal(process.platform, "darwin", "This driver requires macOS")
const appPath = serviceOnly ? undefined : await realpath(args[1]!)
const evidence = serviceOnly ? undefined : resolve(args[3]!)
const opencode = await realpath(Bun.which("opencode")!)
const pj = Bun.which("pj")
const bun = await realpath(process.execPath)
const started = performance.now()
const root = await mkdtemp(join(await realpath(tmpdir()), "inbox-composer-"))
const journal: { at: string; event: string }[] = []
const mark = (event: string) => {
  journal.push({ at: new Date().toISOString(), event })
  console.log(event)
}

async function command(argv: string[], timeout = 10000, env?: Record<string, string>) {
  const proc = Bun.spawn(argv, { cwd: root, env, stdout: "pipe", stderr: "pipe" })
  const timer = setTimeout(() => proc.kill("SIGKILL"), timeout)
  try {
    const [exit, stdout, stderr] = await Promise.all([
      proc.exited, new Response(proc.stdout).text(), new Response(proc.stderr).text(),
    ])
    if (exit !== 0) throw Error(`${basename(argv[0]!)} ${argv[1] ?? ""} failed (${exit}): ${stderr.trim().slice(0, 500)}`)
    return stdout.trim()
  } finally { clearTimeout(timer) }
}

async function until<T>(label: string, probe: () => T | undefined | Promise<T | undefined>, ms = 10000): Promise<T> {
  const end = Date.now() + ms
  while (Date.now() < end) {
    const value = await probe()
    if (value !== undefined) return value
    await Bun.sleep(125)
  }
  throw Error(`Timed out: ${label}`)
}

async function exited(proc: Bun.Subprocess, ms: number) {
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    return await Promise.race([
      proc.exited.then(() => true),
      new Promise<false>(resolve => { timer = setTimeout(() => resolve(false), ms) }),
    ])
  } finally { clearTimeout(timer) }
}

async function stopService(proc?: Bun.Subprocess) {
  if (!proc || proc.exitCode !== null || proc.signalCode !== null) return true
  proc.kill("SIGTERM")
  return await exited(proc, 5000)
}

// Keep the app and service execution isolated even if the invoking terminal has
// endpoints, provider keys, remote SSH sources or OpenCode config in its env.
function sandbox(port: number) {
  const actualHome = userInfo().homedir
  const paths = [
    ".config/opencode", ".local/state/opencode", ".local/share/opencode", ".cache/opencode",
    ".ssh", "Library/Caches/dev.opencode.async-inbox.native", "Library/Keychains",
    "Library/Preferences/dev.opencode.async-inbox.native.plist",
  ]
  const protectedPaths = paths.map(p => `(subpath ${JSON.stringify(join(actualHome, p))})`).join("")
  return ["/usr/bin/sandbox-exec", "-p", `(version 1)(allow default)(deny file-read* file-write* ${protectedPaths})` +
    `(deny network-outbound)(allow network-outbound (remote ip "localhost:${port}"))`]
}

type Rect = [number, number, number, number]
type Node = {
  AXIdentifier?: string; AXRole?: string; AXTitle?: string; AXDescription?: string; AXValue?: string
  AXEnabled?: boolean; rect?: Rect; selection?: [number, number]
}
type Window = { id: number; name: string; rect: Rect }
const strings = (node: Node) => [node.AXIdentifier, node.AXTitle, node.AXDescription, node.AXValue].filter(Boolean).join(" ")
const center = ([x, y, w, h]: Rect) => [x + w / 2, y + h / 2]
let retainedApp: number | undefined

async function desktop(
  theme: string, binary: string, bundleID: string, helper: string, env: Record<string, string>, port: number,
  images: string[], checkDraft: (text: string, indices: number[]) => Promise<void>,
  verifySent: () => Promise<void>, posts: { question: string; genuine: string; legacy: string },
) {
  const dir = join(evidence!, theme)
  await mkdir(dir, { mode: 0o700 })
  const resident = JSON.parse(await command([helper, "resident", bundleID, binary])) as number[]
  assert.deepEqual(resident, [], "Quit the resident native Inbox before the isolated acceptance run")
  // Direct exec preserves the installed signature and avoids the bundle's
  // Launch Services environment and normal checkout/project-root pins.
  const proc = Bun.spawn([helper, "isolated-exec", ...sandbox(port), binary, "--size", size.join("x"), "--theme", theme, "-InboxSidebarWidth", "0"], {
    cwd: env.INBOX_PROJECT_ROOT, env, stdout: "ignore", stderr: Bun.file(join(root, `${theme}-native.log`)),
  })
  const probe = (action: string, ...parameters: (string | number)[]) =>
    command([helper, action, String(proc.pid), ...parameters.map(String)], 15000)
  const tree = async (): Promise<Node[]> => JSON.parse(await probe("tree"))
  const windows = async (): Promise<Window[]> => JSON.parse(await probe("windows"))
  const nodes = async (re: RegExp) => (await tree()).filter(node => re.test(strings(node)))
  const visible = (re: RegExp, role?: string) => until(re.toString(), async () =>
    (await nodes(re)).find(node => node.rect?.[2] && node.rect[3] && (!role || node.AXRole === role)))
  const click = async (re: RegExp) => await probe("click", ...center((await visible(re)).rect!))
  const move = async (re: RegExp) => await probe("move", ...center((await visible(re)).rect!))
  let main: Window | undefined
  let step = 0
  const shotPath = (title: string) => join(dir, `${String(++step).padStart(2, "0")}-${title}.png`)
  async function checkPNG(path: string, mainWindow: boolean) {
    const bytes = await readFile(path)
    assert.equal(bytes.subarray(0, 8).toString("hex"), "89504e470d0a1a0a")
    if (mainWindow) assert.deepEqual([bytes.readUInt32BE(16), bytes.readUInt32BE(20)], size.map(x => x * 2),
      "Main window capture must be 1080×760 pt @2x")
  }
  async function capture(title: string, window = main!) {
    const path = shotPath(title)
    await command(["/usr/sbin/screencapture", "-x", "-o", "-a", `-l${window.id}`, path])
    await checkPNG(path, window.id === main!.id)
    mark(`${theme}: ${basename(path)}`)
  }
  const editor = /Private reply draft/
  async function textRect(index: number, length: number): Promise<Rect> {
    const node = await visible(editor)
    assert(node.AXIdentifier, "Private reply draft needs its native AX identifier")
    return JSON.parse(await probe("range", node.AXIdentifier, index, length))
  }
  // Verify a real click near the leading edge of the next character maps to
  // the expected offset; leaving the caret there would mask drop bugs.
  // Move it away before dragging so a drop at the old caret fails.
  async function dropPoint(index: number) {
    const [x, y, w, h] = await textRect(index, 1)
    const point = [x + w / 4, y + h / 2]
    await probe("click", ...point)
    await until(`AX caret at native point for offset ${index}`, async () => {
      const field = await visible(editor)
      return field.selection?.[0] === index && field.selection[1] === 0 ? true : undefined
    }, 3500)
    await probe("click", ...center(await textRect(index + 3, 1)))
    await until("caret moved away from the upcoming drop", async () =>
      ((await visible(editor)).selection?.[0] ?? 0) > index ? true : undefined)
    return point
  }
  async function drop(index: number, image: number) {
    const point = await dropPoint(index)
    const path = shotPath(`drag-${image + 1}`)
    await probe("drag", ...point, main!.id, images[image]!, path)
    await checkPNG(path, true)
    mark(`${theme}: ${basename(path)}`)
  }
  const removeBefore = /Remove.*build-184-before\.png|build-184-before\.png.*Remove/
  async function checkNoLegacy() {
    const snapshot = await tree()
    assert(!snapshot.some(node => node.AXIdentifier?.includes(posts.legacy) ||
      strings(node).includes(legacyName)), "Retired FYI leaked into the native window")
  }
  try {
    main = await until("isolated native window", async () => {
      if (proc.exitCode !== null) throw Error(`Isolated native app exited (${proc.exitCode})`)
      return (await windows()).find(w => w.rect[2] === size[0] && w.rect[3] === size[1])
    }, 20000)
    await probe("activate")
    const rowNode = await visible(new RegExp(`row-.*${posts.question}`), "AXButton")
    const genuineRow = new RegExp(`row-.*${posts.genuine}`)
    assert(strings(await visible(genuineRow, "AXButton")).includes(authoredUpdate))
    await checkNoLegacy()
    await capture("queue")
    await probe("press", rowNode.AXIdentifier!)
    const field = await until("private reply editor is enabled", async () =>
      (await nodes(editor)).find(node => node.AXEnabled === true && node.AXIdentifier && node.rect?.[3]))
    await visible(new RegExp(`history-post-.*${posts.genuine}`))
    await checkNoLegacy()
    await capture("empty-composer")
    await probe("click", ...center((await visible(editor)).rect!))
    await until("private reply editor owns keyboard focus", async () =>
      JSON.parse(await probe("focused-element")).id === field.AXIdentifier ? true : undefined)
    await probe("text", plain)
    await checkDraft(plain, [])
    await capture("typed-before-drop")
    await drop(answerParts[0]!.length, 0)
    await checkDraft(answerParts[0] + anchor + answerParts.slice(1).join(""), [0])
    const firstTokenStart = answerParts[0]!.length
    const firstTokenLength = filenames[0]!.length
    await drop(firstTokenStart + firstTokenLength + answerParts[1]!.length, 1)
    await checkDraft(full, [0, 1])
    await probe("move", main.rect[0] + 30, main.rect[1] + main.rect[3] - 38)
    await capture("tokens-rest")
    const token = center(await textRect(firstTokenStart, firstTokenLength))
    await probe("move", ...token)
    await Bun.sleep(250)
    await capture("token-hover")
    const previousWindows = new Set((await windows()).map(w => w.id))
    await probe("click", ...token)
    const preview = await until("native Quick Look window", async () =>
      (await windows()).find(w => !previousWindows.has(w.id)))
    await until("Quick Look owns keyboard focus", async () =>
      JSON.parse(await probe("focused-window")).title === "Quick Look" ? true : undefined)
    await capture("quick-look", preview)
    await probe("key", "escape")
    await until("Quick Look dismissed", async () => (await windows()).every(w => w.id !== preview.id) ? true : undefined)
    await checkDraft(full, [0, 1])
    await capture("after-escape")
    await move(removeBefore)
    await capture("remove-hover")
    await click(removeBefore)
    await checkDraft(answerParts[0] + answerParts[1] + anchor + answerParts[2], [1])
    await capture("removed")
    await probe("key", "undo")
    await checkDraft(full, [0, 1])
    await capture("undo")
    const send = await visible(/card-primary/, "AXButton")
    assert([send.AXTitle, send.AXDescription].includes("Send") && send.AXEnabled === true,
      "The filled reply must expose an enabled Send button")
    await probe("key", "send")
    await verifySent()
    await until("answered question leaves the native queue", async () =>
      (await nodes(new RegExp(`^row-.*${posts.question}`))).length === 0 ? true : undefined)
    await checkNoLegacy()
    await capture("after-send-queue")
    await probe("press", (await visible(genuineRow, "AXButton")).AXIdentifier!)
    await visible(new RegExp(`history-post-.*${posts.question}`))
    await visible(/Build comparison is ready\./, "AXStaticText")
    await visible(/reply-delivered-|^Delivered · /)
    await checkNoLegacy()
    await capture("reopened-history-receipt")
    mark(`${theme}: native drop at both caret offsets, Quick Look open/Escape, x remove/Undo and Cmd+Enter verified`)
  } catch (error) {
    if (main) {
      await capture("failure").catch(() => undefined)
      await writeFile(join(dir, "failure-ax.json"), JSON.stringify(await tree().catch(() => []), null, 2))
    }
    throw error
  } finally {
    if (proc.exitCode === null && proc.signalCode === null) {
      try {
        await probe("quit", bundleID, binary)
        if (!await exited(proc, 6000)) throw Error("Normal Quit did not complete (check for an unsaved-changes prompt)")
      } catch (error) {
        if (proc.exitCode === null && proc.signalCode === null) {
          retainedApp = proc.pid
          proc.unref()
          throw Error(`Paused at normal Quit for fixture PID ${proc.pid}: ${String(error)}`)
        }
      }
    }
  }
}

const registry = join(root, "state/opencode/service.json")
const received = join(root, "recipient.jsonl")
let service: Bun.Subprocess | undefined
let model: Bun.Subprocess | undefined
let readyEvidence = false
let scenarioPassed = false
try {
  const helper = join(root, "native-input")
  await command(["/usr/bin/swiftc", "-swift-version", "5", join(import.meta.dir, "mac_input.swift"), "-o", helper], 30000)
  if (!serviceOnly) await command([helper, "vm-desktop"])
  const images = filenames.map(name => join(root, name))
  for (const [index, path] of images.entries()) await command([helper, "fixture", path, index === 0 ? "before" : "after"])
  const bytes = await Promise.all(images.map(path => readFile(path)))
  assert.notDeepEqual(bytes[0], bytes[1])
  const env = {
    HOME: join(root, "home"), TMPDIR: join(root, "tmp"), LANG: "en_US.UTF-8",
    PATH: [join(root, "bin"), dirname(bun), ...(pj ? [dirname(pj)] : []), "/usr/bin", "/bin", "/usr/sbin", "/sbin"].join(":"),
    XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"),
    XDG_STATE_HOME: join(root, "state"), XDG_DATA_HOME: join(root, "data"), XDG_RUNTIME_DIR: join(root, "runtime"),
    OPENCODE_DISABLE_UPDATE: "1", INBOX_PROJECT_ROOT: join(root, "vault"),
    ASYNC_INBOX_BUN: bun, ASYNC_INBOX_CHECKOUT: repo,
  }
  for (const dir of [env.HOME, env.TMPDIR, env.XDG_RUNTIME_DIR, join(root, "bin"),
    join(env.XDG_CACHE_HOME, "opencode"), join(env.XDG_CONFIG_HOME, "opencode"),
    join(env.INBOX_PROJECT_ROOT, "projects"), join(env.INBOX_PROJECT_ROOT, ".archived")]) {
    await mkdir(dir, { recursive: true, mode: 0o700 })
  }
  // Refuse the desktop SDK's auto-start fallback if discovery ever fails.
  await writeFile(join(root, "bin/opencode"), "#!/bin/sh\nexit 91\n", { mode: 0o700 })
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  await command(["/usr/bin/git", "init", "-q", env.INBOX_PROJECT_ROOT], 10000, env)
  model = Bun.spawn([helper, "isolated-exec", bun, join(import.meta.dir, "mac_fixture_model.ts")], {
    cwd: root, env, stdout: "ignore", stderr: Bun.file(join(root, "model.log")),
  })
  const modelPort = await until("private loopback recipient port", async () => {
    if (model!.exitCode !== null) throw Error(`Private recipient exited (${model!.exitCode})`)
    const file = Bun.file(join(root, "model-port"))
    if (!await file.exists()) return undefined
    const port = Number(await file.text())
    return Number.isInteger(port) && port > 0 && port <= 65535 ? port : undefined
  })
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    plugins: [{ package: repo, options: { projectRoot: env.INBOX_PROJECT_ROOT, idleHandoff: false } }],
    share: "disabled", autoupdate: false, model: "local/fake-model", small_model: "local/fake-model",
    enabled_providers: ["local"], provider: { local: { npm: "@ai-sdk/openai-compatible", name: "Synthetic fixture",
      options: { baseURL: `http://127.0.0.1:${modelPort}/v1`, apiKey: "dummy" },
      models: { "fake-model": { name: "Fake vision model", attachment: true, modalities: { input: ["text", "image"], output: ["text"] } } },
    } },
  }))
  let native: { binary: string; bundleID: string } | undefined
  if (appPath) {
    assert(appPath.endsWith(".app"), "Pass the installed .app, not a development executable")
    const permissions = JSON.parse(await command([helper, "permissions"]))
    assert(permissions.accessibility && permissions.post && permissions.screenCapture && permissions.scale === 2,
      `Need Accessibility, event posting, Screen Recording and a Retina main display: ${JSON.stringify(permissions)}`)
    await mkdir(evidence!, { mode: 0o700 })
    readyEvidence = true
    const info = join(appPath, "Contents/Info.plist")
    const plist = (key: string) => command(["/usr/libexec/PlistBuddy", "-c", `Print :${key}`, info])
    const executable = await plist("CFBundleExecutable")
    assert.equal(executable, "opencode-inbox")
    const bundleID = await plist("CFBundleIdentifier")
    assert.equal(bundleID, "dev.opencode.async-inbox.native")
    const binary = join(appPath, "Contents/MacOS", executable)
    await command(["/usr/bin/codesign", "--verify", "--deep", "--strict", appPath])
    await writeFile(join(evidence!, "installed-binary.sha256"), createHash("sha256").update(await readFile(binary)).digest("hex") + "\n")
    native = { binary, bundleID }
  }

  service = Bun.spawn([helper, "isolated-exec", ...sandbox(modelPort), opencode, "serve", "--service", "--hostname", "127.0.0.1", "--port", "0"], {
    cwd: env.INBOX_PROJECT_ROOT, env, stdout: Bun.file(join(root, "service.log")), stderr: "ignore",
  })
  const registration = await until("private service registry", async () => {
    if (service?.exitCode !== null) throw Error(`Private service exited (${service?.exitCode})`)
    const file = Bun.file(registry)
    if (!await file.exists()) return undefined
    return await file.json() as { pid: number; url: string }
  })
  assert.equal(registration.pid, service.pid)
  const url = new URL(registration.url)
  assert.equal(url.hostname, "127.0.0.1")
  assert(url.port)
  const endpoint = await until("private service authentication", () => Service.discover({ file: registry }))
  assert.equal(endpoint.url, registration.url)
  const conn = await connect(env.INBOX_PROJECT_ROOT, endpoint)
  assert.deepEqual(await conn.list({ disposition: "all" }), [])
  const rpc = conn.client.rpc(InboxRpc)
  const options = { location: { directory: env.INBOX_PROJECT_ROOT } }
  assert.equal((await rpc.imageCapabilities({}, options)).version, 2)

  for (const theme of native ? ["light", "dark"] : ["service-only"]) {
    await writeFile(received, "", { mode: 0o600 })
    const owner = await conn.client.session.create({ location: options.location, title: "Build 184 review",
      model: { id: "fake-model", providerID: "local" } })
    const publish = (input: Parameters<typeof rpc.publish>[0]) => rpc.publish(input, options)
    const message = await publish({ sessionID: owner.id, requestID: "build-review", body: question, priority: "async",
      card: { kind: "question", brief: "Two builds have passed smoke tests. Compare their preview latency before rollout." } })
    const legacy = await publish({ sessionID: owner.id, requestID: `idle-handoff:msg_${randomUUID().replaceAll("-", "")}:${message.threadID}`,
      body: oldCopy, threadID: message.threadID, priority: "info" })
    await rpc.update({ sessionID: owner.id, messageID: legacy.messageID, body: legacyName }, options)
    let genuine = await publish({ sessionID: owner.id, requestID: "genuine-update", body: oldCopy,
      threadID: message.threadID, priority: "info" })
    const verifyLegacy = async () => {
      const list = await conn.list({ disposition: "all" })
      const history = await conn.history(message.threadID)
      for (const view of [list, history]) {
        assert(!view.some(row => row.messageID === legacy.messageID), "Retired notice leaked through its original identity")
        assert(view.some(row => row.messageID === genuine.messageID && row.body === genuine.body),
          "Genuine FYI with identical original copy was lost")
      }
    }
    await verifyLegacy()
    const genuineID = genuine.messageID
    genuine = await rpc.update({ sessionID: owner.id, messageID: genuineID,
      expectedRevision: genuine.revision, body: authoredUpdate }, options)
    assert.equal(genuine.messageID, genuineID)
    await verifyLegacy()
    const checkDraft = async (text: string, indices: number[]) => {
      await until("private draft matches text, anchor positions and bytes", async () => {
        const draft = await conn.getDraft(message.messageID)
        const attachments = draft?.images ?? []
        if (draft?.text !== text || attachments.length !== indices.length) return undefined
        assert.equal(new Set(attachments.map(i => i.id)).size, indices.length)
        for (const [at, index] of indices.entries()) {
          assert(attachments[at]?.id, "Inline attachments need stable identities")
          assert.equal(attachments[at]?.name, filenames[index])
          assert.deepEqual(Buffer.from(attachments[at]!.data, "base64"), bytes[index])
        }
        return true
      })
      assert.equal((await conn.client.session.context({ sessionID: owner.id })).length, 0, "Draft reached recipient before Send")
    }
    const verifySent = async () => {
      const reply = await until("one admitted reply receipt in Inbox history", async () => {
        const history = await conn.history(message.threadID)
        const replies = history.flatMap(row => row.activity?.type === "reply" ? [row.activity.reply] : [])
        assert(replies.length <= 1, "Duplicate reply")
        return replies[0]?.status === "admitted" ? replies[0] : undefined
      })
      assert.equal(reply.text, full)
      assert.deepEqual(reply.images?.map(image => image.name), filenames)
      assert.equal(await conn.getDraft(message.messageID), null)
      await conn.client.experimental.session.wait({ sessionID: owner.id }, { signal: AbortSignal.timeout(15000) })
      const delivered = (await conn.client.session.context({ sessionID: owner.id })).filter(m => m.type === "user")
      assert.equal(delivered.length, 1)
      assert.equal(delivered[0]!.id, reply.id)
      const expectedText = `${answerParts[0]}[attachment 1: ${filenames[0]}]${answerParts[1]}[attachment 2: ${filenames[1]}]${answerParts[2]}`
      assert(delivered[0]!.text.endsWith(expectedText), "Recipient transcript lost inline attachment marker order")
      const observed = (await readFile(received, "utf8")).trim().split("\n").filter(Boolean)
        .flatMap(line => JSON.parse(line) as ModelMessage[])
      const modelContent = observed.find(m => m.role === "user" && Array.isArray(m.content) &&
        m.content.some(part => part.type === "text" && part.text?.endsWith(expectedText)))?.content
      assert(Array.isArray(modelContent), "No matching multimodal message reached the loopback recipient model")
      const encoded = modelContent.flatMap(part => part.type === "image_url" && part.image_url ? [part.image_url.url] : [])
      assert.deepEqual(encoded, bytes.map(image => `data:image/png;base64,${image.toString("base64")}`))
      await verifyLegacy()
      mark(`${theme}: one recipient message, ordered markers and exact image bytes verified; receipt admitted and old FYI identity suppressed`)
    }
    if (native) {
      await desktop(theme, native.binary, native.bundleID, helper, env, Number(url.port), images, checkDraft, verifySent,
        { question: message.messageID, genuine: genuine.messageID, legacy: legacy.messageID })
    } else {
      const attachments = bytes.map((image, index) => ({
        id: `fixture-${index}`, name: filenames[index]!, data: image.toString("base64"), mime: "image/png" as const,
      }))
      const draft = { kind: "answer" as const, text: full, requestID: "service-only", images: attachments }
      await conn.saveDraft(message.messageID, draft)
      await checkDraft(full, [0, 1])
      await conn.reply(message.messageID, draft)
      await verifySent()
    }
    if (native) await conn.setTriage([message, genuine].map(post => ({
      source: "message", id: post.messageID, revision: post.revision,
    })), null)
  }
  scenarioPassed = true
} catch (error) {
  mark(`FAIL: ${error instanceof Error ? error.message : String(error)}`)
  throw error
} finally {
  const clean = retainedApp === undefined && await stopService(service) && await stopService(model)
  if (clean) {
    await rm(root, { recursive: true, force: true })
    if (scenarioPassed) mark(`PASS ${serviceOnly ? "fixture service only" : "installed-binary desktop workflow, both themes"} (${((performance.now() - started) / 1000).toFixed(1)} s)`)
  } else {
    service?.unref()
    model?.unref()
    mark(`Retained private fixture: ${root}; app PID ${retainedApp ?? "closed"}, service PID ${service?.pid}, recipient PID ${model?.pid}`)
    process.exitCode = 1
  }
  if (readyEvidence) await writeFile(join(evidence!, "steps.json"), JSON.stringify(journal, null, 2))
}
