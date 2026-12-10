import { z } from "zod"
import { goalOutcomeSchema } from "../inbox/cards"
import { GoalFork } from "../../integrations/goal-fork/src/rpc"

export { GoalFork } from "../../integrations/goal-fork/src/rpc"

const goal = z.object({
  id: z.string(),
  objective: z.string(),
  status: z.enum(["active", "paused", "complete"]),
  reason: z.string().optional(),
  rounds: z.number().finite(),
  maxRounds: z.number().finite(),
  stalls: z.number().finite().optional(),
  boot: z.string(),
  updatedAt: z.number().finite(),
})
const setter = z.strictObject({
  source: z.literal("pj.workspace.server/goal.manage"),
  sessionID: z.string().regex(/^ses_[A-Za-z0-9]+$/).max(128),
  messageID: z.string().min(1),
  toolCallID: z.string().min(1),
  setAt: z.number().finite().nonnegative(),
})

/** Runtime validation complements the fork's portable JSON-schema RPC output. */
export const goalReadResultSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("tool"), goal, setter, outcome: goalOutcomeSchema.optional() }),
  z.strictObject({ kind: z.literal("native"), goal, setter: z.null(), outcome: goalOutcomeSchema.optional() }),
  z.strictObject({ kind: z.literal("legacy"), goal, outcome: goalOutcomeSchema.optional() }),
])

export type GoalReadResult = z.infer<typeof goalReadResultSchema>
export type GoalReadInput = {
  sessionID: string
  goalID: string
  status: "active" | "paused" | "complete"
  updatedAt: number
}
export type GoalLookup =
  | { kind: "absent" }
  | { kind: "result"; result: GoalReadResult | null }
export type GoalReader = (input: GoalReadInput) => Promise<GoalLookup>

export function parseGoalReadResult(value: unknown): GoalReadResult | null {
  return value === null ? null : goalReadResultSchema.parse(value)
}

// Keep the canonical definition referenced here so callers cannot accidentally
// register or call a different RPC id while narrowing its unknown output.
export const goalForkDefinition = GoalFork.Definition
