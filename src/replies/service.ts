import { randomUUID } from "node:crypto"
import { isDeepStrictEqual } from "node:util"
import { Effect, Semaphore, Stream, type Fiber } from "effect"
import { checklistFingerprint, checklistProgress, checklistSummary, editProgress } from "../checklist/progress"
import { ChecklistChanged, type ChecklistSend, type StepEdit } from "../checklist/schema"
import { promiseEffect, recordsEffect, runInboxEffect, type Inbox } from "../inbox/application"
import type { Delivery, Draft, MessageRecord, Receipt, Reply, ReplyKind, SavedReply } from "../inbox/model"
import { orderedReplyText } from "./images"
import { providerStopAction } from "../idle/provider-stop"
import { bundleSend, isQuestionBundle, questionBundle, QuestionBundleRejected, type BundleSend } from "../forms/bundle"

export type Admit = (delivery: Delivery, signal: AbortSignal) => Promise<Reply["status"]>
const deliveryKey = Symbol.for("opencode-async-inbox/delivery-semaphore/v2")
const deliveryState = globalThis as typeof globalThis & { [deliveryKey]?: Semaphore.Semaphore }
const deliveries = deliveryState[deliveryKey] ??= Semaphore.makeUnsafe(1)
function aborted(signal: AbortSignal) {
  return Effect.callback<void>(resume => {
    if (signal.aborted) { resume(Effect.void); return }
    const stop = () => resume(Effect.void)
    signal.addEventListener("abort", stop, { once: true })
    return Effect.sync(() => signal.removeEventListener("abort", stop))
  })
}
function answerable(r: MessageRecord, kind: ReplyKind) {
  if (r.disposition === "expired") throw Error("Message expired")
  if (kind === "answer" && (r.disposition !== "open" || !["blocking", "async"].includes(r.priority)))
    throw Error("Message is not an open question")
}
function withoutDraft(r: MessageRecord, author: string) {
  const drafts = { ...r.privateDrafts }
  delete drafts[author]
  return drafts
}

function reopenFailedAnswer(next: MessageRecord, failed: SavedReply) {
  const cardKind = next.card?.kind
  if (failed.kind !== "answer" || next.disposition !== "answered" || next.revision !== failed.revision || next.providerStop?.phase === "retired" ||
      next.body !== failed.wording || (next.priority !== "blocking" && next.priority !== "async") ||
      (cardKind !== undefined && cardKind !== "question" && cardKind !== "decision") ||
      next.replies?.findLast(reply => reply.kind === "answer")?.id !== failed.id) return

  // Keep the publication revision: its read/archive/snooze entries still apply.
  next.disposition = "open"
  const { author, kind, text, choice, images } = failed
  if (next.privateDrafts?.[author]) return
  const draft: Draft = { kind, text, requestID: randomUUID(),
    ...(choice !== undefined ? { choice } : {}), ...(images !== undefined ? { images } : {}) }
  next.privateDrafts = { ...next.privateDrafts, [author]: draft }
}

