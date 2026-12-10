import { AIError, Message } from "@opencode/ai/effect"
import { define } from "@opencode/plugin/effect/plugin"
import type { SessionIdleBackground } from "@opencode/plugin/effect/session"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { isExactRootFallback } from "@opencode/util/session-title-fallback"
import { Cause, Clock, DateTime, Duration, Effect, FiberMap, Option, Schema, Semaphore, Stream } from "effect"
import { validGoalForkCapability } from "./capability"
import { GoalFork, type GoalOutcome, type GoalVersion, type SetInput, type ToolSetter } from "./rpc"
import {
  attribution,
  exact,
  matches,
  monotonic,
  PREFIX,
  readResult,
  readStored,
  resultFor,
  sanitizeOutcome,
  TERMINAL_INDEX_PREFIX,
  TERMINAL_LIMIT,
  TERMINAL_PREFIX,
  terminalIndexKey,
  terminalKey,
  writeStored,
} from "./state"
import CONTINUATION from "./goal/continuation.txt"
import JUDGE from "./goal/judge.txt"
import KICKOFF from "./goal/kickoff.txt"
import REMINDER from "./goal/reminder.txt"

export const MAX_OBJECTIVE = 4_000
export const MAX_ROUNDS = 50
export const MAX_STALLS = 3
/** How long an active goal may sit idle, waiting on background work that never reports, before it pauses. */
export const WAIT_LIMIT = Duration.minutes(30)
// Identifies this server process. A goal armed by an earlier process comes back paused instead of resuming on its own.
// Created on first use: Workers forbid random values while a module loads.
let processBoot: string | undefined
const boot = () => (processBoot ??= crypto.randomUUID())

type State = Goal.State

const Verdict = Schema.Struct({
  verdict: Schema.Literals(["done", "continue", "blocked", "paused", "wait"]),
  reason: Schema.String,
  next_step: Schema.optionalKey(Schema.String),
  outcome: Schema.optionalKey(Schema.Unknown),
})
type Verdict = typeof Verdict.Type
const decodeVerdict = Schema.decodeUnknownOption(Schema.fromJsonString(Verdict))

const USAGE = "Usage: /goal <objective> | pause | resume | clear"

