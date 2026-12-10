import type { Card, Publish } from "../../src/inbox/model"

export const decision = {
  kind: "decision", brief: "A queued answer shows that the session received it. It does not show whether the session finished.\n\nWhen a session goes quiet, the person currently has to open it and inspect the conversation.",
  recommendation: "Keep the thread visible without counting it as a pending action.",
  choices: [
    {label: "Keep the thread visible", consequence: "A missing result remains visible until an update arrives."},
    {label: "Move it to history", consequence: "A shorter queue can hide sessions that never follow up."},
  ],
} satisfies Card

export const publication: Publish = { requestID: "quiet-session-policy", priority: "async",
  body: "When a session goes quiet after receiving your answer, what should remain visible?", card: decision }
