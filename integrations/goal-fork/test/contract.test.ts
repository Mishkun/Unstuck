import { expect, test } from "bun:test"
import { GoalFork } from "../src/rpc"

test("public RPC keeps exact read and capability-protected set contracts", () => {
  expect(GoalFork.Definition.id).toBe("opencode.async-inbox.goal")
  expect(Object.keys(GoalFork.Definition.methods).sort()).toEqual(["read", "set"])
  expect(GoalFork.Definition.events).toEqual({})
  expect(GoalFork.Definition.methods.read.input.required).toEqual(["sessionID", "goalID", "status", "updatedAt"])
  expect(GoalFork.Definition.methods.set.input.required).toEqual(["capability", "sessionID", "objective", "expected", "setter"])
  expect(GoalFork.Definition.methods.set.input.additionalProperties).toBe(false)
  expect(GoalFork.Definition.methods.set.input.properties.setter.additionalProperties).toBe(false)
  expect(GoalFork.Definition.methods.set.input.properties.setter.required).toEqual(["sessionID", "messageID", "toolCallID"])
})
