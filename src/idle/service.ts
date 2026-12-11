import { Plugin, Model, Provider } from "@opencode/plugin/effect"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { Effect, Schema, Stream } from "effect"
import { InboxRpc } from "../plugin/rpc"
import type { Message } from "../inbox/model"
import { AsyncBoundary, toPromise } from "../plugin/adapters"
import { classify } from "./classification"
import { GuardFailure, inspect, type Handoff } from "./guard"
import { classifierText, completedTurn, type ReplyRef, type Turn } from "./turn"
import { GuardRpc, handoffRecord } from "./rpc"
import { captureRequestID } from "./notices"
import { capturePublication } from "./capture"

type Context = Parameters<Parameters<typeof Plugin.define>[0]["effect"]>[0]
export const model = { providerID: Provider.ID.make("opencode-go"), id: Model.ID.make("minimax-m3.1-flash") }
const prefix = "idle-handoff/"
const key = (sid: string, turnID: string) => `${prefix}turn/${sid}/${turnID}`
const normalize = (s: string) => s.trim().toLowerCase().replace(/\s+/g, " ")

export function containsFinal(row: Pick<Message, "card" | "body">, finalText: string) {
  const { card } = row
  if (!card) return row.body.trim() === finalText
  if (card.brief?.trim() === finalText) return true
  // Structured requests expose the ask in the body and bundle question titles.
  // An FYI or question card title, by contrast, may abbreviate a different brief.
  if (card.kind === "decision" && "questions" in card &&
      card.questions.some(question => question.title.trim() === finalText)) return true
  return (card.kind === "decision" || card.kind === "checklist" || card.kind === "review") &&
    row.body.trim() === finalText
}

/** Explicit directories take precedence, including an empty deny-all list.
 * projectRoot is opt-in only when supplied in options, never the cwd/env fallback. */
export function idleHandoffEnabled(options: Record<string, unknown>, directory: string) {
  if (options.idleHandoff !== undefined && options.idleHandoff !== true) return false
  const trusted = options.idleHandoffTrustedDirectories
  if (trusted !== undefined) return Array.isArray(trusted) &&
    trusted.every(value => typeof value === "string" && value.length > 0) && trusted.includes(directory)
  return typeof options.projectRoot === "string" && options.projectRoot === directory
}

async function pages<T>(get: (cursor?: string) => Promise<{ items: T[]; next?: string }>) {
  const rows: T[] = []
  let cursor: string | undefined
  do {
    const page = await get(cursor)
    rows.push(...page.items)
    cursor = page.next
  } while (cursor)
  return rows
}

/** One inbox plugin owns the registrations and scoped streams. The existing
 * durable guard stays a testable async domain boundary; no second plugin loads. */
