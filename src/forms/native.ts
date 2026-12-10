import type { FormInfo, FormState, OpenCodeClient } from "@opencode/client"
import { Cause, Effect, Exit, Fiber, Queue, Stream } from "effect"

export type Question = FormInfo & { directory: string; sessionTitle?: string }
export type Answer = Record<string, string | string[]>
export type Coverage = { scope: "service" | "events" | "session" | "location"; target: string }
export type Questions = { rows: Question[]; unavailable: Coverage[] }
export type Target = Pick<Question, "sessionID" | "id">

export interface NativeForms {
  active(): Promise<string[]>
  session(id: string): Promise<{ directory: string; title?: string }>
  list(directory: string): Promise<FormInfo[]>
  changes(signal: AbortSignal): AsyncIterable<unknown>
  reply(target: Target, answer: Answer): Promise<void>
  detail(target: Target): Promise<FormState>
}

/** Reuse the pane's authenticated OpenCode.make client; no separate service or delivery. */
export function nativeForms(client: OpenCodeClient, timeoutMs = 5000): NativeForms {
  const options = () => ({ signal: AbortSignal.timeout(timeoutMs) })
  const address = ({ sessionID, id }: Target) => ({ sessionID, formID: id })
  return {
    active: async () => Object.keys(await client.session.active(options())),
    session: async sessionID => {
      const { location, title } = await client.session.get({ sessionID }, options())
      return { directory: location.directory, title }
    },
    list: async directory => (await client.form.list({ location: { directory } }, options())).data,
    changes: signal => client.event.subscribe({ types: ["form.created", "form.replied", "form.cancelled"], signal }),
    reply: (target, answer) => client.session.form.reply({ ...address(target), answer }, options()),
    detail: async target => (await client.session.form.get(address(target), options())).state,
  }
}

const request = <A>(run: () => Promise<A>) => Effect.tryPromise({ try: run, catch: error => error })

/** On incomplete reads, retain previously discovered rows only for the affected scope. */
function scan(api: NativeForms, previous: Question[] = []) {
  return Effect.gen(function*() {
    const unavailable: Coverage[] = []
    const active = yield* request(() => api.active()).pipe(Effect.catch(() => Effect.succeed(undefined)))
    if (!active) return { rows: previous, unavailable: [{ scope: "service", target: "active sessions" }] } satisfies Questions
    const sessions = new Map<string, { directory: string; title?: string }>()
    const retained: Question[] = []
    yield* Effect.forEach(active, sid => request(() => api.session(sid)).pipe(
      Effect.map(session => { sessions.set(sid, session) }),
      Effect.catch(() => Effect.sync(() => {
        unavailable.push({ scope: "session", target: sid })
        retained.push(...previous.filter(row => row.sessionID === sid))
      })),
    ), { concurrency: 8 })
    const directories = new Set([...sessions.values()].map(s => s.directory))
    const lists = yield* Effect.forEach([...directories], directory => request(() => api.list(directory)).pipe(
      Effect.map(forms => {
        // An authoritative location read supersedes any retained rows there.
        return forms.filter(form => form.metadata?.kind === "question").map(form => ({
          ...form, directory, sessionTitle: sessions.get(form.sessionID)?.title,
        }))
      }),
      Effect.catch(() => Effect.sync(() => {
        unavailable.push({ scope: "location", target: directory })
        return previous.filter(row => row.directory === directory)
      })),
    ), { concurrency: 8 })
    const rows = new Map<string, Question>()
    for (const row of [...retained.filter(row => !directories.has(row.directory)), ...lists.flat()]) {
      rows.set(JSON.stringify([row.sessionID, row.id]), row)
    }
    return { rows: [...rows.values()], unavailable }
  })
}

export function scanQuestions(api: NativeForms, previous: Question[] = []): Promise<Questions> {
  return Effect.runPromise(scan(api, previous))
}

/** Run until aborted. Subscribe first (connected marker starts the scan), rescan on
 * invalidation, and reconnect with the last known rows after a dropped stream. */
export async function watchQuestions(api: NativeForms, publish: (view: Questions) => void, signal: AbortSignal) {
  const program = Effect.gen(function*() {
    let view: Questions = { rows: [], unavailable: [] }
    while (true) {
      yield* Effect.scoped(Effect.gen(function*() {
        const controller = yield* Effect.acquireRelease(
          Effect.sync(() => new AbortController()),
          controller => Effect.sync(() => controller.abort()),
        )
        // A sliding wake-up coalesces bursts; revisions suppress stale scan results.
        const wake = yield* Queue.sliding<"scan" | "end">(1)
        let revision = 0, scanned = 0, connected = false
        const invalidate = Effect.gen(function*() {
          revision++
          yield* Queue.offer(wake, "scan")
        })
        const worker = yield* Effect.forkScoped(Effect.gen(function*() {
          while (true) {
            const command = yield* Queue.take(wake)
            while (scanned !== revision) {
              const started = revision
              view = yield* scan(api, view.rows)
              scanned = started
              if (scanned === revision && !signal.aborted) publish(view)
            }
            if (command === "end") return
          }
        }))
        const polling = yield* Effect.forkScoped(Effect.gen(function*() {
          while (true) {
            yield* Effect.sleep(5000)
            // Polling must not continually invalidate a slow in-flight scan.
            if (connected && scanned === revision) yield* invalidate
          }
        }))
        yield* Stream.runForEach(
          Stream.fromAsyncIterable(api.changes(controller.signal), error => error),
          () => Effect.gen(function*() {
            connected = true
            yield* invalidate
          }),
        ).pipe(Effect.catch(() => Effect.void))
        yield* Fiber.interrupt(polling)
        yield* Queue.offer(wake, "end")
        yield* Fiber.join(worker)
      }))
      if (!signal.aborted) publish({ rows: view.rows, unavailable: [...view.unavailable, { scope: "events", target: "connection" }] })
      yield* Effect.sleep(500)
    }
  })
  const exit = await Effect.runPromiseExit(program, { signal })
  if (Exit.isFailure(exit) && !Cause.hasInterruptsOnly(exit.cause)) {
    throw Cause.squash(exit.cause)
  }
}

export type Settlement = "submitted" | "already-settled" | "pending" | "unknown"

/** Never retry a mutation automatically. Pending permits an explicit retry;
 * unknown means neither the write nor a confirming detail read succeeded. */
export function settleQuestion(api: NativeForms, target: Target, answer: Answer): Promise<Settlement> {
  return Effect.runPromise(request(() => api.reply(target, answer)).pipe(
    Effect.as("submitted" as Settlement),
    Effect.catch((error): Effect.Effect<Settlement> => {
      if (error && typeof error === "object" && "_tag" in error && error._tag === "FormAlreadySettledError") {
        return Effect.succeed("already-settled")
      }
      return request(() => api.detail(target)).pipe(
        Effect.map(state => state.status === "pending" ? "pending" as const : "already-settled" as const),
        Effect.catch(() => Effect.succeed("unknown" as const)),
      )
    }),
  ))
}
