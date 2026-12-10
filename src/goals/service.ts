import { createHash } from "node:crypto"
import { Effect, Schedule, Semaphore } from "effect"
import { Goal } from "@opencode/schema/goal"
import type { RpcEventPayload } from "@opencode/client"
import type { Inbox } from "../inbox/application"
import type { GoalCard, GoalOutcome } from "../inbox/cards"
import type { GoalReadResult, GoalReader } from "./rpc"

export type GoalChange = RpcEventPayload<typeof Goal.Definition, "changed">
type Checkpoint = {
  seen: string[]
  created: number
  goal: { id: string; status: Goal.State["status"]; updatedAt: number } | null
}
export interface GoalStorage {
  get(key: string): Promise<unknown>
  set(key: string, value: Checkpoint): Promise<void>
}
export type GoalDelivery = {
  sessionID: string
  id: string
  text: string
  description: string
  delivery: "queue"
  metadata: {
    source: "opencode-async-inbox/goal"
    goalID: string
    ownerSessionID: string
    status: "paused" | "complete"
    updatedAt: number
    setterMessageID: string
    setterToolCallID: string
  }
}
export type GoalDeliver = (delivery: GoalDelivery) => Promise<void>
type TerminalGoal = Goal.State & { status: "paused" | "complete" }

// Location plugin instances share the inbox KV. Serialize read/compare/publish/
// checkpoint across those instances, including instances from a plugin reload.
const queueKey = Symbol.for("opencode-async-inbox/goals/semaphore/v1")
const queues = globalThis as typeof globalThis & { [queueKey]?: Semaphore.Semaphore }
const mutex = queues[queueKey] ??= Semaphore.makeUnsafe(1)
const io = <A>(run: () => PromiseLike<A>) => Effect.tryPromise({
  try: run,
  catch: (cause) => cause instanceof Error ? cause : new Error(String(cause)),
})
class TransientGoalError extends Error {
  constructor(cause: unknown) {
    super(cause instanceof Error ? cause.message : String(cause))
    this.name = "TransientGoalError"
  }
}
const transientIO = <A>(run: () => PromiseLike<A>) => Effect.tryPromise({
  try: run,
  catch: cause => new TransientGoalError(cause),
})
const short = (text: string, limit: number) => {
  const line = text.trim().replace(/\s+/g, " ")
  return line.length > limit ? line.slice(0, limit - 1) + "…" : line
}
const normalizeReason = (reason: string | undefined) => {
  if (!reason || !/\S/u.test(reason)) return undefined
  if (reason.length <= 16000) return reason
  const marker = "\n\n… [reason truncated]"
  return reason.slice(0, 16000 - marker.length) + marker
}
const digest = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex")
const sameVersion = (event: TerminalGoal, read: GoalReadResult["goal"]) =>
  event.id === read.id && event.status === read.status && event.updatedAt === read.updatedAt

function nativeText(sessionID: string, goal: TerminalGoal, outcome?: GoalOutcome) {
  const reason = normalizeReason(goal.reason)
  return [
    outcome ? short(outcome.headline, 220) : `Native goal ${goal.status}`,
    `Native goal ${goal.status} in session ${sessionID}.`,
    `Goal ID: ${goal.id}`,
    `Objective: ${goal.objective}`,
    reason !== undefined ? `Reason: ${reason}` : "No reason was supplied by OpenCode.",
    ...(outcome ? [`Reviewer outcome:\n${JSON.stringify(outcome, null, 2)}`] : []),
  ].join("\n\n")
}

export class GoalNotices {
  private readonly read: GoalReader
  private readonly deliver: GoalDeliver
  private readonly retries: number
  private readonly retryDelay: number

  constructor(
    readonly storage: GoalStorage,
    readonly inbox: Pick<Inbox, "publish">,
    readonly startedAt: number,
    options: { read?: GoalReader; deliver?: GoalDeliver; retries?: number; retryDelay?: number } = {},
  ) {
    // No fork means no tool-attributed goals can be created. Keep native legacy
    // notices working, but an installed fork's null/error never falls back.
    this.read = options.read ?? (async () => ({ kind: "absent" }))
    this.deliver = options.deliver ?? (async () => { throw Error("Native goal delivery is not configured") })
    this.retries = options.retries ?? 2
    this.retryDelay = options.retryDelay ?? 50
  }

  accept(event: GoalChange): Promise<void> {
    return Effect.runPromise(this.acceptEffect(event))
  }