export const Plugin = define({
  id: "opencode.async-inbox.goal",
  effect: Effect.fn(function* (ctx) {
    const read = Effect.fn("GoalFork.read")(function* (sessionID: string) {
      return readStored(yield* ctx.storage.get(PREFIX + sessionID))
    })

    const rpc = yield* ctx.rpc
      .register(Goal.Definition, {
        get: (input) => read(input.sessionID).pipe(Effect.map((stored) => stored?.goal ?? null)),
      })
      .pipe(Effect.orDie)

    // Writes are serialized per Session across commands, the lifecycle, and the tool setter.
    const locks = new Map<string, Semaphore.Semaphore>()
    const lock = <A, E, R>(sessionID: Session.ID, effect: Effect.Effect<A, E, R>) => {
      const semaphore = locks.get(sessionID) ?? Semaphore.makeUnsafe(1)
      locks.set(sessionID, semaphore)
      return semaphore.withPermit(effect)
    }

    const removeSession = Effect.fn("GoalFork.removeSession")(function* (sessionID: Session.ID) {
      const prefix = `${TERMINAL_PREFIX}${sessionID}:`
      let after: string | undefined
      while (true) {
        const page = yield* ctx.storage.scan({ prefix, limit: TERMINAL_LIMIT + 1, ...(after ? { after } : {}) })
        for (const entry of page.entries) yield* ctx.storage.remove(entry.key)
        if (!page.next) break
        after = page.next
      }
      yield* ctx.storage.remove(terminalIndexKey(sessionID))
      yield* ctx.storage.remove(PREFIX + sessionID)
    })

    // Native get/changed keep their exact v2.4.6 shape. Provenance and outcome are
    // committed in the same storage value before the native event is emitted.
    const write = Effect.fn("GoalFork.write")(function* (
      sessionID: Session.ID,
      goal: State | undefined,
      setter: ToolSetter | null | undefined,
      outcome?: GoalOutcome,
    ) {
      if (goal?.status === "paused" || goal?.status === "complete") {
        const key = terminalKey(sessionID, { goalID: goal.id, status: goal.status, updatedAt: goal.updatedAt })
        const result = resultFor(goal, setter, outcome)
        // Terminal revisions are immutable and readable after clear/replacement.
        if ((yield* ctx.storage.get(key)) === undefined)
          yield* ctx.storage.set(key, result as Schema.Json)
        const raw = yield* ctx.storage.get(terminalIndexKey(sessionID))
        const index = Array.isArray(raw) ? raw.filter((item): item is string => typeof item === "string") : []
        const next = [...index.filter(item => item !== key), key]
        const evicted = next.length > TERMINAL_LIMIT ? next.slice(0, next.length - TERMINAL_LIMIT) : []
        const retained = next.slice(-TERMINAL_LIMIT)
        yield* ctx.storage.set(terminalIndexKey(sessionID), retained)
        for (const old of evicted) yield* ctx.storage.remove(old)
      }
      yield* goal
        ? ctx.storage.set(PREFIX + sessionID, writeStored(goal, setter, outcome))
        : ctx.storage.remove(PREFIX + sessionID)
      yield* rpc.events
        .emit("changed", { sessionID, goal: goal ?? null })
        .pipe(Effect.catchCause((cause) => Effect.logWarning("failed to publish a goal change", { sessionID, cause })))
    })

    // The loop's own writes only apply to the goal they were decided on. The fork's
    // per-SID lock turns the native re-read/write sequence into a local atomic section.
    const replace = Effect.fn("GoalFork.replace")(function* (
      sessionID: Session.ID,
      expected: State,
      next: State,
      outcome?: GoalOutcome,
    ) {
      return yield* lock(sessionID, Effect.gen(function* () {
        const current = yield* read(sessionID)
        if (
          current?.goal.id !== expected.id ||
          current.goal.updatedAt !== expected.updatedAt ||
          current.goal.status !== expected.status
        )
          return false
        yield* write(sessionID, monotonic(current.goal, next), current.setter, outcome)
        return true
      }))
    })

    const settle = Effect.fn("GoalFork.settle")(function* (
      sessionID: Session.ID,
      goal: State,
      status: "paused" | "complete",
      reason: string,
      outcome?: GoalOutcome,
    ) {
      yield* replace(sessionID, goal, { ...goal, status, reason, updatedAt: yield* Clock.currentTimeMillis }, outcome)
    })

    const pauseActive = (sessionID: Session.ID, reason: string) =>
      read(sessionID).pipe(
        Effect.flatMap((stored) =>
          stored?.goal.status === "active" ? settle(sessionID, stored.goal, "paused", reason) : Effect.void,
        ),
      )

    // One compaction per round when the reviewer's request is too large; a second overflow pauses instead. An entry
    // lives only until the reviewer answers or the goal pauses.
    const compacted = new Map<Session.ID, string>()

    // Whether the model called any tool since the goal's last kickoff or continuation. Without that message in view,
    // for example after a compaction, the round counts as progress.
    const usedTools = Effect.fn("GoalFork.usedTools")(function* (sessionID: Session.ID, goalID: string) {
      const messages = yield* ctx.session.context({ sessionID })
      const start = messages.findLastIndex(
        (message) => (message.type === "synthetic" || message.type === "user") && message.metadata?.goalID === goalID,
      )
      return (
        start === -1 ||
        messages
          .slice(start + 1)
          .some((message) => message.type === "assistant" && message.content.some((part) => part.type === "tool"))
      )
    })

    const judge = Effect.fn("GoalFork.judge")(function* (
      sessionID: Session.ID,
      goal: State,
      shells: ReadonlyArray<string>,
    ) {
      const prompt = render(JUDGE, {
        objective: escape(goal.objective),
        background:
          shells.length === 0
            ? "No background shells are running."
            : [
                "Background shells still running:",
                ...shells.map((command) => `- ${command}`),
                "",
                'Answer "wait" only when the goal needs the result of one of these shells. Never wait for a long-running server such as a dev server.',
              ].join("\n"),
        wait:
          shells.length === 0 ? "" : '{"verdict":"wait","reason":"<the running shell whose result the goal needs>"}\n',
      })
      const attempt = ctx.session.generate({ sessionID, prompt }).pipe(
        Effect.map((result) => {
          const verdict = parseVerdict(result.text)
          // "wait" is only offered while a shell runs; without one, nothing would wake the Session to judge again.
          return verdict?.verdict === "wait" && shells.length === 0 ? undefined : verdict
        }),
        // The reviewer runs right after the last step, before the next step's automatic compaction, so a long final
        // step can leave more history than the model takes.
        Effect.catchIf(
          (error) => isContextOverflow(error),
          () => Effect.succeed("overflow" as const),
        ),
      )
      const first = yield* attempt
      if (first !== undefined) return first
      return yield* attempt
    })

    // Stop-hook style loop: the runner fires this only once the Session would go idle with nothing pending, and input
    // admitted here continues the same execution.
    const idle = Effect.fn("GoalFork.idle")(function* (
      sessionID: Session.ID,
      background: ReadonlyArray<SessionIdleBackground>,
    ) {
      const stored = yield* read(sessionID)
      const goal = stored?.goal
      if (goal?.status !== "active") return
      if (goal.boot !== boot())
        return yield* settle(sessionID, goal, "paused", "The server restarted while the goal was active")
      // The Session's own running subagent, image, video or script wakes it with its notice, and the hook runs again then. A
      // grandchild reports to its own parent, so it would never wake this Session.
      if (
        background.some(
          (work) =>
            (work.kind === "subagent" || work.kind === "image" || work.kind === "video" || work.kind === "codemode") &&
            work.sessionID === sessionID,
        )
      )
        return
      if (goal.rounds >= goal.maxRounds)
        return yield* settle(sessionID, goal, "paused", `Reached the limit of ${goal.maxRounds} rounds`)

      // Only the Session's own shells wake it when they finish. A subagent's leftover shell wakes the subagent, so
      // waiting on it would leave this Session idle until the wait limit pauses the goal.
      const shells = background.flatMap((work) =>
        work.kind === "shell" && work.sessionID === sessionID ? [work.command] : [],
      )
      const verdict = yield* judge(sessionID, goal, shells)
      if (verdict !== "overflow") compacted.delete(sessionID)
      // `/goal pause`, `clear` or a new goal may have landed while the reviewer ran.
      const latest = yield* read(sessionID)
      if (latest?.goal.id !== goal.id || latest.goal.status !== "active") return
      if (verdict === "overflow") {
        const key = `${latest.goal.id}:${latest.goal.rounds}`
        if (compacted.get(sessionID) === key) {
          compacted.delete(sessionID)
          return yield* settle(sessionID, latest.goal, "paused", "The goal reviewer's request is too large for the model")
        }
        compacted.set(sessionID, key)
        // The runner compacts before going idle, then runs this hook again on the smaller history.
        yield* ctx.session.compact({ sessionID })
        return
      }
      if (verdict === undefined)
        return yield* settle(sessionID, latest.goal, "paused", "The goal reviewer gave no usable verdict")
      if (verdict.verdict === "wait") return
      if (verdict.verdict === "done")
        return yield* settle(sessionID, latest.goal, "complete", verdict.reason, verdict.outcome)
      if (verdict.verdict !== "continue")
        return yield* settle(sessionID, latest.goal, "paused", verdict.reason, verdict.outcome)

      const stalled = sameReason(latest.goal.reason, verdict.reason) || !(yield* usedTools(sessionID, latest.goal.id))
      const stalls = stalled ? (latest.goal.stalls ?? 0) + 1 : 0
      if (stalls >= MAX_STALLS)
        return yield* settle(sessionID, latest.goal, "paused", `Not making progress: ${verdict.reason}`)

      const next = {
        ...latest.goal,
        rounds: latest.goal.rounds + 1,
        stalls,
        reason: verdict.reason,
        updatedAt: yield* Clock.currentTimeMillis,
      }
      if (!(yield* replace(sessionID, latest.goal, next))) return
      // No description: timelines hide the continuation, and the pinned goal shows that the loop is still running.
      yield* ctx.session.synthetic({
        sessionID,
        text: continuation(next, [verdict.reason, verdict.next_step && `Next step: ${verdict.next_step}`]),
        metadata: { source: "goal", goalID: next.id },
      })
    })

    yield* ctx.session.hook("experimental.idle", (event) =>
      idle(event.sessionID, event.background).pipe(
        Effect.catchCause((cause) =>
          Cause.hasInterruptsOnly(cause)
            ? Effect.interrupt
            : Effect.logWarning("goal continuation failed", { sessionID: event.sessionID, cause }).pipe(
                Effect.andThen(pauseActive(event.sessionID, "The goal stopped after an error")),
                Effect.catchCause(() => Effect.void),
              ),
        ),
      ),
    )

    // Until the next continuation restates the objective, a compacted history may not show it. Add it right after the
    // first message, the compaction summary, without persisting it. The last message carries the conversation's cache
    // point, so a reminder at the tail would move every step and no request would reuse the previous one's cache.
    yield* ctx.session.hook("context", (event) =>
      read(event.sessionID).pipe(
        Effect.map((stored) => {
          const goal = stored?.goal
          if (goal?.status !== "active") return
          const objective = objectiveBlock(goal.objective)
          if (event.messages.some((message) => message.role === "user" && textOf(message).includes(objective))) return
          event.messages.splice(
            Math.min(1, event.messages.length),
            0,
            Message.user(render(REMINDER, { objective: escape(goal.objective) })),
          )
        }),
        Effect.catchCause((cause) => Effect.logWarning("failed to remind the model of the goal", { cause })),
      ),
    )

    // An active goal only sits idle while it waits on background work, whose notice wakes the Session. If nothing has
    // run in the Session or below it for WAIT_LIMIT (a hung subagent, a shell that never exits, a missed wake), pause
    // instead of staying active.
    const timers = yield* FiberMap.make<string>()
    const watch = (sessionID: Session.ID) =>
      read(sessionID).pipe(
        Effect.flatMap((stored) =>
          stored?.goal.status !== "active"
            ? Effect.void
            : FiberMap.run(
                timers,
                sessionID,
                Effect.sleep(WAIT_LIMIT).pipe(
                  Effect.andThen(
                    settle(
                      sessionID,
                      stored.goal,
                      "paused",
                      `Nothing ran for ${Duration.toMinutes(WAIT_LIMIT)} minutes while the goal waited on background work`,
                    ),
                  ),
                  Effect.catchCause((cause) =>
                    Effect.logWarning("failed to pause a waiting goal", { sessionID, cause }),
                  ),
                ),
              ).pipe(Effect.asVoid),
        ),
      )

    // A subagent's executions carry its own Session ID, so a step anywhere below a waiting goal restarts its timer.
    // Otherwise a healthy subagent working past WAIT_LIMIT would pause the goal it works for.
    const touch = Effect.fn("GoalFork.touch")(function* (sessionID: Session.ID) {
      if ((yield* FiberMap.size(timers)) === 0) return
      let current = (yield* ctx.session.get({ sessionID })).parentID
      while (current !== undefined) {
        if (yield* FiberMap.has(timers, current)) return yield* watch(current)
        current = (yield* ctx.session.get({ sessionID: current })).parentID
      }
    })

    yield* ctx.event
      .subscribe({
        types: [
          "session.execution.started",
          "session.execution.succeeded",
          "session.execution.interrupted",
          "session.execution.failed",
          "session.step.started",
          "session.step.ended",
          "session.deleted",
        ],
      })
      .pipe(
        Stream.runForEach((event) => {
          const sessionID = event.data.sessionID
          if (event.type === "session.deleted")
            return FiberMap.remove(timers, sessionID).pipe(Effect.andThen(removeSession(sessionID)))
          if (event.type === "session.step.started" || event.type === "session.step.ended")
            return touch(sessionID).pipe(
              Effect.catchCause((cause) => Effect.logWarning("failed to note goal activity", { sessionID, cause })),
            )
          if (event.type === "session.execution.started") return FiberMap.remove(timers, sessionID)
          if (event.type === "session.execution.succeeded")
            return watch(sessionID).pipe(
              Effect.catchCause((cause) => Effect.logWarning("failed to watch a waiting goal", { sessionID, cause })),
            )
          // Shutdown keeps the goal active; the next process sees the boot change and pauses it.
          if (event.type === "session.execution.interrupted" && event.data.reason !== "user") return Effect.void
          const reason =
            event.type === "session.execution.failed"
              ? `The session failed: ${event.data.error.message}`
              : "Stopped by the user"
          return pauseActive(event.data.sessionID, reason).pipe(
            Effect.catchCause((cause) =>
              Effect.logWarning("failed to pause goal", { sessionID: event.data.sessionID, cause }),
            ),
          )
        }),
        Effect.forkScoped({ startImmediately: true }),
      )

    // A goal an earlier process left active would show as running while nothing drives it, unless something wakes the
    // Session, so pause those now; the boot check in the hook covers any that wake first. Goals of Sessions deleted
    // while no instance listened are dropped. This assumes one server process per database: a second one would pause
    // the first one's live goals.
    yield* Effect.gen(function* () {
      const stored: { key: string; value: Schema.Json }[] = []
      let after: string | undefined
      while (true) {
        const page = yield* ctx.storage.scan({ prefix: PREFIX, limit: 100, ...(after ? { after } : {}) })
        stored.push(...page.entries)
        if (!page.next) break
        after = page.next
      }
      yield* Effect.forEach(
        stored,
        (entry) =>
          Effect.gen(function* () {
            const session = yield* ctx.session
              .get({ sessionID: Session.ID.make(entry.key.slice(PREFIX.length)) })
              .pipe(Effect.option)
            if (Option.isNone(session)) return yield* ctx.storage.remove(entry.key)
            const current = readStored(entry.value)
            const goal = current?.goal
            if (goal?.status !== "active" || goal.boot === boot()) return
            yield* settle(session.value.id, goal, "paused", "The server restarted while the goal was active")
          }),
        { discard: true },
      )
    }).pipe(
      Effect.catchCause((cause) => Effect.logWarning("failed to pause goals left by an earlier process", { cause })),
      Effect.forkScoped({ startImmediately: true }),
    )

    yield* ctx.command.transform((editor) => {
      editor.add({
        name: "goal",
        description: "keep working until an objective is met [pause|resume|clear]",
        execute: (input) =>
          lock(input.sessionID, Effect.gen(function* () {
            const text = unquote(input.prompt.text.trim())
            const control = text.toLowerCase()
            const stored = yield* read(input.sessionID)
            const goal = stored?.goal
            if (text === "") return yield* Effect.fail(new Error(goal ? `${describe(goal)}\n${USAGE}` : USAGE))

            if (control === "pause") {
              if (goal?.status !== "active") return yield* Effect.fail(new Error("No active goal to pause."))
              // The user's command wins over the loop, so it writes without the loop's expected-version guard.
              return yield* write(input.sessionID, monotonic(goal, {
                ...goal,
                status: "paused",
                reason: "Paused by the user",
                updatedAt: yield* Clock.currentTimeMillis,
              }), stored!.setter)
            }
            if (control === "resume") {
              if (goal?.status !== "paused") return yield* Effect.fail(new Error("No paused goal to resume."))
              const resumed: State = monotonic(goal, {
                id: goal.id,
                objective: goal.objective,
                status: "active",
                // The resume continuation is the first round of the new budget.
                rounds: 1,
                maxRounds: goal.maxRounds,
                boot: boot(),
                updatedAt: yield* Clock.currentTimeMillis,
              })
              yield* write(input.sessionID, resumed, stored!.setter)
              return yield* ctx.session.synthetic({
                sessionID: input.sessionID,
                text: continuation(resumed, ["The user resumed the goal."]),
                metadata: { source: "goal", goalID: resumed.id },
              })
            }
            if (control === "clear") {
              if (!goal) return yield* Effect.fail(new Error("No goal is set."))
              return yield* write(input.sessionID, undefined, stored?.setter)
            }

            if (text.length > MAX_OBJECTIVE)
              return yield* Effect.fail(
                new Error(`A goal objective is limited to ${MAX_OBJECTIVE} characters (got ${text.length}).`),
              )
            const created: State = {
              id: crypto.randomUUID(),
              objective: text,
              status: "active",
              rounds: 0,
              maxRounds: MAX_ROUNDS,
              boot: boot(),
              updatedAt: yield* Clock.currentTimeMillis,
            }
            yield* write(input.sessionID, created, null)
            const session = yield* ctx.session.get({ sessionID: input.sessionID })
            // Titles come from the first user message, and a notice kickoff is not one, so name the Session here.
            if (
              isExactRootFallback({
                title: session.title,
                time: { created: DateTime.toEpochMillis(session.time.created) },
              })
            )
              yield* ctx.session.update({ sessionID: input.sessionID, title: truncate(text, 60) })
            const kickoff = render(KICKOFF, { objective: escape(text) })
            const metadata = { source: "goal", goalID: created.id }
            const attached = [input.prompt.files, input.prompt.agents, input.prompt.skills].some(
              (items) => items !== undefined && items.length > 0,
            )
            // Timelines show a described synthetic message as one notice row instead of the whole kickoff. Only a
            // prompt can carry attachments, so those still go through as the user's message.
            if (attached)
              return yield* ctx.session.prompt({
                ...input.prompt,
                sessionID: input.sessionID,
                text: kickoff,
                metadata,
                delivery: input.delivery,
              })
            yield* ctx.session.synthetic({
              sessionID: input.sessionID,
              text: kickoff,
              description: `Goal: ${truncate(text, 120)}`,
              metadata,
              delivery: input.delivery,
            })
          }).pipe(Effect.asVoid)),
      })
    })

    yield* ctx.rpc
      .register(GoalFork.Definition, {
        read: (raw) => {
          const input = raw as GoalVersion & { sessionID: string }
          return Effect.gen(function* () {
            if (input.status !== "active") {
              const retained = yield* ctx.storage.get(terminalKey(input.sessionID, input))
              if (retained !== undefined) return readResult(retained) ?? null
            }
            const stored = yield* read(input.sessionID)
            if (!stored || !exact(stored.goal, input)) return null
            return attribution(stored) ?? null
          })
        },
        set: (raw) => {
          const input = raw as SetInput
          const targetID = Session.ID.make(input.sessionID)
          const setterID = Session.ID.make(input.setter.sessionID)
          return lock(targetID, Effect.gen(function* () {
            if (!validGoalForkCapability(input.capability))
              return yield* Effect.die(new Error("Goal fork capability rejected"))
            if (setterID === targetID)
              return yield* Effect.die(new Error("Cross-session setter and target must differ"))
            // Both identities are checked as real native sessions. pj remains
            // responsible for descendant authorization; parentage is not attribution.
            yield* ctx.session.get({ sessionID: targetID })
            yield* ctx.session.get({ sessionID: setterID })
            const stored = yield* read(input.sessionID)
            const current = stored?.goal
            if (current?.status === "active" || current?.status === "paused")
              return yield* Effect.die(new Error("Goal already exists; resume it or explicitly clear it before replacing it"))
            if (!matches(current, input.expected))
              return yield* Effect.die(new Error("Goal changed before set; inspect status before retrying"))
            const text = input.objective.trim()
            if (!text || ["pause", "resume", "clear"].includes(text.toLowerCase()))
              return yield* Effect.die(new Error("Use a plain, nonempty objective"))
            const created: State = {
              id: crypto.randomUUID(),
              objective: text,
              status: "active",
              rounds: 0,
              maxRounds: MAX_ROUNDS,
              boot: boot(),
              updatedAt: yield* Clock.currentTimeMillis,
            }
            const setter: ToolSetter = {
              source: "pj.workspace.server/goal.manage",
              sessionID: input.setter.sessionID,
              messageID: input.setter.messageID,
              toolCallID: input.setter.toolCallID,
              setAt: created.updatedAt,
            }
            yield* write(targetID, created, setter)
            const session = yield* ctx.session.get({ sessionID: targetID })
            if (
              isExactRootFallback({
                title: session.title,
                time: { created: DateTime.toEpochMillis(session.time.created) },
              })
            )
              yield* ctx.session.update({ sessionID: targetID, title: truncate(text, 60) })
            yield* ctx.session.synthetic({
              sessionID: targetID,
              text: render(KICKOFF, { objective: escape(text) }),
              description: `Goal: ${truncate(text, 120)}`,
              metadata: { source: "goal", goalID: created.id },
              delivery: "steer",
            })
            return { kind: "tool", goal: created, setter } as const
          })).pipe(Effect.orDie)
        },
      })
      .pipe(Effect.orDie)
  }),
})

