import { Model, type Plugin } from "@opencode/plugin/effect"
import { Session } from "@opencode/schema/session"
import type { SessionMessage } from "@opencode/schema/session-message"
import { DateTime, Effect, Schema, Stream } from "effect"
import type { Inbox } from "../inbox/application"
import { publicationID, type Draft, type MessageRecord, type Publish } from "../inbox/model"
import { AsyncBoundary, toPromise } from "../plugin/adapters"
import type { Admit } from "../replies/service"
import { captureTitle } from "./capture"
import { classifierText } from "./turn"

type Context = Parameters<Parameters<typeof Plugin.define>[0]["effect"]>[0]
type ModelRef = typeof Model.Ref.Encoded
type Catalog = ReadonlyArray<typeof Model.Info.Type>
type Location = { directory: string; workspaceID?: string }
type Idle = typeof SessionMessage.Idle.Type
type ErrorRecord = NonNullable<Idle["error"]>

const reasons: Readonly<Record<string, string>> = {
  "provider.quota": "balance or quota exhausted",
  "provider.rate-limit": "rate limit",
  "provider.no-route": "model unavailable",
  "provider.auth": "authentication needed",
  "provider.free-limit": "free usage limit",
  "provider.go-limit": "Go usage limit",
  "provider.go-access": "Go access required",
  "provider.chatgpt-limit": "ChatGPT usage limit",
  "provider.chatgpt-workspace-limit": "ChatGPT workspace usage limit",
  "provider.budget-limit": "budget limit",
  "provider.model-budget-limit": "model budget limit",
}

