import { expect, test } from "bun:test"
import { cardSchema, validateCard, type GoalCard } from "../../src/inbox/cards"
import { publishInput } from "../../src/plugin/rpc"

const outcome = {
  headline: "The release is ready for a target decision",
  verified: ["The focused test passed", "The report names its evidence"],
  unconfirmed: ["Production has not been checked"],
  blocking: {
    criterion: "A supported deployment target is selected",
    needed: "Choose staging or production",
    from: "The releasing session",
  },
}

const paused: GoalCard = {
  kind: "goal",
  status: "paused",
  goalID: "goal-release",
  objective: "Release the verified change",
  reason: "A deployment target is required",
  outcome,
  brief: "The release is paused pending a deployment target.",
}

test("goal cards validate their complete wire shape through the publish RPC", () => {
  const input = publishInput.parse({
    requestID: "goal-transition/release",
    priority: "blocking",
    body: "Goal paused: choose a deployment target",
    card: paused,
  })
  expect(input.card).toEqual(paused)
  expect(cardSchema.parse(paused)).toEqual(paused)
  expect(() => validateCard(paused, "blocking", "Goal paused")).not.toThrow()

  const complete: GoalCard = {
    kind: "goal",
    status: "complete",
    goalID: "goal-release",
    objective: "Release the verified change",
    outcome: { headline: "Released", verified: ["Staging checks passed"], unconfirmed: [] },
    brief: "The goal completed.",
  }
  expect(() => validateCard(complete, "info", "Goal complete")).not.toThrow()
})

test("goal status determines the only valid inbox priority", () => {
  for (const priority of ["info", "async", "ack"] as const)
    expect(() => validateCard(paused, priority, "Goal paused")).toThrow("goal paused card requires priority blocking")
  expect(() => validateCard({ ...paused, status: "complete" }, "blocking", "Goal complete"))
    .toThrow("goal complete card requires priority info")
})

test("goal cards allow compact fallback without brief or outcome", () => {
  const compact: GoalCard = {
    kind: "goal", status: "paused", goalID: "goal-legacy", objective: "Finish legacy work",
  }
  expect(cardSchema.parse(compact)).toEqual(compact)
  expect(() => validateCard(compact, "blocking", "Native goal paused")).not.toThrow()
})

test("goal cards reject legacy status, missing outcome evidence and unknown fields", () => {
  expect(cardSchema.safeParse({ ...paused, status: "active" }).success).toBe(false)
  const { verified: __, ...missingVerified } = outcome
  expect(cardSchema.safeParse({ ...paused, outcome: missingVerified }).success).toBe(false)
  expect(cardSchema.safeParse({ ...paused, outcome: { ...outcome, guessed: true } }).success).toBe(false)
  expect(cardSchema.safeParse({ ...paused, setterSessionID: "ses_guessed" }).success).toBe(false)
  expect(cardSchema.safeParse({ ...paused, goalID: "  " }).success).toBe(false)
  expect(cardSchema.safeParse({ ...paused, outcome: { ...outcome, verified: [""] } }).success).toBe(false)
})
