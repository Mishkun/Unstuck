import { Rpc } from "@opencode/plugin/rpc"
import { z } from "zod"

export const handoffRecord = z.object({
  sessionID: z.string(), turnID: z.string(), reminderID: z.string(), since: z.number(),
  state: z.enum(["checking", "unavailable", "skipped", "awaiting-result", "publish-pending", "published", "reminder-pending", "reminded", "resolved", "missing"]),
  kind: z.enum(["ask", "result", "final"]).optional(), reason: z.string().optional(), evidence: z.string().optional(),
  replies: z.array(z.object({ threadID: z.string(), replyID: z.string() })),
})
export const GuardRpc = Rpc.define({
  id: "idle_handoff",
  methods: {
    status: {
      input: z.object({ sessionID: z.string().min(1), after: z.string().optional() }),
      output: z.object({ enabled: z.boolean(), items: z.array(handoffRecord), next: z.string().optional() }),
    },
  },
  events: {},
})
