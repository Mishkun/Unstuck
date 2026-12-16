import { sessionSource, sessionSendInput, SessionTargetError } from "./sessions"
import { createInterface } from "node:readline"
import { execFile, spawn } from "node:child_process"
import { constants } from "node:fs"
import { promisify } from "node:util"
import { Effect } from "effect"
import { basename, extname, isAbsolute, join } from "node:path"
import { stat, mkdtemp, open, realpath, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { renderMermaidASCII } from "beautiful-mermaid"
import { z } from "zod"
import { configuredInbox } from "../../src/federation/configured"
import { identity, parseIdentity, type SourceSnapshot } from "../../src/federation/aggregate"
import { nativeForms, scanQuestions, settleQuestion, type NativeForms, type Question } from "../../src/forms/native"
import { isPermissionID, nativePermissions, PERMISSION_PREFIX, permissionQuestion, scanPermissions, settlePermission, type NativePermissions, type Permission } from "../../src/permissions/native"
import { makeProjectSource, ProjectInputError, ProjectSessionUnconfirmed, projectCreateInput, projectSessionCreateInput, type ProjectDetail, type ProjectSource, type ProjectSummary } from "../../src/projects/source"
import { contextChangeInput, projectWorkContext, workChangeInput, type ParkedWork } from "../../src/projects/work"
import { annotationMarkdown } from "../../src/review/compose"
import { evidenceUnavailable, portableEvidence } from "../../src/media/source"
import { FileLinkError, openMessageFile } from "../../src/media/file-links"
import type { Attribution, Row, Evidence } from "../../src/inbox/model"
import type { ReadItem } from "../../src/unread/service"
import { ImageRepliesUnavailable, imageBytes, imageSchema, imagesSchema, MAX_IMAGE_BYTES, validateImages, type ReplyImage } from "../../src/replies/images"
import { checklistSend, isChecklistChanged } from "../../src/checklist/schema"
import { bundleSend, isQuestionBundleRejected } from "../../src/forms/bundle"
import { sessionHistoryInput, collectSessionHistory, SessionHistoryReader, SessionHistoryCursorError, SessionHistoryTooLarge } from "../../src/inbox/session-history"

/**
 * Rune native app protocol v1. One request/response per UTF-8 JSON line.
 * {id,method,params?} -> {id,ok:true,result} | {id,ok:false,error}.
 * snapshot.progressive also emits {id,ok:true,partial:true,result} with
 * either messages/triage or preliminary forms for a source.
 * projects.detail uses the same partial envelope for locally verified rows.
 * With snapshot.progressive({watchChanges:true}), {event:"changed"} invalidates the view.
 * No retries or replay. IDs must be unique for the process
 * lifetime. After transport loss, inspect current state before a new user action.
 * All entity IDs are opaque federated identities, never raw OpenCode IDs.
 * snapshot does NOT mark anything read. triage.until is Unix milliseconds,
 * null archives, "restore" restores. The project workspace is local; linked
 * sessions may be on another configured host.
 */
const text = z.string().min(1)
const message = z.strictObject({ messageID: text })
// Current service RPC cannot atomically fence revisions. This is a preflight
// stale-view check only; callers must not present it as a compare-and-swap.
const revisionMessage = message.extend({ expectedRevision: z.number().int().positive().optional() })
const draft = z.strictObject({
  kind: z.enum(["answer", "followup"]), text: z.string(), requestID: text,
  choice: z.string().nullable().optional(),
  images: imagesSchema.optional(),
})
const item = z.strictObject({
  source: z.enum(["message", "native"]), id: text, revision: z.number().int().positive(),
}).refine(value => value.source !== "native" || value.revision === 1)
const items = z.array(item).max(500)
const form = z.strictObject({ id: text, sessionID: text })
const schemas = {
  snapshot: z.strictObject({}),
  "snapshot.progressive": z.strictObject({watchChanges: z.boolean().optional()}),
  history: z.strictObject({ threadID: text }),
  markRead: z.strictObject({ items }),
  acknowledge: revisionMessage,
  "draft.get": message,
  "draft.save": message.extend({ draft }),
  "draft.discard": message,
  "images.import": message.extend({ paths: z.array(text).min(1).max(4), images: imagesSchema.optional() }),
  "images.open": z.strictObject({ image: imageSchema }),
  reply: revisionMessage.extend({ draft }),
  "checklist.get": message,
  "checklist.set": revisionMessage.extend({
    stepID: text,
    patch: z.strictObject({ state: z.enum(["open", "done", "unable"]).optional(), note: z.string().max(2000).optional() })
      .refine(value => value.state !== undefined || value.note !== undefined),
  }),
  "checklist.send": checklistSend,
  "questions.get": message,
  "questions.send": bundleSend.extend(message.shape),
  triage: z.strictObject({ items, until: z.union([z.number().int().nonnegative(), z.null(), z.literal("restore")]) }),
  "form.get": form,
  "form.reply": form.extend({ answer: z.record(z.string(), z.union([z.string(), z.array(z.string())])) }),
  "projects.list": z.strictObject({}),
  "projects.preview": z.strictObject({}),
  "projects.detail": z.strictObject({ path: text }),
  "projects.followup": z.strictObject({path:text,sessionID:text,text:z.string(),requestID:text,images:imagesSchema.optional(),intent:z.literal("captain").optional()}).refine(v=>v.text.trim().length>0 || !!v.images?.length),
  "projects.create": projectCreateInput,
  "projects.session.create": projectSessionCreateInput,
  "projects.work.change": workChangeInput,
  "projects.context.change": contextChangeInput,
  "projects.images.import": z.strictObject({paths:z.array(text).min(1).max(4),images:imagesSchema.optional()}),
  "sessions.list": z.strictObject({}),
  "sessions.send": sessionSendInput,
  "session.open": z.strictObject({ sessionID: text }),
  "session.status": z.strictObject({ sessionID: text }),
  "session.history": sessionHistoryInput,
  "review.open": message,
  "evidence.open": revisionMessage.extend({ index: z.number().int().nonnegative(), reveal: z.boolean().optional() }),
  "file.open": message.extend({ href: text.max(8192) }),
  "annotate.start": revisionMessage,
  "annotate.status": z.strictObject({ annotationID: text }),
  "annotate.cancel": z.strictObject({ annotationID: text }),
}
export type Method = keyof typeof schemas
export type Request = { [K in Method]: { id: string; method: K; params?: z.infer<(typeof schemas)[K]> } }[Method]
export type Response =
  | { id: string | null; ok: true; partial?: true; result: unknown }
  | { id: string | null; ok: false; error: { code: string; message: string; outcome: "not_started" | "unknown"; retryable: false } }
type Inbox = Awaited<ReturnType<typeof configuredInbox>>
export interface Dependencies {
  inbox: Inbox
  projects?: ProjectSource
  forms?: (sourceID: string) => Promise<NativeForms>
  /** Omitted with an injected forms fake: that test double has no permissions. */
  permissions?: (sourceID: string) => Promise<NativePermissions>
  openSession?: (rawSessionID: string) => Promise<unknown>
  workspace?: string
  reveal?: (path: string) => Promise<unknown>
  openURL?: (url: string) => Promise<unknown>
  annotate?: (row: Row, signal: AbortSignal, opened: () => void) => Promise<string | undefined>
}
const reads = new Set<Method>(["snapshot", "snapshot.progressive", "history", "sessions.list", "session.status", "session.history", "draft.get", "checklist.get", "questions.get", "form.get", "projects.list", "projects.preview", "projects.detail", "annotate.status"])
const failure = (id: string | null, code: string, message: string, outcome: "not_started" | "unknown"): Response =>
  ({ id, ok: false, error: { code, message, outcome, retryable: false } })
class InputError extends Error {}
const openURL = async (url: string) => { await promisify(execFile)("/usr/bin/open", [url], { timeout: 10000 }) }

/** Snapshot selected files, not paths: drafts survive moves and cross hosts. */
export async function importReplyImages(paths: string[], previous: ReplyImage[] = []) {
  const images = [...previous]
  if (paths.length + images.length > 4) throw new InputError("Attach at most 4 images")
  for (const path of paths) {
    const mime = ({ ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".webp": "image/webp" } as const)[extname(path).toLowerCase() as ".png"]
    if (!isAbsolute(path) || !mime) throw new InputError("Choose PNG, JPEG or WebP images")
    let handle
    try {
      handle = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
      const info = await handle.stat()
      if (!info.isFile() || info.size === 0 || info.size > MAX_IMAGE_BYTES)
        throw new InputError("Attached images must total at most 2 MiB")
      const bytes = Buffer.alloc(info.size)
      if ((await handle.read(bytes, 0, info.size, 0)).bytesRead !== info.size)
        throw new InputError("Image changed while attaching; choose it again")
      images.push({ name: basename(path), mime, data: bytes.toString("base64") })
      validateImages(images)
    } catch (error) {
      if (error instanceof InputError) throw error
      throw new InputError("Could not attach image. Use PNG, JPEG or WebP, at most 4 images and 2 MiB total")
    } finally { await handle?.close() }
  }
  return images
}

/** Reuses the existing private Markdown exporter, never the global review store.
 * The child's temporary HOME prevents hooks/config from attaching to OpenCode.
 */
export async function annotateNative(row: Row, signal: AbortSignal, opened: () => void,
  options: { cli?: string; openURL?: (url: string) => Promise<unknown> } = {}) {
  const cli = options.cli ?? Bun.which("plannotator") ?? Bun.which(`${process.env.HOME}/.local/bin/plannotator`)
  if (!cli) throw new InputError("Install Plannotator to annotate this brief")
  if (!row.card || !["question", "decision"].includes(row.card.kind)) throw new InputError("This card has no answer brief")
  const directory = await mkdtemp(join(tmpdir(), "rune-inbox-annotation-"))
  let child: ReturnType<typeof spawn> | undefined
  let done: Promise<number | null> | undefined
  let closed = false
  let lines: ReturnType<typeof createInterface> | undefined
  let timer: ReturnType<typeof setTimeout> | undefined
  let abortKill: ReturnType<typeof setTimeout> | undefined
  const abort = () => {
    child?.kill("SIGTERM")
    abortKill ??= setTimeout(() => { if (!closed) child?.kill("SIGKILL") }, 1500)
  }
  try {
    const file = join(directory, "brief.md")
    await writeFile(file, await annotationMarkdown(row.body, row.card, directory), { mode: 0o600 })
    if (signal.aborted) return
    child = spawn(cli, ["annotate", file, "--json", "--title", "Annotate inbox brief"], {
      cwd: directory, stdio: ["ignore", "pipe", "pipe"],
      env: { HOME: directory, TMPDIR: directory, PATH: process.env.PATH, PLANNOTATOR_BROWSER: "none" },
    })
    let output = "", childError = false
    done = new Promise(resolve => {
      child!.once("error", () => { childError = true })
      child!.once("close", code => { closed = true; resolve(code) })
    })
    child.stdout!.setEncoding("utf8").on("data", text => {
      output += text
      if (output.length > 1024 * 1024) { childError = true; abort() }
    })
    lines = createInterface({ input: child.stderr! })
    const ready = new Promise<string>((resolve, reject) => {
      lines!.on("line", line => {
        const url = line.trim().match(/^Plannotator session ready: (http:\/\/(?:localhost|127\.0\.0\.1):\d+)\/?$/)?.[1]
        if (url) resolve(url)
      })
      timer = setTimeout(() => reject(Error("Annotation startup timed out")), 12000)
    })
    signal.addEventListener("abort", abort, { once: true })
    if (signal.aborted) abort()
    const url = await Promise.race([ready, done.then(() => undefined)])
    if (timer) clearTimeout(timer)
    if (signal.aborted) return
    if (!url) throw Error("Annotation startup failed")
    await (options.openURL ?? openURL)(url)
    opened()
    const code = await done
    if (signal.aborted) return
    if (code !== 0 || childError) throw Error("Annotation failed")
    const result = JSON.parse(output)
    return result.decision === "annotated" && typeof result.feedback === "string" && result.feedback.trim()
      ? result.feedback.trim() : undefined
  } finally {
    if (timer) clearTimeout(timer)
    signal.removeEventListener("abort", abort)
    lines?.close()
    if (child && !closed) {
      child.kill("SIGTERM")
      const kill = setTimeout(() => { if (!closed) child!.kill("SIGKILL") }, 1500)
      await done
      clearTimeout(kill)
    }
    if (abortKill) clearTimeout(abortKill)
    await rm(directory, { recursive: true, force: true })
  }
}

/** Local evidence is copied through a non-following FD and a strict media
 * allowlist. Remote source rewriting must happen before reaching this function.
 */
export async function prepareEvidence(item: Evidence, directory: string, workspace = process.env.INBOX_PROJECT_ROOT) {
  if (evidenceUnavailable(item.source)) throw new InputError("Evidence belongs to another host; open that host's inbox")
  if (item.kind === "mermaid") {
    if (item.source.length > 5000 || item.source.split(/[\n;]/).length > 64)
      throw new InputError("Diagram is too large for preview")
    let drawing: string
    try { drawing = renderMermaidASCII(item.source, { colorMode: "none" }) }
    catch { drawing = item.source }
    if (drawing.length > 24000) drawing = item.source
    const file = join(directory, "diagram.txt")
    await writeFile(file, drawing, { mode: 0o600 })
    return file
  }
  if (/^https?:/i.test(item.source)) {
    // Both local and remote URL evidence use public portable URLs. No raw file:
    // or other app-launch URL scheme is accepted.
    if (!portableEvidence(item.source)) throw new InputError("Evidence URL is not portable")
    return item.source
  }
  const ext = extname(item.source).toLowerCase()
  const allowed = item.kind === "image" ? [".png", ".jpg", ".jpeg", ".webp"] : [".mp4", ".mov", ".webm"]
  // A workspace may itself be hidden. Only exempt its exact physical prefix;
  // reject hidden descendants, traversal and symlinks inside the workspace.
  const inside = workspace && isAbsolute(workspace) && item.source.startsWith(workspace + "/")
  const relative = inside ? item.source.slice(workspace!.length + 1) : item.source.slice(1)
  if (!isAbsolute(item.source) || !allowed.includes(ext) ||
      relative.split("/").some(part => !part || part.startsWith(".")) ||
      (inside && await realpath(item.source) !== item.source))
    throw new InputError("Unsupported evidence path or media format")
  const handle = await open(item.source, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
  try {
    const info = await handle.stat()
    if (!info.isFile() || info.size < 12 || info.size > (item.kind === "image" ? 12 : 128) * 1024 * 1024)
      throw new InputError("Evidence file is unavailable or too large")
    const bytes = Buffer.alloc(info.size)
    if ((await handle.read(bytes, 0, info.size, 0)).bytesRead !== info.size) throw new InputError("Evidence file changed")
    const valid = ext === ".png" ? bytes.subarray(0, 8).equals(Buffer.from("89504e470d0a1a0a", "hex")) :
      [".jpg", ".jpeg"].includes(ext) ? bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255 :
      ext === ".webp" ? bytes.toString("ascii", 0, 4) === "RIFF" && bytes.toString("ascii", 8, 12) === "WEBP" :
      ext === ".webm" ? bytes.subarray(0, 4).equals(Buffer.from("1a45dfa3", "hex")) : bytes.toString("ascii", 4, 8) === "ftyp"
    if (!valid) throw new InputError("Evidence does not match its media format")
    const file = join(directory, `evidence${ext}`)
    await writeFile(file, bytes, { mode: 0o600 })
    return file
  } finally { await handle.close() }
}

type SessionOpenIO = {
  which(name: string): string | null
  directory(path: string): Promise<boolean>
  command(path: string, args: string[]): Promise<string>
}
const sessionOpenIO: SessionOpenIO = {
  which: name => Bun.which(name),
  directory: async path => (await stat(path)).isDirectory(),
  command: async (path, args) => {
    // A Finder app must never inherit an unrelated Rex host/session selection.
    const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
      !key.startsWith("REX_") && key !== "OPENCODE_SERVER"))
    return (await promisify(execFile)(path, args, { env, timeout: 12000, maxBuffer: 2 * 1024 * 1024 })).stdout
  },
}