export function stopReason(error: ErrorRecord) {
  if (Object.hasOwn(reasons, error.type)) {
    if (error.type === "provider.quota" && /^(?:your )?balance is empty\b/i.test(error.message)) return "balance empty"
    return reasons[error.type]
  }
  // The Claude Agent adapter can return its subscription-limit banner as
  // provider.unknown. Unknown errors without explicit account evidence stay silent.
  if (error.type === "provider.unknown") {
    if (error.status === 401 || error.status === 403) return "authentication needed"
    if (error.status === 429 || /^you['’]ve hit your (?:\d+-hour|daily|weekly|monthly|usage) limit\b/i.test(error.message))
      return "rate limit"
  }
}

const modelName = (model: ModelRef) => `${model.providerID}/${model.id}`
const switchLabel = (model: ModelRef) => `Switch to ${modelName(model)} and continue`
const sameModel = (a: ModelRef | undefined, b: ModelRef) => a?.providerID === b.providerID && a.id === b.id
const sameLocation = (a: Location, b: Location) => a.directory === b.directory && a.workspaceID === b.workspaceID
const millis = (time?: DateTime.Utc) => time === undefined ? undefined : DateTime.toEpochMillis(time)
const modelRef = Schema.decodeSync(Model.Ref)
const allowedID = (id: string) => /^[\w./:@-]+$/.test(id)
const claude = (name: string) => /\b(?:claude|opus|sonnet|haiku|fable)\b/i.test(name.replace(/[_/]/g, "-"))

function eligible(model: Catalog[number], failed: ModelRef | undefined) {
  return model.providerID !== failed?.providerID && model.enabled && model.status !== "deprecated" &&
    (model.type === undefined || model.type === "chat") && model.capabilities.tools &&
    model.capabilities.input.includes("text") && model.capabilities.output.includes("text") &&
    allowedID(model.providerID) && allowedID(model.id) && switchLabel(model).length <= 100 &&
    (model.providerID === "claude-agent" || !claude(`${model.id} ${model.modelID} ${model.name} ${model.family ?? ""}`))
}

export function alternatives(catalog: Catalog, failed?: ModelRef): ModelRef[] {
  const isClaude = failed && (failed.providerID === "claude-agent" || claude(failed.id))
  const tier = failed?.id.match(/opus|sonnet|haiku|fable/i)?.[0].toLowerCase()
  function rank(model: Catalog[number]) {
    if (isClaude && model.providerID === "claude-agent") return model.id === tier ? 0 : 1
    if (model.id === failed?.id) return 2
    if (model.providerID === "opencode-go") return 3
    return 4
  }
  const seen = new Set<string>()
  return catalog.filter(model => eligible(model, failed))
    .sort((a, b) => rank(a) - rank(b) || Number(b.status === "active") - Number(a.status === "active"))
    .filter(model => {
      if (seen.has(model.providerID)) return false
      seen.add(model.providerID)
      return true
    }).slice(0, 3).map(({ providerID, id }) => ({ providerID, id }))
}

export type ProviderStop = {
  idleID: string
  idleAt: number
  failedModel?: ModelRef
  choices: ModelRef[]
  phase?: "running" | "retired"
}
export type ProviderStopAction = Pick<ProviderStop, "idleAt" | "failedModel"> & {
  kind: "reply" | "retry" | "switch" | "stop"
  model?: ModelRef
}

function briefActivity(messages: readonly SessionMessage.Info[], end: number, busy: number) {
  for (let i = end - 1; i >= 0; i--) {
    const message = messages[i]!
    if (millis(message.time.created)! < busy || ["idle", "user", "synthetic"].includes(message.type)) break
    if (message.type !== "assistant") continue
    for (const part of [...message.content].reverse()) {
      if (part.type === "tool" && /^[\w.:-]{1,60}$/.test(part.name)) return `Tool: ${part.name}`
      if (part.type !== "text") continue
      const safe = classifierText(part.text)
      if (safe?.trim()) {
        const title = captureTitle(safe)
        if (title !== "Message from the session") return title
      }
    }
  }
  return "No assistant activity recorded for this turn."
}

export function stoppedTurn(session: Session.Info, messages: readonly SessionMessage.Info[]) {
  if (session.outcome !== "failed" || session.time.archived) return
  const idleAt = millis(session.time.idle)
  const busy = millis(session.time.busy) ?? 0
  if (idleAt === undefined || busy > idleAt) return
  const end = messages.findLastIndex(m => m.type === "idle")
  const idle = messages[end]
  if (idle?.type !== "idle" || idle.outcome !== "failed" || millis(idle.time.created) !== idleAt || !idle.error) return
  const reason = stopReason(idle.error)
  if (!reason) return
  const last = messages[end - 1]
  const model: ModelRef | undefined = last?.type === "assistant" && millis(last.time.created)! >= busy &&
    last.error?.type === idle.error.type && last.error.message === idle.error.message ? last.model : session.model
  return { idleID: idle.id, idleAt, model, reason, error: idle.error, activity: briefActivity(messages, end, busy) }
}

type StoppedTurn = NonNullable<ReturnType<typeof stoppedTurn>>
function publication(turn: StoppedTurn, state: ProviderStop): Publish {
  const model = state.failedModel
  const where = model && allowedID(model.providerID) && allowedID(model.id) ? modelName(model).slice(0, 120) : "unknown model"
  const safe = classifierText(turn.error.message)
  const error = safe?.trim() ? safe : "[Provider message withheld]"
  return {
    requestID: `provider-stop:${turn.idleID}`,
    priority: "blocking",
    body: `Stopped: ${turn.reason} (${where})`.slice(0, 160),
    card: {
      kind: "decision",
      brief: `Model: ${where}\n\nProvider message:\n\n\`\`\`\n${error}\n\`\`\`\n\nLast activity: ${turn.activity}`,
      recommendation: state.choices[0] ? switchLabel(state.choices[0]) : "Retry when the provider is available again.",
      choices: [
        ...state.choices.map(model => ({ label: switchLabel(model), consequence: "Change this session's model and resume the turn." })),
        { label: "Retry", consequence: "Resume with the same model." },
        { label: "Stop", consequence: "Close this request and leave the session idle." },
      ],
    },
  }
}

export function providerStopAction(record: MessageRecord, draft: Draft): ProviderStopAction | undefined {
  const state = record.providerStop
  if (!state || draft.kind !== "answer") return
  const target = { idleAt: state.idleAt, ...(state.failedModel ? { failedModel: state.failedModel } : {}) }
  if (draft.choice === "Stop") return { ...target, kind: "stop" }
  if (draft.choice === "Retry") return { ...target, kind: "retry", ...(state.failedModel ? { model: state.failedModel } : {}) }
  if (draft.choice == null) return { ...target, kind: "reply" }
  const model = state.choices.find(m => switchLabel(m) === draft.choice)
  if (!model) throw Error("This provider stop has changed. Choose a current option or write a reply.")
  return { ...target, kind: "switch", model }
}

export function providerStopAdmission(ctx: Context, ordinary: Admit): Admit {
  return async (payload, signal) => {
    const action = payload.providerStop
    if (!action) return ordinary(payload, signal)
    if (action.kind === "stop") return "admitted"
    const run = <A, E>(effect: Effect.Effect<A, E>) => toPromise(effect, AbortSignal.any([signal, AbortSignal.timeout(8000)]))
    const sessionID = Session.ID.make(payload.sessionID)
    const get = () => run(ctx.session.get({ sessionID }))
    const matches = (session: Session.Info) => millis(session.time.idle) === action.idleAt &&
      (millis(session.time.busy) ?? 0) <= action.idleAt && session.outcome === "failed" && !session.time.archived
    async function replay() {
      // Admission can succeed just before shutdown loses its reply receipt.
      // A replay must not switch the model of an already running execution.
      const messages = await run(ctx.session.context({ sessionID }))
      return messages.some(m => m.id === payload.id) ? "admitted" as const : "undeliverable" as const
    }
    try {
      const { model } = action
      let session = await get()
      if (!matches(session)) return await replay()
      if (action.kind === "switch" && model) {
        const catalog = await run(ctx.model.list({ location: session.location }))
        session = await get()
        if (!matches(session)) return await replay()
        if (!catalog.data.some(candidate => sameModel(candidate, model) && eligible(candidate, action.failedModel)))
          return "undeliverable"
      }
      if (model && (!sameModel(session.model, model) || session.model?.variant !== model.variant))
        await run(ctx.session.switchModel({ sessionID, model: modelRef(model) }))
      const continuation = action.kind === "switch" && model
        ? `Model switched to ${modelName(model)} after a provider error. Continue where you stopped.\n\n`
        : action.kind === "retry" ? "The human asked to retry after a provider error. Continue where you stopped.\n\n" : ""
      return ordinary({ ...payload, text: continuation + payload.text }, signal)
    } catch (error) {
      return (error as { _tag?: string })?._tag === "Session.NotFoundError" ? "undeliverable" : "pending"
    }
  }
}

const prefix = "provider-stop/v1/"
type Pointer = { sessionID: string; location: Location; messageID: string }

export function startProviderStop(ctx: Context, inbox: Inbox) {
  return Effect.gen(function* () {
    const boundary = new AsyncBoundary()
    yield* Effect.addFinalizer(() => Effect.promise(() => boundary.close()))
    const run = <A, E>(effect: Effect.Effect<A, E>) =>
      toPromise(effect, AbortSignal.any([boundary.lifetime.signal, AbortSignal.timeout(15000)]))
    const scope = ctx.location

    async function close(messageID: string, running: boolean) {
      await inbox.mutate(messageID, record => {
        const state = record.providerStop
        if (!state || state.phase === "retired") return { result: undefined }
        const suspend = running && (record.disposition === "open" || state.phase === "running")
        if (suspend && state.phase === "running") return { result: undefined }
        return { result: undefined, next: {
          ...record,
          providerStop: { ...state, phase: suspend ? "running" : "retired" },
          ...(record.disposition === "open" ? { disposition: "expired", revision: record.revision + 1 } : {}),
        } }
      })
    }

    async function observe(sid: string, inspectIdle: boolean) {
      const key = prefix + sid
      const pointer = await run(ctx.storage.get(key)) as Pointer | undefined
      if (!inspectIdle && !pointer) return
      const record = pointer && await inbox.store.get(pointer.messageID)
      const sessionID = Session.ID.make(sid)
      const session = await run(ctx.session.get({ sessionID })).catch(error => {
        if ((error as { _tag?: string })?._tag !== "Session.NotFoundError") throw error
      })
      if (session && !sameLocation(session.location, scope)) return
      const running = !!session && !session.time.archived &&
        (millis(session.time.busy) ?? 0) > (millis(session.time.idle) ?? 0)
      if (running) {
        if (record) await close(record.messageID, true)
        return
      }
      const turn = inspectIdle && session?.outcome === "failed" && !session.time.archived
        ? stoppedTurn(session, await run(ctx.session.context({ sessionID }))) : undefined
      if (!turn) {
        if (!inspectIdle) return
        if (record) await close(record.messageID, false)
        if (pointer) await run(ctx.storage.remove(key))
        return
      }
      if (record?.providerStop?.idleID === turn.idleID) return
      const catalog = await run(ctx.model.list()).catch(() => undefined)
      const state: ProviderStop = {
        idleID: turn.idleID, idleAt: turn.idleAt,
        ...(turn.model ? { failedModel: turn.model } : {}),
        choices: alternatives(catalog?.data ?? [], turn.model),
      }
      const input = publication(turn, state)
      if (record?.providerStop && await inbox.mutate(record.messageID, current => {
        const currentStop = current.providerStop
        if (!currentStop || currentStop.phase === "retired" ||
            (current.disposition !== "open" && currentStop.phase !== "running")) return { result: false }
        return { result: true, next: {
          ...current, body: input.body, card: input.card, revision: current.revision + 1,
          disposition: "open", providerStop: state,
        } }
      })) return
      const messageID = publicationID(sid, input.requestID)
      await run(ctx.storage.set(key, { messageID, sessionID: sid, location: {
        directory: scope.directory, ...(scope.workspaceID ? { workspaceID: scope.workspaceID } : {}),
      } }))
      // The pointer is durable before publish. Recovery rechecks the same
      // terminal record; a committed publication needs no second call.
      if (!await inbox.store.get(messageID))
        await run(inbox.publishEffect(sid, input, state))
    }

    const lanes = new Map<string, Promise<void>>()
    function schedule(sid: string, inspectIdle = true) {
      const previous = lanes.get(sid) ?? Promise.resolve()
      const task = boundary.track(async () => {
        await previous
        if (!boundary.lifetime.signal.aborted) await observe(sid, inspectIdle)
      }).catch(() => {
        if (!boundary.lifetime.signal.aborted) console.error("provider-stop: session observation unavailable")
      })
      lanes.set(sid, task)
      void task.then(() => { if (lanes.get(sid) === task) lanes.delete(sid) })
    }
    yield* ctx.event.subscribe({ types: [
      "session.idle", "session.execution.started", "session.execution.failed", "session.execution.succeeded",
      "session.execution.interrupted", "session.archived", "session.deleted",
    ] }).pipe(
      Stream.runForEach(event => Effect.sync(() => {
        if (!event.location || sameLocation(event.location, scope)) schedule(event.data.sessionID, event.type !== "session.execution.started")
      })),
      Effect.catch(() => Effect.logWarning("provider-stop: event subscription unavailable")),
      Effect.forkScoped,
    )
    yield* boundary.effect(async () => {
      let after: string | undefined
      do {
        const page = await run(ctx.storage.scan({ prefix, after, limit: 50 }))
        for (const { value } of page.entries) {
          const pointer = value as Pointer
          if (sameLocation(pointer.location, scope)) schedule(pointer.sessionID)
        }
        after = page.next
      } while (after)
    }).pipe(Effect.catch(() => Effect.logWarning("provider-stop: recovery scan unavailable")), Effect.forkScoped)
  })
}