export default Plugin

function continuation(goal: State, feedback: ReadonlyArray<string | undefined>) {
  return render(CONTINUATION, {
    objective: escape(goal.objective),
    feedback: feedback.filter(Boolean).join("\n"),
  })
}

// Every goal prompt wraps the objective the same way, so this marks the objective as visible to the model.
function objectiveBlock(objective: string) {
  return `<untrusted_objective>\n${escape(objective)}\n</untrusted_objective>`
}

function textOf(message: Message) {
  return message.content.flatMap((part) => (part.type === "text" ? [part.text] : [])).join("\n")
}

function sameReason(previous: string | undefined, next: string) {
  const normalize = (text: string) => text.trim().toLowerCase().replace(/\s+/g, " ")
  return previous !== undefined && normalize(previous) === normalize(next)
}

function describe(goal: State) {
  const status = goal.status === "active" ? "Goal active" : goal.status === "paused" ? "Goal paused" : "Goal achieved"
  return [`${status}: ${goal.objective}`, goal.reason].filter(Boolean).join("\n")
}

// Reviewers sometimes wrap the JSON in a code fence or add a sentence around it.
export function parseVerdict(text: string): (Omit<Verdict, "outcome"> & { outcome?: GoalOutcome }) | undefined {
  const start = text.indexOf("{")
  const end = text.lastIndexOf("}")
  if (start === -1 || end < start) return undefined
  const verdict = Option.getOrUndefined(decodeVerdict(text.slice(start, end + 1)))
  if (!verdict) return undefined
  const { outcome: raw, ...native } = verdict
  if (!["done", "blocked", "paused"].includes(verdict.verdict)) return native
  const outcome = sanitizeOutcome(raw)
  // Native verdict/reason still settles when old or malformed structured data
  // is unavailable. Reviewer blocked/paused outcomes require blocking details.
  if (verdict.verdict !== "done" && !outcome?.blocking) return native
  return { ...native, ...(outcome ? { outcome } : {}) }
}

function isContextOverflow(error: unknown): boolean {
  if (!(error instanceof AIError)) return false
  const modern = error as unknown as { details?: { kind?: string } }
  if (modern.details?.kind === "context-overflow") return true
  const compatible = error as unknown as { reason?: { _tag?: string; classification?: string } }
  return compatible.reason?._tag === "InvalidRequest" && compatible.reason.classification === "context-overflow"
}

// `/goal "Ship the release"` and `/goal Ship the release` set the same objective.
function unquote(text: string) {
  const quoted = /^(["'“‘])([\s\S]*)(["'”’])$/.exec(text)
  if (!quoted) return text
  const pairs: Record<string, string> = { '"': '"', "'": "'", "“": "”", "‘": "’" }
  return pairs[quoted[1] ?? ""] === quoted[3] ? (quoted[2] ?? "").trim() : text
}

// One pass, so an objective that contains a placeholder is not expanded again.
function render(template: string, values: Record<string, string>) {
  return template.replace(/\$\{(\w+)\}/g, (match, key: string) => values[key] ?? match)
}

function truncate(text: string, length: number) {
  const line = text.replace(/\s+/g, " ")
  return line.length > length ? `${line.slice(0, length - 1)}…` : line
}

function escape(text: string) {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")
}
