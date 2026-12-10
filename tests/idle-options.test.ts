import { expect, test } from "bun:test"
import { Effect } from "effect"
import { idleHandoffEnabled, startIdleHandoff, recoverableTurn } from "../src/idle/service"

test("default enabled still requires explicit exact location consent", () => {
  expect(idleHandoffEnabled({}, "/approved")).toBe(false)
  expect(idleHandoffEnabled({ projectRoot: "/approved" }, "/approved")).toBe(true)
  expect(idleHandoffEnabled({ projectRoot: "/approved" }, "/approved/child")).toBe(false)
  expect(idleHandoffEnabled({ idleHandoffTrustedDirectories: ["/approved"] }, "/approved")).toBe(true)
  expect(idleHandoffEnabled({ projectRoot: "/approved", idleHandoffTrustedDirectories: [] }, "/approved")).toBe(false)
  expect(idleHandoffEnabled({ projectRoot: "/approved", idleHandoffTrustedDirectories: "*" }, "/approved")).toBe(false)
  expect(idleHandoffEnabled({ idleHandoffTrustedDirectories: ["/approved", null] }, "/approved")).toBe(false)
  expect(idleHandoffEnabled({ projectRoot: "/approved", idleHandoff: "false" }, "/approved")).toBe(false)
  expect(idleHandoffEnabled({ projectRoot: "/approved", idleHandoff: null }, "/approved")).toBe(false)
})

test("recovery accepts only the recorded turn, never a new user turn", () => {
  const item = { sessionID: "sid", turnID: "old", reminderID: "reminder", since: 1, replies: [], state: "unavailable" as const }
  const turn = { sessionID: "sid", id: "old", since: 1, replies: [], finalText: "Question?", nativeQuestion: false, stopped: false }
  expect(recoverableTurn(turn, item)).toBe(true)
  expect(recoverableTurn({ ...turn, id: "new" }, item)).toBe(false)
  expect(recoverableTurn({ ...turn, id: "new", reminderFor: "old", reminderInputID: "wrong" }, item)).toBe(false)
  // Prompt replies of the retired reminder flow are no longer recovered.
  expect(recoverableTurn({ ...turn, id: "new", reminderFor: "old", reminderInputID: "reminder" }, item)).toBe(false)
  expect(recoverableTurn({ ...turn, sessionID: "other" }, item)).toBe(false)
})

test("disabled service never touches event, model, session or recovery capabilities", async () => {
  let registrations = 0
  const ctx = {
    location: { directory: "/approved" },
    options: { idleHandoff: false, projectRoot: "/approved", idleHandoffTrustedDirectories: ["/approved"] },
    rpc: { register: () => { registrations++; return Effect.void } },
  }
  // Missing capabilities deliberately throw if disable is checked too late.
  await Effect.runPromise(Effect.scoped(startIdleHandoff(ctx as never)))
  expect(registrations).toBe(1) // read-only status remains available
})
