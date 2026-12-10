import { isDeepStrictEqual } from "node:util"
import { Cause, Effect, Semaphore, Stream } from "effect"
import { validateCard, type Card } from "./cards"
import { isLegacyReplyNotice } from "../idle/notices"
import { imageMetadata } from "../replies/images"
import { isQuestionBundle } from "../forms/bundle"
import type { SettlementBinding } from "./model"
import type { bindReview, reviewEnded } from "../review/registry"
import { priorities, publicationID, publicMessage, replyDisplay, replyPreview, type Attribution, type ChecklistStepChange, type HistoryRow, type List, type MessageRecord, type Page, type Patch, type Publish, type RecordStore, type Row } from "./model"

const queueKey = Symbol.for("opencode-async-inbox/mutation-semaphore/v2")
const queues = globalThis as typeof globalThis & { [queueKey]?: Semaphore.Semaphore }
export const messageMutations = queues[queueKey] ??= Semaphore.makeUnsafe(1)
export const promiseEffect = <A>(run: (signal: AbortSignal) => Promise<A>) =>
  Effect.tryPromise({ try: run, catch: error => error })
// Promise callers receive the original failure, rather than a FiberFailure wrapper.
export async function runInboxEffect<A, E>(effect: Effect.Effect<A, E>): Promise<A> {
  const exit = await Effect.runPromiseExit(effect)
  if (exit._tag === "Failure") throw Cause.squash(exit.cause)
  return exit.value
}
export const recordsEffect = (store: RecordStore) =>
  Stream.fromAsyncIterable({ [Symbol.asyncIterator]: () => store.all()[Symbol.asyncIterator]() }, error => error)
type SortKey = [number, number, string]
export type AttributionLookup = ((sid: string) => Promise<Attribution>) & {
  batch?: (sids: string[]) => Promise<Map<string, Attribution>>
}
function compare(a: SortKey, b: SortKey) {
  return a[0] - b[0] || a[1] - b[1] || a[2].localeCompare(b[2])
}
function paginate<T>(items: T[], key: (r: T) => SortKey, query: string, limit = 30, cursor?: string): Page<T> {
  if (!Number.isInteger(limit) || limit < 1 || limit > 100) throw Error("Invalid page size")
  let after: SortKey | undefined
  if (cursor) {
    const [scope, k] = JSON.parse(Buffer.from(cursor, "base64url").toString())
    if (scope !== query || !Array.isArray(k) || k.length !== 3 || !Number.isFinite(k[0]) || !Number.isFinite(k[1]) || typeof k[2] !== "string") throw Error("Invalid page cursor")
    after = k as SortKey
  }
  const sorted = items.filter(r => !after || compare(key(r), after) > 0).sort((a,b) => compare(key(a), key(b)))
  const page = sorted.slice(0, limit)
  return sorted.length > limit ? { items: page, next: Buffer.from(JSON.stringify([query, key(page[limit - 1])])).toString("base64url") } : { items: page }
}

type ChecklistSteps = Extract<Card, { kind: "checklist" }>["steps"]

// List changes by position (old for removals, new otherwise), with removals first on ties.
function compareStepChanges(a: ChecklistStepChange, b: ChecklistStepChange) {
  return a.index - b.index || Number(b.kind === "removed") - Number(a.kind === "removed")
}

function checklistChanges(before: ChecklistSteps, after: ChecklistSteps): ChecklistStepChange[] {
  const oldLabels = new Map(before.map(step => [step.id, step.label]))
  const newIDs = new Set(after.map(step => step.id))
  const changes: ChecklistStepChange[] = []
  for (const [i, step] of after.entries()) {
    const from = oldLabels.get(step.id)
    if (from === undefined) changes.push({ kind: "added", index: i + 1, label: step.label })
    else if (from !== step.label) changes.push({ kind: "renamed", index: i + 1, from, to: step.label })
  }
  for (const [i, step] of before.entries()) {
    if (!newIDs.has(step.id)) changes.push({ kind: "removed", index: i + 1, label: step.label })
  }
  return changes.sort(compareStepChanges)
}