// Rex selects its tab over IPC. Bring that specific macOS client forward only
// if the person stayed in the inbox while the new workspace was starting.
const activateRexFromInbox = `
ObjC.import("AppKit")
function run(argv) {
  const front = $.NSWorkspace.sharedWorkspace.frontmostApplication
  if (ObjC.unwrap(front.bundleIdentifier) !== argv[1]) return
  const target = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(argv[0]))
  if (!target || ObjC.unwrap(target.bundleIdentifier) !== "com.superlogical.rex")
    throw Error("Rex client is no longer available")
  if (!target.activateWithOptions(0)) throw Error("Rex client could not be activated")
}`

/** Explicit local SID, separate workspace, exactly one local macOS app.
 * Preflight reads fail without a mutation. After `new`, errors stay ambiguous.
 */
export async function openNativeSession(
  sessionID: string,
  readSession: (id: string) => Promise<{ id: string; location: { directory: string } }>,
  io: SessionOpenIO = sessionOpenIO,
) {
  let rex: string, opencode: string, directory: string, client: string, clientPID: number
  try {
    if (!/^ses_[A-Za-z0-9]+$/.test(sessionID)) throw new InputError("Invalid local session")
    const record = await readSession(sessionID)
    if (record.id !== sessionID) throw new InputError("Local session unavailable")
    directory = record.location.directory
    if (!isAbsolute(directory) || !(await io.directory(directory))) throw new InputError("Session directory unavailable")
    const r = io.which("rex"), o = io.which("opencode")
    if (!r || !o) throw new InputError("Install Rex and OpenCode to open this session")
    rex = r; opencode = o
    const clients = JSON.parse(await io.command(rex, ["--autostart=false", "client", "ls", "--json"])).clients
    const local = clients.filter((value: any) => value.info?.kind === "app" &&
      value.info?.platform === "macos" && value.principal?.transport === "unix" && value.connection_state === "connected")
    if (local.length !== 1) throw new InputError("Open exactly one local Rex app before opening a session")
    client = local[0].client_id
    clientPID = local[0].principal.pid
    if (!Number.isSafeInteger(clientPID) || clientPID <= 0) throw new InputError("Local Rex process unavailable")
    const actions = JSON.parse(await io.command(rex, ["--autostart=false", "-C", client, "actions", "--json"])).actions
    if (!actions.some((value: any) => value.name === "session.select"))
      throw new InputError("Local Rex app does not support session selection")
  } catch (error) {
    if (error instanceof InputError) throw error
    throw new InputError("Local session or Rex unavailable; open the local Rex app and inspect its connection")
  }
  const command = (...args: string[]) => io.command(rex, ["--autostart=false", ...args])
  const created = JSON.parse(await command("new", `Inbox · ${sessionID}`, "-c", directory, "--shell=none",
    "--json", "--", opencode, "--session", sessionID, directory))
  const session = created.session_id, window = created.initial_windows?.[0]?.window_id
  if (typeof session !== "string" || typeof window !== "string") throw Error("Rex create result unknown")
  await command("-C", client, "do", "session.select", `session_id=${session}`, `window_id=${window}`)
  const inspected = JSON.parse(await command("session", "inspect", session, "--json"))
  if (inspected.session_id !== session || inspected.active_window_id !== window) throw Error("Rex selection outcome unknown")
  await io.command("/usr/bin/osascript", ["-l", "JavaScript", "-e", activateRexFromInbox, String(clientPID), process.env.ASYNC_INBOX_INSTANCE_ID || "dev.opencode.async-inbox.native"])
  return { action: "new_workspace", session, window }
}

