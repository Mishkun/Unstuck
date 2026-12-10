import { Cache, Effect, Exit, Result } from "effect"

/** Promise transports receive a signal owned by their Effect fiber. */
export const projectIO = <A>(read: (signal: AbortSignal) => Promise<A>) =>
  Effect.tryPromise({ try: read, catch: error => error })

/** Cache successes from completion time and share in-flight lookups. */
export function projectCache<A, E>(load: Effect.Effect<A, E>, ttl = 1000) {
  const cache = Effect.runSync(Cache.makeWith((_: undefined) => load, {
    capacity: 1,
    timeToLive: exit => Exit.isSuccess(exit) ? ttl : 0,
  }))
  return Cache.get(cache, undefined)
}

/** Keep native RPC rejection values at the public Promise boundary. */
export async function projectPromise<A, E>(effect: Effect.Effect<A, E>, signal?: AbortSignal): Promise<A> {
  const result = await Effect.runPromise(Effect.result(effect), { signal })
  if (Result.isFailure(result)) throw result.failure
  return result.success
}