export class Inbox {
  constructor(readonly store: RecordStore, readonly attribution: AttributionLookup, readonly invalidate: (id: string) => Promise<void> = async () => {},
    readonly reviews?: {bindReview: typeof bindReview; reviewEnded: typeof reviewEnded}) {}

  publish(sessionID: string, input: Publish) {
    return runInboxEffect(this.publishEffect(sessionID, input))
  }
  publishEffect(sessionID: string, input: Publish, providerStop?: MessageRecord["providerStop"],
    bindSettlement?: (messageID: string) => Promise<SettlementBinding>) {
    return Effect.gen({ self: this }, function*() {
      if (!input.body.trim() || !input.requestID.trim() || !priorities.includes(input.priority)) return yield* Effect.fail(Error("Invalid publication"))
      yield* Effect.try({ try: () => validateCard(input.card, input.priority, input.body), catch: error => error })
      const messageID = publicationID(sessionID, input.requestID)
      const persist = Effect.gen({ self: this }, function*() {
        const saved = yield* promiseEffect(() => this.store.get(messageID))
        if (saved) {
          const p = saved.publication
          if (Boolean(saved.projectSettlement) !== Boolean(bindSettlement) || input.body !== p.body ||
              input.priority !== p.priority || input.threadID !== p.threadID || !isDeepStrictEqual(input.card, p.card))
            return yield* Effect.fail(Error("Publication request ID already used for different content"))
          return publicMessage(saved)
        }
        // The first message is the thread anchor; permission checks need only one KV read.
        let createdAt = Date.now()
        if (input.threadID) {
          const anchor = yield* promiseEffect(() => this.store.get(input.threadID!))
          if (!anchor || anchor.sessionID !== sessionID || anchor.threadID !== anchor.messageID) return yield* Effect.fail(Error("Unknown thread for this session"))
          // A fast result can arrive in the same millisecond as the human answer.
          // Keep continuation ordering causal, including after a service restart.
          yield* Stream.runForEach(recordsEffect(this.store), prior => Effect.sync(() => {
            if (prior.threadID !== input.threadID) return
            createdAt = Math.max(createdAt, prior.createdAt + 1, (prior.receipt?.at ?? 0) + 1,
              (prior.checklistStepEdits?.at(-1)?.at ?? 0) + 1)
            for (const reply of prior.replies ?? []) createdAt = Math.max(createdAt, reply.at + 1)
          }))
        }
        const record: MessageRecord = { messageID, threadID: input.threadID ?? messageID, sessionID, body: input.body, priority: input.priority, ...(input.card ? { card: input.card } : {}), ...(providerStop ? { providerStop } : {}), publication: input, revision: 1, disposition: "open", createdAt }
        if (bindSettlement) record.projectSettlement = yield* promiseEffect(() => bindSettlement(messageID))
        if (input.card?.kind === "review" && this.reviews) {
          const url = input.card.url
          const run = yield* promiseEffect(() => this.reviews!.bindReview(url)).pipe(Effect.catch(() => Effect.succeed(undefined)))
          if (run) record.reviewRun = run
        }
        yield* promiseEffect(() => this.store.set(record))
        return publicMessage(record)
      })
      const result = yield* messageMutations.withPermit(Effect.uninterruptible(persist))
      yield* this.changed(messageID)
      return result
    })
  }

