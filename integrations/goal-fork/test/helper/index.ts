import { Plugin } from "@opencode/plugin"
import { Rpc } from "@opencode/plugin/rpc"
import { goalForkCapability } from "../../src/capability"
import { GoalFork, type SetInput } from "../../src/rpc"

const set = GoalFork.Definition.methods.set.input
const properties = Object.fromEntries(Object.entries(set.properties).filter(([key]) => key !== "capability"))

export const TestGoalSet = {
  Definition: Rpc.define({
    id: "goal-fork.test.set",
    methods: {
      set: {
        input: {
          type: "object",
          properties,
          required: set.required.filter(key => key !== "capability"),
          additionalProperties: false,
        },
        output: GoalFork.Definition.methods.set.output,
      },
    },
    events: {},
  }),
} as const

// Disposable test only: invokes the protected method without exposing the
// process capability or registering a secret-extraction endpoint.
export default Plugin.define({
  id: "goal-fork.test.set",
  async setup(ctx) {
    await ctx.rpc.register(TestGoalSet.Definition, {
      set: async input => ctx.rpc(GoalFork.Definition).set({
        capability: goalForkCapability(),
        ...(input as Omit<SetInput, "capability">),
      }),
    })
  },
})