function qualifyProjectDetail(detail:ProjectDetail,hostExists:(host:string)=>boolean):ProjectDetail {
  const hosts=new Map(detail.sessions.map(session=>[session.id,session.sourceID]))
  const hostFor=(id:string)=>{
    const host=hosts.get(id)
    return host && hostExists(host) ? host : "unknown"
  }
  const qualify=(id:string)=>identity(hostFor(id),"session",id)
  let captain=detail.captain
  if(captain?.status==="resolved") captain=hostFor(captain.sessionID)==="unknown"
    ? {status:"unavailable",reason:"The captain’s session host could not be verified."}
    : {status:"resolved",sessionID:qualify(captain.sessionID)}
  return {...detail,
    ...(detail.mainSessionID ? {mainSessionID:qualify(detail.mainSessionID)} : {}),
    ...(captain ? {captain} : {}),
    sessions:detail.sessions.map(({sourceID,...session})=>({...session,id:qualify(session.id)})),
    tasks:detail.tasks.map(task=>({...task,owners:task.owners.map(qualify)})),
  }
}
function qualifyPark(scope:ParkedWork) {
  return {...scope,sessions:scope.sessions.map(id=>identity("local","session",id))}
}

export function createBridge(deps: Dependencies) {
  const { inbox } = deps
  const api = inbox.api
  const sessions = sessionSource(inbox)
  const sessionHistory = new SessionHistoryReader()
  const seen = new Set<string>()
  let progressiveEnabled = false
  const previous = new Map<string, Question[]>()
  const mediaDirectories = new Set<string>()
  type Annotation = { status: "starting" | "open" | "completed" | "cancelled" | "failed"; feedback?: string; error?: string }
  const annotations = new Map<string, { view: Annotation; controller: AbortController; done: Promise<void> }>()
  const projects = deps.projects ?? makeProjectSource(() => inbox.get("local"),{
    expectedRoot:process.env.INBOX_PROJECT_ROOT,retainDetails:true,
    remoteHosts:inbox.sources.filter(source=>source.remote).map(source=>({id:source.id,connect:()=>inbox.get(source.id)})),
  })
  // Read-only routing. Writes still verify ownership and membership at their source.
  let projectCatalog = new Map<string,ProjectSummary>()
  const detailReads = new Map<string,symbol>()
  const forms = deps.forms ?? (async (sourceID: string) => nativeForms((await inbox.get(sourceID)).client))
  const permissions = deps.permissions ?? (deps.forms ? undefined
    : async (sourceID: string) => nativePermissions((await inbox.get(sourceID)).client))
  const previousPermissions = new Map<string, Permission[]>()
  const permissionFirstSeen = new Map(inbox.sources.map(source => [source.id, new Map<string, number>()]))
  const sourceExists = (host: string) => inbox.sources.some(source => source.id === host)
  function target(value: string, kind: Parameters<typeof parseIdentity>[1]) {
    try {
      const result = parseIdentity(value, kind)
      if (!sourceExists(result.host)) throw new InputError("Unknown source")
      return result
    } catch { throw new InputError("Invalid source-qualified identity") }
  }
  function validateTargets(method: Method, p: Record<string, any>) {
    if (p.messageID) target(p.messageID, "message")
    if (p.threadID) target(p.threadID, "thread")
    if (p.sessionID) target(p.sessionID, "session")
    if (p.items) for (const item of p.items) target(item.id, item.source)
    if (method.startsWith("form.")) {
      if (target(p.id, "native").host !== target(p.sessionID, "session").host)
        throw new InputError("Form and session sources differ")
    }
    if (p.stepID) {
      const step = target(p.stepID, "step"), owner = target(p.messageID, "message")
      let raw: unknown
      try { raw = JSON.parse(step.id) } catch { throw new InputError("Invalid step identity") }
      if (step.host !== owner.host || !Array.isArray(raw) || raw.length !== 2 || raw[0] !== owner.id || typeof raw[1] !== "string")
        throw new InputError("Step belongs to another request")
    }
  }
  type FormSnapshot = {
    sourceID: string
    forms: (Question & { revision: number; sourceID: string })[]
  }
  async function snapshot(progress?: (view: (SourceSnapshot | FormSnapshot) & { parkedWork?: ParkedWork[] }) => void) {
    const warnings: string[] = []
    const completeFormSources: string[] = []
    const completePermissionSources: string[] = []
    // Keep progressive rows from reappearing before the project park mask is
    // loaded. Queue/form fetches still run in parallel with the scope lookup.
    const scopes=projects.parked?.().then(rows=>rows.map(qualifyPark))
      .catch(()=>{warnings.push("Project park state unavailable");return undefined})
    let deliveryError:unknown
    const ready=progress && ((view:SourceSnapshot | FormSnapshot)=>{
      if(!scopes) return progress(view)
      void scopes.then(parkedWork=>progress(parkedWork ? {...view,parkedWork} : view))
        .catch(error=>{deliveryError=error})
    })
    const [queue, native, parkedWork] = await Promise.all([
      ready ? inbox.snapshotSources(ready) : Promise.all([
        api.list({ disposition: "all" }), api.triageState(), api.unreadCounts(),
      ]).then(([messages, triage, counts]) => ({ messages, triage, counts })),
      Promise.all(inbox.sources.map(async source => {
        const prior = previous.get(source.id) ?? []
        let rows = prior
        try {
          const view = await scanQuestions(await forms(source.id), rows)
          rows = view.rows
          previous.set(source.id, rows)
          if (view.unavailable.length) warnings.push(`${source.label}: native forms incomplete`)
          else completeFormSources.push(source.id)
        } catch { warnings.push(`${source.label}: native forms unavailable`) }
        const priorAsks = previousPermissions.get(source.id) ?? []
        let asks = priorAsks
        if (permissions) try {
          const view = await scanPermissions(await permissions(source.id), asks, permissionFirstSeen.get(source.id))
          asks = view.rows
          previousPermissions.set(source.id, asks)
          if (view.unavailable.length) warnings.push(`${source.label}: approval requests incomplete`)
          else completePermissionSources.push(source.id)
        } catch { warnings.push(`${source.label}: approval requests unavailable`) }
        const formRows = [...rows, ...asks.map(ask => permissionQuestion(ask, source.label))].map(row => ({
          ...row, id: identity(source.id, "native", row.id),
          sessionID: identity(source.id, "session", row.sessionID),
          sessionTitle: `[${source.label}] ${row.sessionTitle ?? row.sessionID}`,
          revision: 1, sourceID: source.id,
        }))
        if (!formRows.length) return formRows
        if (ready) {
          const seenForms = new Set([...prior.map(row => row.id), ...priorAsks.map(row => PERMISSION_PREFIX + row.id)]
            .map(id => identity(source.id, "native", id)))
          const fresh = formRows.filter(form => !seenForms.has(form.id))
          if (fresh.length) ready({sourceID: source.id, forms: fresh})
        }
        const deadline = AbortSignal.timeout(2000)
        const sessions = [...new Set(formRows.map(form => form.sessionID))]
        const owners = new Map<string, Pick<Attribution, "projects" | "projectStatus">>()
        await Effect.runPromise(Effect.forEach(sessions, sessionID =>
          Effect.promise(async () => {
            try {
              const owner = await api.attribution(sessionID, deadline)
              owners.set(sessionID, {
                projects: owner.projects, projectStatus: owner.projectStatus,
              })
            } catch { /* Missing attribution leaves the form intact. */ }
          }), {concurrency: 4, discard: true}), {signal: deadline}).catch(() => {})
        return formRows.map(form => ({
          ...form,
          ...(owners.get(form.sessionID) ?? {projects: [], projectStatus: "unavailable"}),
        }))
      })),
      scopes,
    ])
    if(deliveryError) throw deliveryError
    const { messages, triage } = queue
    if ("warnings" in queue) warnings.push(...queue.warnings)
    const formRows = native.flat()
    // Missing receipts must mean unknown, never "everything is unread". Keep
    // receipt lookup independent of the successful queue/form reads.
    let read: ReadItem[] | undefined
    try {
      if (!api.readState) throw Error("Read status unsupported")
      const requested: ReadItem[] = [
        ...messages.map(row => ({ source: "message" as const, id: row.messageID, revision: row.revision })),
        ...formRows.map(row => ({ source: "native" as const, id: row.id, revision: 1 })),
      ]
      const confirmed: ReadItem[] = []
      for (let offset = 0; offset < requested.length; offset += 500)
        confirmed.push(...await api.readState(requested.slice(offset, offset + 500)))
      read = confirmed
    } catch { warnings.push("Read status unknown; queue remains available") }
    const warning = [ready ? inbox.configurationWarning : inbox.warning(), ...warnings].filter(Boolean).join(" · ") || undefined
    return { messages, forms: formRows, triage, ...(parkedWork ? { parkedWork } : {}),
      ...("counts" in queue ? { counts: queue.counts } : {}),
      ...("completeMessageSources" in queue ? {
        completeMessageSources: queue.completeMessageSources, completeFormSources, completePermissionSources,
        sourceIDs: inbox.sources.map(source => source.id),
      } : {}),
      warning, ...(read !== undefined ? { read } : {}) }
  }
  async function dispatch(method: Method, p: Record<string, any>, onLocalProject?: (detail: ProjectDetail) => void): Promise<unknown> {
    switch (method) {
      case "snapshot": return snapshot()
      case "history": return api.history(p.threadID)
      case "sessions.list": return sessions.list()
      case "sessions.send": return sessions.send(target(p.sessionID, "session"), p.text, p.requestID)
      case "session.status": return {status: await api.senderStatus(p.sessionID)}
      case "session.history": {
        const {host, id} = target(p.sessionID, "session")
        const scope = identity(host, "session", id)
        const page = await sessionHistory.page(scope, p.cursor, async signal => {
          const connection = await inbox.get(host)
          signal.throwIfAborted()
          const items = await connection.sessionHistoryInbox(id, signal)
          return collectSessionHistory(items, connection.sessionHistoryNative(id, signal))
        })
        return {...page, items: page.items.map(item => ({...item, id: identity(host, "history", item.id)}))}
      }
      case "markRead": return api.markRead(p.items)
      case "acknowledge": return api.acknowledge(p.messageID)
      case "draft.get": return api.getDraft(p.messageID)
      case "draft.save": return api.saveDraft(p.messageID, p.draft)
      case "draft.discard": return api.discardDraft(p.messageID)
      case "images.import":
      case "projects.images.import": return { images: await importReplyImages(p.paths, p.images) }
      case "images.open": {
        const directory = await mkdtemp(join(tmpdir(), "rune-inbox-reply-image-"))
        mediaDirectories.add(directory)
        const extension = p.image.mime === "image/png" ? "png" : p.image.mime === "image/jpeg" ? "jpg" : "webp"
        const file = join(directory, `image.${extension}`)
        await writeFile(file, imageBytes(p.image), { mode: 0o600 })
        await (deps.openURL ?? openURL)(file)
        return { opened: true }
      }
      case "reply": return api.reply(p.messageID, p.draft)
      case "checklist.get": return api.getChecklist(p.messageID)
      case "checklist.set": return api.setChecklistStep(p.messageID, p.stepID, p.patch)
      case "checklist.send": return api.sendChecklist(p.messageID, {
        requestID: p.requestID, text: p.text, expect: p.expect, revision: p.revision,
      })
      case "questions.get": return api.getQuestions(p.messageID)
      case "questions.send": return api.sendQuestions(p.messageID, {
        requestID: p.requestID, revision: p.revision, answers: p.answers,
      })
      case "triage": return api.setTriage(p.items, p.until)
      case "form.get":
      case "form.reply": {
        const f = target(p.id, "native"), s = target(p.sessionID, "session")
        if (isPermissionID(f.id)) {
          if (!permissions) throw new InputError("Approval requests unavailable")
          const native = await permissions(f.host), address = { id: f.id.slice(PERMISSION_PREFIX.length), sessionID: s.id }
          if (method === "form.get") return { status: await native.pending(address) ? "pending" : "answered" }
          try { return { settlement: await settlePermission(native, address, p.answer) } }
          catch (error) { if (error instanceof TypeError) throw new InputError(error.message); throw error }
        }
        const native = await forms(f.host), address = { id: f.id, sessionID: s.id }
        return method === "form.get" ? native.detail(address) : { settlement: await settleQuestion(native, address, p.answer) }
      }
      case "projects.list":
      case "projects.preview": {
        const catalog=await (method==="projects.preview" && projects.preview ? projects.preview() : projects.list())
        if (method==="projects.list" || !projectCatalog.size) projectCatalog=new Map(catalog.map(p=>[p.path,p]))
        return catalog.map(p=>p.outline ? {...p,outline:qualifyProjectDetail(p.outline,sourceExists)} : p)
      }
      case "projects.create": {
        if(!projects.create) throw new InputError("Project creation unavailable")
        const created=await projects.create({title:p.title,slug:p.slug})
        return created.sessionID ? {...created,sessionID:identity("local","session",created.sessionID)} : created
      }
      case "projects.work.change": {
        if(!projects.changeWork) throw new InputError("Project work controls unavailable")
        const change=await projects.changeWork(workChangeInput.parse(p))
        return change.parked ? {...change,parked:qualifyPark(change.parked)} : change
      }
      case "projects.context.change": {
        if(!projects.changeContext) throw new InputError("Project context controls unavailable")
        return projects.changeContext(contextChangeInput.parse(p))
      }
      case "projects.session.create": {
        if(!projects.createSession) throw new InputError("Project session creation unavailable")
        const {sessionID}=await projects.createSession({path:p.path,requestID:p.requestID})
        return {sessionID:identity("local","session",sessionID)}
      }
      case "projects.followup": {
        const selected=target(p.sessionID,"session")
        const input={path:p.path,text:p.text,requestID:p.requestID,sessionID:selected.id,...(p.images?{images:p.images}:{})}
        if(selected.host==="local" && projects.followup)
          return projects.followup({...input,...(p.intent?{intent:p.intent}:{})})
        if(p.intent==="captain" && projects.followupOnSource)
          return projects.followupOnSource(selected.host,{...input,intent:"captain"})
        throw new InputError("Follow-up unavailable for this project source")
      }
      case "projects.detail": {
        const path=p.path, read=Symbol()
        detailReads.set(path,read)
        try {
          const project = projectCatalog.get(path) ?? (await (projects.preview ? projects.preview() : projects.list())).find(project => project.path === path)
          if (detailReads.get(path)!==read) throw new InputError("Project detail read superseded")
          if (!project) throw new InputError("Project unavailable in local project list")
          const qualify=(detail:ProjectDetail)=>qualifyProjectDetail({
            ...detail,workContext:detail.workContext ?? projectWorkContext(undefined),
          },sourceExists)
          const detail=await projects.detail(project,{
            fresh:true,
            onLocal:onLocalProject && (detail=>{
              if(detailReads.get(path)===read) onLocalProject(qualify(detail))
            }),
          })
          if(detailReads.get(path)!==read) throw new InputError("Project detail read superseded")
          return qualify(detail)
        } finally {
          if(detailReads.get(path)===read) detailReads.delete(path)
        }
      }
      case "session.open": {
        const selected = target(p.sessionID, "session")
        if (inbox.sources.find(source => source.id === selected.host)?.remote)
          throw new InputError("Remote session: open Rex on the source host to view this conversation")
        const raw = inbox.localSession(p.sessionID)
        return deps.openSession ? deps.openSession(raw) : openNativeSession(raw,
          async sessionID => (await inbox.get(selected.host)).client.session.get({ sessionID }, { signal: AbortSignal.timeout(5000) }))
      }
      case "review.open": {
        // Resolve through federation so remote loopback links stay disabled.
        const row = (await api.list({ disposition: "all" })).find(row => row.messageID === p.messageID)
        if (row?.card?.kind !== "review") throw new InputError("Review unavailable")
        const url = new URL(row.card.url)
        if (!["http:", "https:"].includes(url.protocol) || url.username || url.password)
          throw new InputError("Invalid review URL")
        await (deps.openURL ?? openURL)(url.href)
        return { opened: true }
      }
      case "evidence.open": {
        const row = await currentRow(p.messageID)
        if (p.expectedRevision !== undefined && row.revision !== p.expectedRevision)
          throw new InputError("The card changed; refresh it before opening evidence")
        const evidence = row.card?.evidence?.[p.index]
        if (!evidence) throw new InputError("Evidence is not attached to this card")
        const localFile = evidence.kind !== "mermaid" && isAbsolute(evidence.source)
        if ((localFile || p.reveal) && (!localFile || target(p.messageID, "message").host !== "local"))
          throw new InputError("Only a local attachment can be shown in Finder")
        const directory = await mkdtemp(join(tmpdir(), "rune-inbox-media-"))
        mediaDirectories.add(directory)
        try {
          const resource = await prepareEvidence(evidence, directory, deps.workspace)
          if (p.reveal) {
            if (deps.reveal) await deps.reveal(evidence.source)
            else await promisify(execFile)("/usr/bin/open", ["-R", evidence.source], {timeout: 10000})
            mediaDirectories.delete(directory)
            await rm(directory, { recursive: true, force: true })
          } else await (deps.openURL ?? openURL)(resource)
          return { opened: true, kind: evidence.kind, revealed: !!p.reveal }
        } catch (error) {
          mediaDirectories.delete(directory)
          await rm(directory, { recursive: true, force: true })
          throw error
        }
      }
      case "file.open": {
        const origin = target(p.messageID, "message")
        if (origin.host !== "local") throw new InputError("This file is on the other host. Open it in that host’s Inbox.")
        const c = await inbox.get(origin.host)
        const row = (await c.list({disposition:"all"})).find(item => item.messageID === origin.id)
        if (!row) throw new InputError("Message unavailable; refresh the inbox")
        await openMessageFile(row, p.href, {
          directory: async sessionID => (await c.client.session.get({sessionID}, {signal: AbortSignal.timeout(5000)})).location.directory,
          open: deps.openURL ?? openURL,
        })
        return {opened:true}
      }
      case "annotate.start": {
        const row = await currentRow(p.messageID)
        if (!row.card || !["question", "decision"].includes(row.card.kind)) throw new InputError("This card has no answer brief")
        if (!deps.annotate && !Bun.which("plannotator") && !Bun.which(`${process.env.HOME}/.local/bin/plannotator`))
          throw new InputError("Install Plannotator to annotate this brief")
        const annotationID = crypto.randomUUID(), controller = new AbortController()
        const entry = { view: { status: "starting" } as Annotation, controller, done: Promise.resolve() }
        annotations.set(annotationID, entry)
        entry.done = (deps.annotate ?? annotateNative)(row, controller.signal, () => {
          if (!controller.signal.aborted) entry.view = { status: "open" }
        }).then(feedback => {
          entry.view = controller.signal.aborted || !feedback ? { status: "cancelled" } : { status: "completed", feedback }
        }, () => {
          entry.view = controller.signal.aborted ? { status: "cancelled" } : { status: "failed", error: "Private annotation failed; your draft is unchanged" }
        })
        return { annotationID }
      }
      case "annotate.status":
      case "annotate.cancel": {
        const entry = annotations.get(p.annotationID)
        if (!entry) throw new InputError("Unknown annotation")
        if (method === "annotate.cancel") {
          entry.controller.abort()
          await entry.done
          entry.view = { status: "cancelled" }
        }
        return entry.view
      }
    }
  }
  async function currentRow(messageID: string) {
    const row = (await api.list({ disposition: "all" })).find(row => row.messageID === messageID)
    if (!row) throw new InputError("Message unavailable; refresh the inbox")
    return row
  }
  async function checklistRevision(messageID: string) {
    const owner = target(messageID, "message")
    const connection = await inbox.get(owner.host)
    const view = await connection.getChecklist(owner.id)
    if (view.revision !== undefined) return view.revision
    // Older services omit revision. Even for those, consult only the owner.
    return (await connection.list({ disposition: "all" })).find(row => row.messageID === owner.id)?.revision
  }
  return {
    watchChanged(listener: () => void) {
      const notify = () => { if (progressiveEnabled) listener() }
      const stop = api.watch(notify)
      // Approvals and native forms are not inbox messages: watch each host's
      // OpenCode events so a request or an answer elsewhere refreshes within
      // seconds even while the window is hidden. Events only invalidate.
      const controller = new AbortController()
      if (permissions) for (const source of inbox.sources) void (async () => {
        while (!controller.signal.aborted) {
          try {
            for await (const _ of (await permissions(source.id)).changes(controller.signal)) notify()
          } catch { /* Snapshot reports unavailable hosts; retry the stream quietly. */ }
          if (!controller.signal.aborted) await Bun.sleep(2000)
        }
      })()
      return () => { controller.abort(); stop() }
    },
    async handle(input: unknown, partial?: (response: Response) => void, after?: Promise<void>): Promise<Response> {
      const envelope = z.strictObject({ id: text.max(256), method: text, params: z.unknown().optional() }).safeParse(input)
      if (!envelope.success) return failure(null, "invalid_request", "Expected {id,method,params?}", "not_started")
      const { id, method, params } = envelope.data
      if (seen.has(id)) return failure(id, "duplicate_id", "Request ID already seen; inspect state instead of replaying", "not_started")
      seen.add(id)
      if (!Object.hasOwn(schemas, method)) return failure(id, "unknown_method", "Unknown bridge method", "not_started")
      const name = method as Method
      const parsed = schemas[name].safeParse(params ?? {})
      if (!parsed.success) return failure(id, "invalid_params", "Parameters do not match method schema", "not_started")
      try { validateTargets(name, parsed.data) }
      catch { return failure(id, "invalid_target", "Invalid source-qualified target", "not_started") }
      if (name === "snapshot.progressive" && "watchChanges" in parsed.data && parsed.data.watchChanges) progressiveEnabled = true
      if (after) await after
      try {
        if (name === "checklist.set" &&
          "expectedRevision" in parsed.data && parsed.data.expectedRevision !== undefined && "messageID" in parsed.data) {
          let revision
          try { revision = await checklistRevision(parsed.data.messageID) }
          catch { return failure(id, "unavailable_target", "Could not verify the checklist on its host", "not_started") }
          if (revision !== parsed.data.expectedRevision)
            return failure(id, "revision_mismatch", "The card changed; refresh it before acting", "not_started")
        }
        const result = name === "snapshot.progressive"
          ? await snapshot(view => partial?.({ id, ok: true, partial: true, result: view }))
          : await dispatch(name, parsed.data, partial && (result => partial({ id, ok: true, partial: true, result })))
        return { id, ok: true, result: result ?? null }
      } catch (error) {
        if (name === "checklist.send" && isChecklistChanged(error))
          return failure(id, "checklist_changed", "The checklist changed before Send", "not_started")
        if (name === "questions.send" && isQuestionBundleRejected(error))
          return failure(id, "question_bundle_rejected", "The answers were not submitted. Reload the current question card.", "not_started")
        if (error instanceof SessionHistoryCursorError)
          return failure(id, "history_cursor_unavailable", error.message, "not_started")
        if (error instanceof SessionHistoryTooLarge)
          return failure(id, "history_too_large", error.message, "not_started")
        if (error instanceof ProjectSessionUnconfirmed) return failure(id, "session_unconfirmed", error.message, "unknown")
        if (error instanceof InputError || error instanceof SessionTargetError || error instanceof FileLinkError || error instanceof ImageRepliesUnavailable || error instanceof ProjectInputError) return failure(id, "unavailable_target", error.message, "not_started")
        // Never leak provider payloads, private URLs, headers or stack traces.
        return failure(id, "operation_failed",
          reads.has(name) ? "Read failed; source may be unavailable" : "Action outcome unknown; inspect current state before another action",
          reads.has(name) ? "not_started" : "unknown")
      }
    },
    async close() {
      await sessionHistory.close()
      for (const entry of annotations.values()) entry.controller.abort()
      await Promise.all([...annotations.values()].map(entry => entry.done))
      await Promise.all([...mediaDirectories].map(directory => rm(directory, { recursive: true, force: true })))
      await inbox.close()
    },
  }
}