export class Replies {
  constructor(
    readonly inbox: Inbox,
    readonly admit: Admit,
  ) {}
  draft(id: string, author: string) {
    return this.inbox.mutate(id, (r) => ({ result: r.privateDrafts?.[author] ?? null }))
  }
  save(id: string, author: string, draft: Draft) {
    return this.inbox.mutate(id, (r) => {
      orderedReplyText(draft.text, draft.images)
      // If the previous submit succeeded but its response was lost, don't resurrect it.
      if (r.replies?.some((v) => v.author === author && v.requestID === draft.requestID))
        return { result: null }
      return { next: { ...r, privateDrafts: { ...r.privateDrafts, [author]: draft } }, result: null }
    })
  }
  discard(id: string, author: string) {
    return this.inbox.mutate(id, (r) => ({
      next: { ...r, privateDrafts: withoutDraft(r, author) },
      result: null,
    }))
  }
  acknowledge(id: string, author: string) {
    return this.inbox.mutate<Receipt>(id, (r) => {
      if (r.receipt) return { result: r.receipt }
      if (r.priority !== "ack" || r.disposition !== "open")
        throw Error("Message is not awaiting acknowledgment")
      const receipt = { at: Date.now(), author }
      return { next: { ...r, receipt, disposition: "acknowledged" }, result: receipt }
    })
  }
  getChecklist(id: string) {
    return this.inbox.mutate(id, r => {
      const {steps} = checklistProgress(r)
      const last = r.replies?.findLast(reply => reply.kind === "followup" &&
        (reply.checklistSend || reply.delivery.metadata.checklistProgressText !== undefined))
      const lastProgressFingerprint = last?.checklistSend?.fingerprint ??
        (last?.text === checklistSummary(steps, "progress", last?.delivery.metadata.checklistProgressText)
          ? checklistFingerprint(steps) : undefined)
      return { result: { steps, revision:r.revision, ...(lastProgressFingerprint ? {lastProgressFingerprint} : {}) } }
    })
  }
  setChecklistStep(id: string, stepID: string, patch: StepEdit) {
    return this.inbox.mutate(id, r => editProgress(r, stepID, patch))
  }
  sendChecklist(id: string, author: string, input: ChecklistSend, signal: AbortSignal) {
    if (input.requestID.startsWith("checklist:")) return Promise.reject(Error("Reserved checklist request ID"))
    const kind = input.expect === "final" ? "answer" : "followup"
    const text = input.text ?? ""
    return runInboxEffect(this.submitAtomicEffect(id, author, signal, input.requestID, r => {
      if (r.revision !== input.revision || r.disposition !== "open") throw new ChecklistChanged()
      const {steps} = checklistProgress(r)
      const allResolved = steps.length > 0 && steps.every(step => step.state !== "open")
      if (allResolved !== (input.expect === "final")) throw new ChecklistChanged()
      return {
        kind, text:checklistSummary(steps,input.expect,text), requestID:input.requestID,
        checklistSend: {text, ...(kind === "followup" ? {fingerprint:checklistFingerprint(steps)} : {})},
      }
    }, previous => {
      const savedText = previous.checklistSend?.text ??
        (kind === "followup" ? previous.delivery.metadata.checklistProgressText : undefined)
      return savedText === text && previous.kind === kind && previous.revision === input.revision
    }))
  }
  getQuestions(id: string) {
    return this.inbox.mutate(id, record => ({ result: questionBundle(record) }))
  }
  sendQuestions(id: string, author: string, input: Omit<BundleSend, "messageID">, signal: AbortSignal) {
    const parsed = bundleSend.parse({ ...input, messageID: id })
    const answers = [...parsed.answers].sort((a, b) => a.key < b.key ? -1 : a.key > b.key ? 1 : 0)
    if (parsed.requestID.startsWith("checklist:")) throw new QuestionBundleRejected("Reserved reply request ID")
    return runInboxEffect(this.submitAtomicEffect(id, author, signal, parsed.requestID, r => {
      if (!isQuestionBundle(r.card) || r.revision !== parsed.revision || r.disposition !== "open")
        throw new QuestionBundleRejected("The question card changed before Send")
      const current = questionBundle(r)
      if (current.answers.some(answer => answer.status === "pending"))
        throw new QuestionBundleRejected("The previous answers are still queued")
      const settled = new Set(current.answers.filter(answer => answer.status === "admitted").map(answer => answer.key))
      const questions = new Map(r.card.questions.map(question => [question.key, question]))
      for (const answer of answers) {
        const question = questions.get(answer.key)
        if (!question || settled.has(answer.key) ||
            (!answer.custom && !question.options?.some(option => option.value === answer.value)))
          throw new QuestionBundleRejected("An answer is unavailable or has already been submitted")
        settled.add(answer.key)
      }
      const remaining = r.card.questions.filter(question => question.required !== false && !settled.has(question.key))
      const submitted = new Map(answers.map(answer => [answer.key, answer]))
      const entries = r.card.questions.flatMap(question => {
        const answer = submitted.get(question.key)
        if (!answer) return []
        const selected = answer.custom ? undefined : question.options?.find(option => option.value === answer.value)
        return [{ key: answer.key, question: question.title, answer: selected?.label ?? answer.value,
          ...(selected ? { option: selected.value } : {}) }]
      })
      const deliveryText = JSON.stringify({
        status: remaining.length ? "partial" : "complete",
        answers: entries,
        remaining: remaining.map(question => question.key),
      })
      const text = entries.map(entry => `${entry.question}: ${entry.answer}`).join("\n\n")
      return { kind: remaining.length ? "followup" : "answer", text, deliveryText, requestID: parsed.requestID, questionSend: answers }
    }, previous => previous.revision === parsed.revision && isDeepStrictEqual(previous.questionSend, answers)))
  }
  submit(id: string, author: string, input: Draft, signal: AbortSignal): Promise<Reply> {
    return runInboxEffect(this.submitEffect(id, author, input, signal))
  }
  submitEffect(id: string, author: string, input: Draft, signal: AbortSignal) {
    return Effect.suspend(() => {
      if (input.requestID.startsWith("checklist:")) return Effect.fail(Error("Reserved checklist request ID"))
      return this.submitAtomicEffect(id, author, signal, input.requestID, r => {
        if (r.card?.kind === "checklist" && input.kind === "answer") throw Error("Use Send on the checklist to send its result")
        if (isQuestionBundle(r.card) && input.kind === "answer") throw Error("Use Send on the question bundle to send its answers")
        return input
      }, previous => !previous.questionSend && !previous.checklistSend && previous.delivery.metadata.checklistProgressText === undefined &&
        previous.text === input.text && previous.kind === input.kind && previous.choice === input.choice &&
        isDeepStrictEqual(previous.images ?? [], input.images ?? []))
    })
  }
  private submitAtomicEffect(id: string, author: string, signal: AbortSignal, requestID: string,
    prepare: (record: MessageRecord) => Draft & Pick<SavedReply, "checklistSend" | "questionSend"> & { deliveryText?: string },
    matches: (previous: SavedReply) => boolean) {
    return Effect.gen({ self: this }, function*() {
      const saved = yield* this.inbox.mutateEffect<SavedReply>(id, (r) => {
        const previous = r.replies?.find((v) => v.author === author && v.requestID === requestID)
        if (previous) {
          if (!matches(previous)) throw Error("Reply request ID already used for different content")
          return { result: previous }
        }
        const { deliveryText, ...input } = prepare(r)
        const replyText = deliveryText ?? orderedReplyText(input.text, input.images)
        if ((!input.text.trim() && !input.choice?.trim() && !input.images?.length) || !input.requestID.trim()) throw Error("Choose an option, attach an image or enter a reply; a request ID is required")
        if (input.choice !== undefined && input.kind !== "answer") throw Error("Only answers can include a decision choice")
        answerable(r, input.kind)
        const replyID = "msg_" + randomUUID().replaceAll("-", "")
        const providerStop = input.checklistSend || input.questionSend ? undefined : providerStopAction(r, input)
        const delivery: Delivery = {
          endpoint: input.images?.length ? "prompt" : "synthetic",
          ...(input.images?.length ? { images: input.images } : {}),
          sessionID: r.sessionID,
          id: replyID,
          delivery: "queue",
          ...(providerStop ? { providerStop } : {}),
          text: `Human ${input.kind === "answer" ? "answer" : "follow-up"} to inbox message ${id}:\n${r.body}\n\n${input.choice === undefined ? replyText : JSON.stringify({ choice: input.choice, answer: replyText })}`,
          description: "Human inbox reply",
          metadata: { source: "opencode-async-inbox", threadID: r.threadID, messageID: id, replyID },
        }
        const reply: SavedReply = {
          ...input,
          id: replyID,
          author,
          at: Date.now(),
          wording: r.body,
          revision: r.revision,
          status: "pending",
          delivery,
        }
        const draft = r.privateDrafts?.[author]
        const next = {
          ...r,
          replies: [...(r.replies ?? []), reply],
          disposition: input.kind === "answer" && !input.questionSend ? ("answered" as const) : r.disposition,
        }
        if (draft?.requestID === input.requestID) next.privateDrafts = withoutDraft(r, author)
        return { next, result: reply }
      })
      const { delivery: _, checklistSend: _checklistSend, questionSend: _questionSend, ...reply } = yield* this.deliver(id, saved, signal)
      return reply
    })
  }
  private deliver(id: string, reply: SavedReply, signal: AbortSignal) {
    return Effect.suspend(() => {
      if (reply.status !== "pending" || signal.aborted) return Effect.succeed(reply)
      const attempt = Effect.gen({ self: this }, function*() {
        // Another submit or recovery may have delivered the snapshot while we waited.
        const current = yield* this.inbox.mutateEffect(id, r => ({
          result: r.replies?.find(v => v.id === reply.id),
        }))
        if (!current) return yield* Effect.fail(Error("Saved reply disappeared"))
        if (current.status !== "pending") return current
        const status = yield* promiseEffect(interruption =>
          this.admit(current.delivery, AbortSignal.any([signal, interruption])),
        ).pipe(Effect.catch(() => Effect.succeed("pending" as const)))
        if (status === "pending") return current
        const deliveredAt = status === "admitted" ? Math.max(Date.now(), current.at) : undefined
        return yield* this.inbox.mutateEffect(id, (r) => {
          const target = r.replies?.find((v) => v.id === reply.id)
          if (!target) throw Error("Saved reply disappeared")
          if (target.status !== "pending") return { result: target }
          const confirmed = { ...target, status,
            ...(deliveredAt !== undefined ? { deliveredAt } : {}) }
          const next = { ...r, replies: r.replies!.map((v) => v.id === reply.id ? confirmed : v) }
          if (target.questionSend) {
            if (status === "admitted" && target.kind === "answer" && next.disposition === "open")
              next.disposition = "answered"
          } else if (status === "undeliverable") reopenFailedAnswer(next, confirmed)
          return { next, result: confirmed }
        })
      })
      const cancelled = aborted(signal).pipe(Effect.as(reply))
      return Effect.raceFirst(deliveries.withPermit(attempt), cancelled)
    })
  }
  recover(signal: AbortSignal) {
    return runInboxEffect(this.recoverEffect(signal))
  }
  recoverEffect(signal: AbortSignal) {
    return Effect.suspend(() => {
      if (signal.aborted) return Effect.void
      const scan = Stream.runForEach(recordsEffect(this.inbox.store), record => Effect.gen({self:this}, function*() {
        if (record.disposition === "open" && record.card?.kind === "review")
          yield* promiseEffect(() => this.inbox.reconcileReview(record)).pipe(Effect.catch(() => Effect.void))
        yield* Effect.forEach(record.replies ?? [], reply =>
          reply.status === "pending" ? this.deliver(record.messageID, reply, signal) : Effect.void,
          { discard: true })
      }))
      return Effect.raceFirst(scan, aborted(signal))
    })
  }
}