  // The synchronous callback sees the latest value under the process-wide semaphore.
  // Set next only for an actual write. Delivery/network I/O belongs after this promise resolves.
  mutate<T>(id: string, apply: (current: MessageRecord) => { next?: MessageRecord; result: T }): Promise<T> {
    return runInboxEffect(this.mutateEffect(id, apply))
  }
  mutateEffect<T>(id: string, apply: (current: MessageRecord) => { next?: MessageRecord; result: T }) {
    return Effect.gen({ self: this }, function*() {
      const persist = Effect.gen({ self: this }, function*() {
        const current = yield* promiseEffect(() => this.store.get(id))
        if (!current) return yield* Effect.fail(Error("Unknown message"))
        const change = yield* Effect.try({ try: () => apply(current), catch: error => error })
        if (change.next) {
          if (change.next.messageID !== id || change.next.sessionID !== current.sessionID || change.next.threadID !== current.threadID) return yield* Effect.fail(Error("Cannot change message identity"))
          yield* promiseEffect(() => this.store.set(change.next!))
        }
        return change
      })
      const change = yield* messageMutations.withPermit(Effect.uninterruptible(persist))
      if (change.next) yield* this.changed(id)
      return change.result
    })
  }
  private changed(id: string) {
    // A missed invalidation cannot turn a durable write into a failed operation.
    return promiseEffect(() => this.invalidate(id)).pipe(Effect.catch(() => Effect.void))
  }
  async update(sid: string, id: string, patch: Patch) {
    const newRun = patch.card?.kind === "review" ? await this.reviews?.bindReview(patch.card.url).catch(() => undefined) : undefined
    return this.mutate(id, r => {
      if (r.sessionID !== sid) throw Error("Not owned by this session")
      if (r.disposition !== "open") throw Error("Message is no longer open")
      if (r.projectSettlement && (patch.disposition !== "expired" || patch.body !== undefined ||
          patch.card !== undefined || patch.priority !== undefined))
        throw Error("Withdraw this project decision and publish a fresh one to change it")
      if (patch.expectedRevision !== undefined && patch.expectedRevision !== r.revision) throw Error("Revision mismatch")
      if (patch.body !== undefined && !patch.body.trim()) throw Error("Empty body")
      if (patch.body === undefined && patch.priority === undefined && patch.disposition === undefined && patch.card === undefined) throw Error("Empty patch")
      const next = { ...r, body: patch.body ?? r.body, priority: patch.priority ?? r.priority, disposition: patch.disposition ?? r.disposition, revision: r.revision + 1, ...(patch.card ? { card: patch.card } : {}) }
      validateCard(next.card, next.priority, next.body)
      if (isQuestionBundle(r.card) !== isQuestionBundle(next.card))
        throw Error("Publish a new card to switch to or from a question bundle")
      if (isQuestionBundle(r.card) && r.replies?.some(reply => reply.questionSend && reply.status !== "undeliverable") &&
          (!isQuestionBundle(next.card) || !isDeepStrictEqual(r.card.questions, next.card.questions)))
        throw Error("Questions with submitted answers cannot be replaced; publish a new card")
      if (r.card?.kind === "checklist" && patch.card?.kind === "checklist" &&
          !isDeepStrictEqual(r.card.steps, patch.card.steps)) {
        const edits = r.checklistStepEdits ?? []
        const at = Math.max(Date.now(), r.createdAt, edits.at(-1)?.at ?? 0)
        const changes = checklistChanges(r.card.steps, patch.card.steps)
        next.checklistStepEdits = [...edits, { at, revision: next.revision, changes }]
      }
      if (patch.card && (patch.card.kind !== "review" || r.card?.kind !== "review" || patch.card.url !== r.card.url)) {
        delete next.reviewRun
        if (newRun) next.reviewRun = newRun
      }
      if (patch.card && next.checklistProgress) {
        const ids = new Set(patch.card.kind === "checklist" ? patch.card.steps.map(step => step.id) : [])
        next.checklistProgress = next.checklistProgress.filter(step => ids.has(step.id))
        if (!next.checklistProgress.length) delete next.checklistProgress
      }
      return { next, result: publicMessage(next) }
    })
  }
  async reconcileReview(record: MessageRecord) {
    const reviews = this.reviews
    if (!reviews || record.disposition !== "open" || record.card?.kind !== "review") return
    const url = record.card.url
    const run = record.reviewRun ?? await reviews.bindReview(url)
    if (!run) return
    // A legacy URL alone must not adopt a newer process which reused its port.
    if (!record.reviewRun && run.startedAt > record.createdAt) return
    const ended = await reviews.reviewEnded(run)
    if (!ended && record.reviewRun) return
    await this.mutate(record.messageID, current => {
      if (current.revision !== record.revision || current.disposition !== "open" ||
          current.card?.kind !== "review" || current.card.url !== url) return { result: undefined }
      return { next: ended ? {...current, reviewRun:run, disposition:"expired", revision:current.revision + 1}
        : {...current, reviewRun:run}, result: undefined }
    })
  }
  private rows(records: MessageRecord[]) {
    return Effect.gen({ self: this }, function*() {
      if (!records.length) return []
      const ids = [...new Set(records.map(r => r.sessionID))]
      const owners = this.attribution.batch
        ? yield* promiseEffect(() => this.attribution.batch!(ids))
        : new Map(yield* Effect.forEach(ids, id =>
          promiseEffect(() => this.attribution(id)).pipe(Effect.map(owner => [id, owner] as const)),
        { concurrency: 6 }))
      return records.map(r => {
        const owner = owners.get(r.sessionID)
        if (!owner) throw Error("Missing page attribution")
        return { ...publicMessage(r), ...owner, ...(r.replies?.length ? {replyPreview: replyPreview(r)} : {}) }
      })
    })
  }
  list(input: List = {}) {
    return runInboxEffect(Effect.gen({ self: this }, function*() {
      const records: MessageRecord[] = []
      yield* Stream.runForEach(recordsEffect(this.store), r => Effect.sync(() => {
        if (isLegacyReplyNotice(r)) return
        if ((input.disposition === "all" || r.disposition === (input.disposition ?? "open")) && (!input.priority || input.priority === r.priority)) records.push(r)
      }))
      const key = (r: Pick<Row, "priority" | "createdAt" | "messageID">): SortKey =>
        [priorities.indexOf(r.priority), r.priority === "info" ? -r.createdAt : r.createdAt, r.messageID]
      const scope = JSON.stringify(["list", input.priority, input.disposition, input.project])
      // Membership affects selection only for project-filtered queries.
      if (input.project) {
        const rows = yield* this.rows(records)
        return paginate<Row>(rows.filter(r => r.projects.some(p => p.path === input.project)), key, scope, input.limit, input.cursor)
      }
      const page = paginate<MessageRecord>(records, key, scope, input.limit, input.cursor)
      return { ...page, items: yield* this.rows(page.items) }
    }))
  }
  history(threadID: string, limit?: number, cursor?: string, owner?: string) {
    return runInboxEffect(Effect.gen({ self: this }, function*() {
      const anchor = yield* promiseEffect(() => this.store.get(threadID))
      if (!anchor || anchor.threadID !== threadID || (owner !== undefined && owner !== anchor.sessionID)) return yield* Effect.fail(Error("Unknown thread for this session"))
      const attribution = yield* promiseEffect(() => this.attribution(anchor.sessionID))
      const rows: HistoryRow[] = []
      yield* Stream.runForEach(recordsEffect(this.store), r => Effect.sync(() => {
        if (r.threadID !== threadID || isLegacyReplyNotice(r)) return
        const row = { ...publicMessage(r), ...attribution }
        rows.push(row)
        for (const saved of r.replies ?? []) {
          const { delivery: _privateEnvelope, checklistSend: _checklistSend, questionSend: _questionSend, images, ...reply } = saved
          rows.push({ ...row, createdAt: Math.max(reply.at, row.createdAt), activity: { type: "reply",
            reply: { ...reply, ...replyDisplay(saved), ...(images?.length ? { images: images.map(imageMetadata) } : {}) } } })
        }
        if (r.receipt) rows.push({ ...row, createdAt: Math.max(r.receipt.at, row.createdAt), activity: { type: "receipt", receipt: r.receipt } })
        for (const edit of r.checklistStepEdits ?? []) {
          rows.push({ ...row, createdAt: edit.at, activity: { type: "checklist_steps_updated", ...edit,
            ...(edit.changes && { changes: edit.changes.toSorted(compareStepChanges) }) } })
        }
      }))
      return paginate(rows, r => r.activity?.type === "checklist_steps_updated"
        ? [r.createdAt, 2, `${r.messageID}:${String(r.activity.revision).padStart(16, "0")}`]
        : [r.createdAt, r.activity ? 1 : 0, r.activity?.type === "reply" ? r.activity.reply.id : r.messageID], threadID, limit, cursor)
    }))
  }
}
