import { Cause, Effect, Stream } from "effect"
import { GoalNotices, type GoalChange } from "./service"

/** Own the native subscription in the caller's scope. Shutdown interrupts a
 * blocked pull and drains any admitted publication/checkpoint transaction. */
export function startGoalNotices<E, R>(
  source: Stream.Stream<GoalChange, E, R>,
  notices: GoalNotices,
  report: (stage: "event" | "stream") => Effect.Effect<void> = stage =>
    Effect.logWarning(`[opencode-async-inbox] native goal ${stage} failed; no replay or goal mutation attempted`),
) {
  const failure = (stage: "event" | "stream") => (cause: Cause.Cause<unknown>) =>
    Cause.hasInterrupts(cause) ? Effect.interrupt : report(stage)
  // Subscribe only to fresh events. There is deliberately no enumeration,
  // replay, reconnection or goal-management call here.
  return Stream.runForEach(source, event =>
    notices.acceptEffect(event).pipe(
      Effect.catchCause(failure("event")),
    ),
  ).pipe(
    Effect.catchCause(failure("stream")),
    Effect.forkScoped,
  )
}