// Each location registers a lease. Only one scans the shared KV; hot unload hands
// the next scan to a remaining location and aborts work using the old context.
type Lease = { replies: Replies; lifetime: AbortController }
const registryKey = Symbol.for("opencode-async-inbox/recovery/v2")
const globalRegistry = globalThis as typeof globalThis & {
  [registryKey]?: { leases: Set<Lease>; active?: { lease: Lease; fiber: Fiber.Fiber<never, never> } }
}
export function startRecovery(replies: Replies, lifetime: AbortController) {
  const registry = (globalRegistry[registryKey] ??= { leases: new Set() })
  const lease = { replies, lifetime }
  function start() {
    if (registry.active) return
    const first: Lease | undefined = registry.leases.values().next().value
    if (!first) return
    const loop = Effect.gen(function*() {
      while (true) {
        yield* first.replies.recoverEffect(first.lifetime.signal).pipe(Effect.catchCause(() => Effect.void))
        yield* Effect.sleep("15 seconds")
      }
    })
    const worker = Effect.scoped(Effect.gen(function*() {
      yield* Effect.forkScoped(loop)
      return yield* Effect.never
    }))
    const fiber = Effect.runFork(worker, { signal: first.lifetime.signal })
    registry.active = { lease: first, fiber }
    fiber.addObserver(() => {
      registry.active = undefined
      start()
    })
  }
  const remove = () => {
    registry.leases.delete(lease)
    lifetime.signal.removeEventListener("abort", remove)
    start()
  }
  if (!lifetime.signal.aborted) {
    registry.leases.add(lease)
    lifetime.signal.addEventListener("abort", remove, { once: true })
    start()
  }
  return () => { lifetime.abort(); remove() }
}
