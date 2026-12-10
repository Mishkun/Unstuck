import { expect, test } from "bun:test"
import { Goal } from "@opencode/schema/goal"
import { Schema } from "effect"
import { attribution, exact, matches, monotonic, readStored, STORAGE_FIELD, writeStored } from "../src/state"
import type { GoalOutcome, ToolSetter } from "../src/rpc"

const goal: Goal.State = {
  id: "goal-1",
  objective: "Ship the disposable result",
  status: "paused",
  reason: "Paused by the user",
  rounds: 2,
  maxRounds: 50,
  stalls: 0,
  boot: "boot-1",
  updatedAt: 100,
}
const setter: ToolSetter = {
  source: "pj.workspace.server/goal.manage",
  sessionID: "ses_captain",
  messageID: "msg_captain",
  toolCallID: "call_captain",
  setAt: 90,
}
const outcome: GoalOutcome = {
  headline: "Evidence is complete",
  verified: ["disposable test passed"],
  unconfirmed: [],
}

test("raw native values stay legacy and rollback decoding remains valid", () => {
  expect(readStored(goal)).toEqual({ goal, setter: undefined, validMetadata: true })
  expect(attribution(readStored(goal)!)).toEqual({ kind: "legacy", goal })
  expect(writeStored(goal, undefined)).toBe(goal)
})

test("native and tool metadata coexist with the native Goal.State schema", () => {
  const native = writeStored(goal, null)
  expect(attribution(readStored(native)!)).toEqual({ kind: "native", goal, setter: null })
  const tool = writeStored(goal, setter, outcome)
  expect(attribution(readStored(tool)!)).toEqual({ kind: "tool", goal, setter, outcome })
  const rollback = Schema.decodeUnknownSync(Goal.State)(tool)
  expect(rollback).toEqual(goal)
  expect(rollback).not.toHaveProperty(STORAGE_FIELD)
})

test("invalid metadata never manufactures attribution", () => {
  const stored = readStored({ ...goal, [STORAGE_FIELD]: { version: 1, setter: { sessionID: "ses_spoof" } } })!
  expect(stored.goal).toEqual(goal)
  expect(stored.validMetadata).toBe(false)
  expect(attribution(stored)).toBeUndefined()
})

test("exact versions and monotonic revisions protect readers", () => {
  expect(matches(undefined, null)).toBe(true)
  expect(matches(goal, null)).toBe(false)
  expect(matches(goal, { goalID: goal.id, status: goal.status, updatedAt: goal.updatedAt })).toBe(true)
  expect(exact(goal, { goalID: goal.id, status: "active", updatedAt: goal.updatedAt })).toBe(false)
  expect(monotonic(goal, { ...goal, updatedAt: 100 }).updatedAt).toBe(101)
  expect(monotonic(goal, { ...goal, updatedAt: 102 }).updatedAt).toBe(102)
})