  acceptEffect(event: GoalChange): Effect.Effect<void, Error> {
    const self = this
    const attempt = Effect.gen(function*() {
      // RPC events are ephemeral. Never enumerate old goals or replay notices.
      if (event.type !== "rpc.opencode.goal.changed" || !event.id ||
          !Number.isFinite(event.created) || event.created <= self.startedAt) return
      const parsed = yield* io(async () => Goal.Definition.events.changed.schema["~standard"].validate(event.data))
      if (!("value" in parsed)) return yield* Effect.fail(Error("Invalid native goal changed payload"))
      const { sessionID, goal } = parsed.value
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionID)) return yield* Effect.fail(Error("Invalid native goal session ID"))
      if (goal && (!Number.isFinite(goal.updatedAt) || goal.updatedAt <= self.startedAt)) return

      yield* mutex.withPermit(Effect.gen(function*() {
        const key = "goals/v1/" + sessionID
        const prior = (yield* transientIO(() => self.storage.get(key))) as Checkpoint | undefined
        if (prior?.seen.includes(event.id) || (prior && event.created < prior.created)) return
        if (goal && prior?.goal?.id === goal.id && goal.updatedAt < prior.goal.updatedAt) return
        const terminal = goal && goal.status !== "active" ? goal as TerminalGoal : null
        const transition = terminal && (prior?.goal?.id !== terminal.id || prior.goal.status !== terminal.status)
        // Startup recovery is an old active goal becoming paused, not a new
        // human obligation. Its event may arrive after this listener starts.
        const recovery = terminal?.reason === "The server restarted while the goal was active"
        if (terminal && transition && !recovery) {
          const lookup = yield* transientIO(() => self.read({
            sessionID, goalID: terminal.id, status: terminal.status, updatedAt: terminal.updatedAt,
          }))
          // An exact-version miss may be a write/read race. Retry the already-
          // received event without checkpointing or choosing a legacy fallback.
          if (lookup.kind === "result" && lookup.result === null)
            return yield* Effect.fail(new TransientGoalError("Goal attribution revision is not yet available"))
          const result: GoalReadResult = lookup.kind === "absent"
            ? { kind: "legacy", goal: terminal }
            : lookup.result!
          if (!sameVersion(terminal, result.goal))
            return yield* Effect.fail(Error("Goal attribution revision mismatch"))
          if (result.kind === "tool") {
            const setter = result.setter
            if (setter.sessionID === sessionID)
              return yield* Effect.fail(Error("Tool goal setter must differ from its owner"))
            // The setter and exact terminal revision form the native idempotency
            // key. No Inbox row or thread is needed for cross-session attribution.
            const id = "msg_" + digest([
              "goal-transition/v1", setter.sessionID, terminal.id, terminal.status, terminal.updatedAt,
            ])
            yield* transientIO(() => self.deliver({
              sessionID: setter.sessionID,
              id,
              text: nativeText(sessionID, terminal, result.outcome),
              description: `Native goal ${terminal.status}`,
              delivery: "queue",
              metadata: {
                source: "opencode-async-inbox/goal",
                goalID: terminal.id,
                ownerSessionID: sessionID,
                status: terminal.status,
                updatedAt: terminal.updatedAt,
                setterMessageID: setter.messageID,
                setterToolCallID: setter.toolCallID,
              },
            }))
          } else {
            const reason = normalizeReason(terminal.reason)
            const card: GoalCard = {
              kind: "goal",
              status: terminal.status,
              goalID: terminal.id,
              objective: terminal.objective,
              ...(reason !== undefined ? { reason } : {}),
              ...(result.outcome !== undefined ? { outcome: result.outcome } : {}),
            }
            yield* transientIO(() => self.inbox.publish(sessionID, {
              // Event identity distinguishes a same-millisecond resume and a
              // later pause of the same goal revision. Tool delivery uses the
              // exact-revision key above instead, as required by its contract.
              requestID: "goal-transition/" + digest([sessionID, terminal.id, terminal.status, event.id]),
              priority: terminal.status === "paused" ? "blocking" : "info",
              body: result.outcome
                ? short(result.outcome.headline, 220)
                : `Native goal ${terminal.status}`,
              card,
            }))
          }
        }
        // Only checkpoint after native delivery/publication succeeds. Ambiguous
        // failures retry with the same Inbox request or native message identity.
        yield* transientIO(() => self.storage.set(key, {
          seen: [...(prior?.seen ?? []), event.id].slice(-64),
          created: event.created,
          goal: goal ? { id: goal.id, status: goal.status, updatedAt: goal.updatedAt } : null,
        }))
      }).pipe(Effect.uninterruptible))
    })
    // Retry only the admitted in-memory event. Schedule delays live outside the
    // process-global mutex, and listener shutdown never replays them on restart.
    return attempt.pipe(Effect.retry({
      times: self.retries,
      schedule: Schedule.exponential(self.retryDelay),
      while: error => error instanceof TransientGoalError,
    }))
  }
}
