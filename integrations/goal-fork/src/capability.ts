import { randomBytes, timingSafeEqual } from "node:crypto"

// A process-local capability shared by trusted plugin server code. It is never
// included in goal state, RPC read results, logs, or model-visible tool input.
const key = Symbol.for("opencode.async-inbox.goal/server-capability/v1")

export function goalForkCapability(): string {
  const current = Reflect.get(globalThis, key)
  if (typeof current === "string") return current
  const created = randomBytes(32).toString("base64url")
  Reflect.set(globalThis, key, created)
  return created
}

export function validGoalForkCapability(input: string): boolean {
  const expected = goalForkCapability()
  if (input.length !== expected.length) return false
  return timingSafeEqual(Buffer.from(input), Buffer.from(expected))
}
