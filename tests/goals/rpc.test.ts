import { expect, test } from "bun:test"
import { Effect } from "effect"
import { fileURLToPath } from "node:url"
import { deliverGoalNotice, readGoalAttribution } from "../../src/plugin/adapters"
import { GoalFork, parseGoalReadResult, type GoalReadInput } from "../../src/goals/rpc"
import type { GoalDelivery } from "../../src/goals/service"

const input: GoalReadInput = { sessionID: "ses_leaf", goalID: "goal-1", status: "paused", updatedAt: 110 }
const goal = {
  id: "goal-1", objective: "Finish the leaf goal", status: "paused" as const,
  reason: "Need a decision", rounds: 1, maxRounds: 50, boot: "test-boot", updatedAt: 110,
}
const outcome = { headline: "Verified implementation", verified: ["Unit test passed"], unconfirmed: [] }

const activeFork = [{ id: GoalFork.Definition.id, state: { status: "active" } }]
function readerReturning(result: unknown) {
  return readGoalAttribution({
    plugin: { list: () => Effect.succeed({ data: activeFork }) },
    rpc: () => ({ read: () => Effect.succeed(result) }),
  } as any)
}

test("canonical RPC read narrows native, tool and legacy results with reviewer outcome", async () => {
  expect(GoalFork.Definition.id).toBe("opencode.async-inbox.goal")
  const native = { kind: "native", goal, setter: null, outcome }
  const tool = {
    kind: "tool", goal, outcome,
    setter: {
      source: "pj.workspace.server/goal.manage", sessionID: "ses_setter",
      messageID: "msg_set", toolCallID: "call_set", setAt: 100,
    },
  }
  expect(parseGoalReadResult(native)).toEqual(native)
  expect(parseGoalReadResult(tool)).toEqual(tool)
  expect(parseGoalReadResult({ kind: "legacy", goal })).toEqual({ kind: "legacy", goal })
  expect(parseGoalReadResult(null)).toBeNull()
  expect(() => parseGoalReadResult({ kind: "native", goal, setter: "ses_guessed" })).toThrow()
  expect((await readerReturning(native)(input)).kind).toBe("result")
  expect(await readerReturning(null)(input)).toEqual({ kind: "result", result: null })
})

test("plugin absence selects legacy; every installed-fork lookup failure propagates", async () => {
  let called = 0
  const absent = readGoalAttribution({
    plugin: { list: () => Effect.succeed({ data: [] }) },
    rpc: () => ({ read: () => { called++; return Effect.succeed(null) } }),
  } as any)
  expect(await absent(input)).toEqual({ kind: "absent" })
  expect(called).toBe(0)

  const reader = (failure: unknown) => readGoalAttribution({
    plugin: { list: () => Effect.succeed({ data: activeFork }) },
    rpc: () => ({ read: () => Effect.fail(failure) }),
  } as any)
  await expect(reader({ type: "rpc.method_not_found", message: "Old fork" })(input))
    .rejects.toMatchObject({ type: "rpc.method_not_found" })
  await expect(reader({ type: "rpc.internal", message: "Lookup failed" })(input))
    .rejects.toMatchObject({ type: "rpc.internal" })
  await expect(reader({ type: "rpc.unavailable", message: "Registration race" })(input))
    .rejects.toMatchObject({ type: "rpc.unavailable" })

  const failed = readGoalAttribution({
    plugin: { list: () => Effect.succeed({ data: [{
      source: { type: "package", target: "opencode-async-inbox-goal-fork" },
      state: { status: "failed" },
    }] }) },
    rpc: () => ({ read: () => { called++; return Effect.succeed(null) } }),
  } as any)
  await expect(failed(input)).rejects.toThrow("fork is not active")
  expect(called).toBe(0)

  const localFailed = readGoalAttribution({
    plugin: { list: () => Effect.succeed({ data: [{
      source: {
        type: "local",
        path: fileURLToPath(new URL("../../integrations/goal-fork", import.meta.url)),
      },
      state: { status: "failed" },
    }] }) },
    rpc: () => ({ read: () => { called++; return Effect.succeed(null) } }),
  } as any)
  await expect(localFailed(input)).rejects.toThrow("fork is not active")
  expect(called).toBe(0)
})

test("native goal delivery uses the verified setter and stable queue message envelope", async () => {
  const calls: any[] = []
  const deliver = deliverGoalNotice({
    session: { synthetic: (value: unknown) => { calls.push(value); return Effect.succeed({}) } },
  } as any)
  const delivery: GoalDelivery = {
    sessionID: "ses_setter",
    id: "msg_stable_revision",
    text: "Native goal paused in session ses_leaf.",
    description: "Native goal paused",
    delivery: "queue",
    metadata: {
      source: "opencode-async-inbox/goal", goalID: "goal-1", ownerSessionID: "ses_leaf",
      status: "paused", updatedAt: 110, setterMessageID: "msg_set", setterToolCallID: "call_set",
    },
  }
  await deliver(delivery)
  expect(calls).toHaveLength(1)
  expect(calls[0]).toMatchObject(delivery)
  expect("resume" in calls[0]).toBe(false)
})
