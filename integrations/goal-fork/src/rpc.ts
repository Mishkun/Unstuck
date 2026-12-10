import { Rpc } from "@opencode/plugin/rpc"
import type { Goal } from "@opencode/schema/goal"

export const GOAL_FORK_RPC_ID = "opencode.async-inbox.goal" as const

const sessionID = { type: "string", minLength: 5, maxLength: 128 } as const
const status = { type: "string", enum: ["active", "paused", "complete"] } as const
const goalVersion = {
  type: "object",
  properties: { goalID: { type: "string", minLength: 1 }, status, updatedAt: { type: "number", minimum: 0 } },
  required: ["goalID", "status", "updatedAt"],
  additionalProperties: false,
} as const
const outcome = {
  type: "object",
  properties: {
    headline: { type: "string" },
    verified: { type: "array", items: { type: "string" } },
    unconfirmed: { type: "array", items: { type: "string" } },
    blocking: {
      type: "object",
      properties: {
        criterion: { type: "string" },
        needed: { type: "string" },
        from: { type: "string" },
      },
      required: ["criterion", "needed", "from"],
      additionalProperties: false,
    },
  },
  required: ["headline", "verified", "unconfirmed"],
  additionalProperties: false,
} as const
const goal = { type: "object", additionalProperties: true } as const
const setter = {
  type: "object",
  properties: {
    source: { type: "string", const: "pj.workspace.server/goal.manage" },
    sessionID,
    messageID: { type: "string", minLength: 1 },
    toolCallID: { type: "string", minLength: 1 },
    setAt: { type: "number", minimum: 0 },
  },
  required: ["source", "sessionID", "messageID", "toolCallID", "setAt"],
  additionalProperties: false,
} as const
const toolResult = {
  type: "object",
  properties: { kind: { type: "string", const: "tool" }, goal, setter, outcome },
  required: ["kind", "goal", "setter"],
  additionalProperties: false,
} as const
const nativeResult = {
  type: "object",
  properties: {
    kind: { type: "string", const: "native" },
    goal,
    setter: { type: "null" },
    outcome,
  },
  required: ["kind", "goal", "setter"],
  additionalProperties: false,
} as const
const legacyResult = {
  type: "object",
  properties: { kind: { type: "string", const: "legacy" }, goal, outcome },
  required: ["kind", "goal"],
  additionalProperties: false,
} as const

export type GoalVersion = {
  goalID: string
  status: Goal.State["status"]
  updatedAt: number
}

export type GoalOutcome = {
  headline: string
  verified: readonly string[]
  unconfirmed: readonly string[]
  blocking?: {
    criterion: string
    needed: string
    from: string
  }
}

export type ToolSetter = {
  source: "pj.workspace.server/goal.manage"
  sessionID: string
  messageID: string
  toolCallID: string
  setAt: number
}

export type ReadResult =
  | { kind: "tool"; goal: Goal.State; setter: ToolSetter; outcome?: GoalOutcome }
  | { kind: "native"; goal: Goal.State; setter: null; outcome?: GoalOutcome }
  | { kind: "legacy"; goal: Goal.State; outcome?: GoalOutcome }

export type SetInput = {
  capability: string
  sessionID: string
  objective: string
  expected: GoalVersion | null
  setter: {
    sessionID: string
    messageID: string
    toolCallID: string
  }
}

/** Public contract for the fork's exact-version attribution read and atomic tool set. */
export const GoalFork = {
  Definition: Rpc.define({
    id: GOAL_FORK_RPC_ID,
    methods: {
      read: {
        input: {
          type: "object",
          properties: { sessionID, goalID: { type: "string", minLength: 1 }, status, updatedAt: { type: "number", minimum: 0 } },
          required: ["sessionID", "goalID", "status", "updatedAt"],
          additionalProperties: false,
        },
        output: { anyOf: [toolResult, nativeResult, legacyResult, { type: "null" }] },
      },
      set: {
        input: {
          type: "object",
          properties: {
            capability: { type: "string", minLength: 32, maxLength: 256 },
            sessionID,
            objective: { type: "string", minLength: 1, maxLength: 4_000 },
            expected: { anyOf: [goalVersion, { type: "null" }] },
            setter: {
              type: "object",
              properties: {
                sessionID,
                messageID: { type: "string", minLength: 1 },
                toolCallID: { type: "string", minLength: 1 },
              },
              required: ["sessionID", "messageID", "toolCallID"],
              additionalProperties: false,
            },
          },
          required: ["capability", "sessionID", "objective", "expected", "setter"],
          additionalProperties: false,
        },
        output: toolResult,
      },
    },
    events: {},
  }),
} as const