/** History bypasses unrelated reads, but waits for prior mutations. Drain all lanes. */
export async function runStdio(bridge: ReturnType<typeof createBridge>, input: NodeJS.ReadableStream = process.stdin,
  output: (line: string) => void = line => { process.stdout.write(line + "\n") }, signal?: AbortSignal) {
  const lines = createInterface({ input, crlfDelay: Infinity })
  const stop = () => { lines.close() }
  signal?.addEventListener("abort", stop, { once: true })
  let lane = Promise.resolve()
  let mutations = Promise.resolve()
  const refreshes = new Set<Promise<void>>()
  let transportError: unknown
  const emit = (response: Response) => output(JSON.stringify(response))
  let watching = true, notificationQueued = false
  const unwatch = bridge.watchChanged(() => {
    if (!watching || notificationQueued) return
    notificationQueued = true
    queueMicrotask(() => {
      notificationQueued = false
      if (!watching) return
      try { output(JSON.stringify({ event: "changed" })) }
      catch (error) { transportError = error; stop() }
    })
  })
  try {
    for await (const line of lines) {
      if (signal?.aborted) break
      if (!line.trim()) continue
      let request: unknown
      try { request = JSON.parse(line) }
      catch { output(JSON.stringify(failure(null, "invalid_json", "Expected a JSON line", "not_started"))); continue }
      const method = typeof request === "object" && request !== null && "method" in request ? request.method : undefined
      const catalogRead = method === "sessions.list" || method === "projects.preview" || method === "projects.list" || method === "projects.detail"
      const historyRead = method === "history" || method === "session.history"
      if (method === "snapshot.progressive" || historyRead || method === "session.status" || catalogRead) {
        const refresh = bridge.handle(request, emit, historyRead || catalogRead ? mutations : undefined).then(emit)
        refreshes.add(refresh)
        void refresh.then(() => refreshes.delete(refresh), error => {
          transportError = error
          refreshes.delete(refresh)
        })
      } else {
        // Validate/reserve IDs on arrival, while execution stays strictly FIFO.
        const response = bridge.handle(request, emit, lane)
        lane = Promise.all([lane, response]).then(([, result]) => emit(result))
        if (typeof method !== "string" || !reads.has(method as Method)) mutations = lane
        void lane.catch(() => {})
      }
    }
  } finally {
    watching = false
    unwatch()
    signal?.removeEventListener("abort", stop)
    lines.close()
    try {
      const drained = await Promise.allSettled([lane, ...refreshes])
      const failed = drained.find(result => result.status === "rejected")
      if (failed?.status === "rejected") throw failed.reason
      if (transportError) throw transportError
    }
    finally { await bridge.close() }
  }
}

if (import.meta.main) {
  const controller = new AbortController()
  const stop = () => { controller.abort() }
  process.once("SIGTERM", stop)
  process.once("SIGINT", stop)
  try { await runStdio(createBridge({ inbox: await configuredInbox() }), process.stdin, undefined, controller.signal) }
  catch { process.stderr.write("Rune inbox bridge stopped; inspect state before retrying an action.\n"); process.exitCode = 1 }
  finally {
    process.removeListener("SIGTERM", stop)
    process.removeListener("SIGINT", stop)
  }
}