export function startIdleHandoff(ctx: Context) {
  return Effect.gen(function* () {
    const enabled = idleHandoffEnabled(ctx.options, ctx.location.directory)
    yield* ctx.rpc.register(GuardRpc, {
      status: ({ sessionID, after }) => ctx.storage.scan({ prefix: `${prefix}turn/${sessionID}/`, after, limit: 50 }).pipe(
        Effect.map(page => ({
          enabled,
          items: page.entries.map(entry => handoffRecord.parse(entry.value)),
          ...(page.next ? { next: page.next } : {}),
        })),
      ),
    }).pipe(Effect.orDie)
    if (!enabled) return
    const allFinals = ctx.options.idleHandoffAllFinals === true

    const boundary = new AsyncBoundary()
    // Interrupt streams before aborting and draining their async domain work.
    yield* Effect.addFinalizer(() => Effect.promise(() => boundary.close()))
    const run = <A, E>(effect: Effect.Effect<A, E>) =>
      toPromise(effect, AbortSignal.any([boundary.lifetime.signal, AbortSignal.timeout(20000)]))
    const inbox = ctx.rpc(InboxRpc)
    const history = (threadID: string) => pages(cursor => run(inbox.history({ threadID, cursor })))
    type HistoryRow = Awaited<ReturnType<typeof history>>[number]
    function progress(rows: HistoryRow[], sessionID: string, since: number, finalText?: string) {
      return rows.find(r => !r.activity && r.sessionID === sessionID && r.createdAt >= since &&
        (finalText === undefined ? ["info", "async", "blocking"].includes(r.priority) : containsFinal(r, finalText)))
    }

    async function check(sessionID: string, recovery?: Handoff) {
      const current = async () => {
        if (boundary.lifetime.signal.aborted) return
        const session = await run(ctx.session.get({ sessionID: Session.ID.make(sessionID) }))
        if (session.location.directory !== ctx.location.directory) return
        const messages = await run(ctx.session.context({ sessionID: Session.ID.make(sessionID) }))
        const turn = completedTurn(Schema.encodeSync(Session.Info)(session), messages.map(m => Schema.encodeSync(SessionMessage.Info)(m)))
        return recovery && !recoverableTurn(turn, recovery) ? undefined : turn
      }
      await inspect({
        current,
        read: async id => {
          const value = await run(ctx.storage.get(key(sessionID, id)))
          return value === undefined ? undefined : handoffRecord.parse(value)
        },
        write: item => run(ctx.storage.set(key(sessionID, item.turnID), item)),
        async classify(finalText) {
          const catalog = await run(ctx.model.list())
          if (!catalog.data.some(m => m.providerID === model.providerID && m.id === model.id))
            throw new GuardFailure(`exact model unavailable: ${model.providerID}/${model.id}`)
          try {
            return (await classify({ finalText }, async prompt =>
              (await run(ctx.experimental.generate.text({ model, prompt }))).text)).label
          } catch { throw new GuardFailure(`classification unavailable: ${model.providerID}/${model.id}`) }
        },
        async evidence(turn: Turn, item: Handoff) {
          const strict = item.kind === "final"
          const missing: ReplyRef[] = []
          for (const ref of item.replies) {
            const rows = await history(ref.threadID)
            const receipt = rows.find(r => r.sessionID === sessionID && r.activity?.type === "reply" && r.activity.reply.id === ref.replyID)
            if (!receipt || receipt.activity?.type !== "reply") throw new GuardFailure("inbox reply identity could not be verified")
            const since = Math.max(receipt.activity.reply.at, item.since)
            const posted = progress(rows.filter(r => r.messageID !== receipt.messageID), sessionID, since, strict ? turn.finalText : undefined)
            if (posted) item.evidence = posted.priority === "info" ? "same-thread update posted" : "same-thread question posted; result not confirmed"
            if (!posted) missing.push(ref)
          }
          const requests = item.replies.length ? [] : await pages(cursor => run(inbox.list({ cursor, disposition: "all" })))
          if (missing.length && item.evidence?.startsWith("same-thread")) item.evidence = "some delivered replies still lack same-thread updates"
          if (strict) return { coveredAsk: requests.some(r => r.sessionID === sessionID &&
            r.createdAt >= item.since && containsFinal(r, turn.finalText)), missing }
          const final = normalize(turn.finalText)
          const coveredAsk = turn.nativeQuestion || requests.some(r => r.sessionID === sessionID && (
            // The same final message was already captured, in any turn.
            (r.card?.kind === "question" || r.card?.kind === "fyi") && r.card.origin === "capture" && normalize(r.card.brief) === final ||
            (r.priority === "async" || r.priority === "blocking") &&
            (r.createdAt >= item.since || (r.disposition === "open" && final.includes(normalize(r.body))))))
          return { coveredAsk, missing }
        },
        async publish(item, missing, turn) {
          const threads = item.kind === "result" || (item.kind === "final" && item.replies.length)
            ? [...new Set(missing.map(r => r.threadID))] : [undefined]
          if (!threads.length) return
          const original = (await run(ctx.session.context({ sessionID: Session.ID.make(sessionID) }))).find(m => m.id === item.turnID)
          if (original?.type !== "assistant") throw new GuardFailure("original message unavailable")
          const text = original.content.filter(c => c.type === "text").map(c => c.text).join("\n").trim()
          if (!text || classifierText(text) === undefined) throw new GuardFailure("original message withheld")
          const capture = capturePublication(text, item.kind === "final" ? "result" : item.kind ?? "ask")
          for (const threadID of threads) {
            const observed = await current()
            if (observed?.id !== turn.id || observed.stopped)
              throw new GuardFailure("session changed before capture publication")
            const requestID = captureRequestID(item.turnID, threadID, item.kind === "final" ? "final" : "ask")
            await run(inbox.publish({ sessionID, threadID, requestID, ...capture }))
          }
        },
      }, allFinals)
    }

    const lanes = new Map<string, Promise<void>>()
    function schedule(sid: string, recovery?: Handoff) {
      const previous = lanes.get(sid) ?? Promise.resolve()
      const task = boundary.track(async () => {
        await previous
        if (!boundary.lifetime.signal.aborted) await check(sid, recovery)
      }).catch(() => { if (!boundary.lifetime.signal.aborted) console.error("idle-handoff: session observation unavailable") })
      lanes.set(sid, task)
      void task.then(() => { if (lanes.get(sid) === task) lanes.delete(sid) })
    }
    yield* ctx.event.subscribe({ types: ["session.idle", "session.execution.succeeded"] }).pipe(
      Stream.runForEach(event => Effect.sync(() => {
        if (!event.location || event.location.directory === ctx.location.directory) schedule(event.data.sessionID)
      })),
      Effect.catch(() => Effect.logWarning("idle-handoff: event subscription unavailable")),
      Effect.forkScoped,
    )

    async function clearSuperseded() {
      let after: string | undefined
      do {
        const batch = await run(ctx.storage.scan({ prefix: `${prefix}notice/`, after, limit: 50 }))
        for (const entry of batch.entries) {
          const n = entry.value as { directory: string; threadID: string; sessionID: string; turnID: string; messageID: string; since: number }
          if (n.directory !== ctx.location.directory) continue
          const rows = await history(n.threadID)
          const posted = progress(rows, n.sessionID, n.since)
          if (!posted) continue
          const recordKey = key(n.sessionID, n.turnID)
          const record = handoffRecord.parse(await run(ctx.storage.get(recordKey)))
          record.evidence = posted.priority === "info" ? "same-thread update posted" : "same-thread question posted; result not confirmed"
          if (new Set(record.replies.map(r => r.threadID)).size === 1) record.state = "resolved"
          await run(ctx.storage.set(recordKey, record))
          await run(ctx.storage.remove(entry.key))
        }
        after = batch.next
      } while (after && !boundary.lifetime.signal.aborted)
    }
    const maintain = () => boundary.effect(() => clearSuperseded()).pipe(
      Effect.catch(() => Effect.logWarning("idle-handoff: pending notice reconciliation unavailable")),
    )
    yield* inbox.events.subscribe("changed").pipe(Stream.runForEach(maintain),
      Effect.catch(() => Effect.logWarning("idle-handoff: inbox subscription unavailable")), Effect.forkScoped)
    // Only records created by this integrated module are recovered. No history
    // enumeration, old-plugin storage import, or unrelated-session backfill.
    yield* boundary.effect(async () => {
      await clearSuperseded()
      let after: string | undefined
      do {
        const batch = await run(ctx.storage.scan({ prefix: `${prefix}turn/`, after, limit: 50 }))
        for (const entry of batch.entries) {
          const item = handoffRecord.parse(entry.value)
          if (["checking", "publish-pending", "unavailable"].includes(item.state)) schedule(item.sessionID, item)
        }
        after = batch.next
      } while (after && !boundary.lifetime.signal.aborted)
    }).pipe(Effect.catch(() => Effect.logWarning("idle-handoff: recovery scan unavailable")), Effect.forkScoped)
  })
}

/** Recovery owns this exact observation, never an unseen newer user turn. */
export function recoverableTurn(turn: Turn | undefined, item: Handoff) {
  return !!turn && turn.sessionID === item.sessionID && turn.id === item.turnID
}
