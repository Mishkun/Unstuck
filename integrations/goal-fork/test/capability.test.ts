import { expect, test } from "bun:test"
import { goalForkCapability, validGoalForkCapability } from "../src/capability"

test("process capability is stable, high entropy, and rejects other values", () => {
  const capability = goalForkCapability()
  expect(capability).toHaveLength(43)
  expect(goalForkCapability()).toBe(capability)
  expect(validGoalForkCapability(capability)).toBe(true)
  expect(validGoalForkCapability("x".repeat(capability.length))).toBe(false)
  expect(validGoalForkCapability("short")).toBe(false)
})
