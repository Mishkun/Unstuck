import { expect, test } from "bun:test"
import type { Session } from "@opencode/schema/session"
import type { SessionMessage } from "@opencode/schema/session-message"
import { completedTurn } from "../src/idle/turn"

type Message = typeof SessionMessage.Info.Encoded
type Synthetic = Extract<Message, { type: "synthetic" }>

const session: typeof Session.Info.Encoded = {
  id: "ses_fixture", projectID: "global", location: { directory: "/fixture" },
  time: { created: 1, updated: 8, busy: 5, idle: 8 },
  cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  outcome: "succeeded",
}
const user = {
  id: "msg_user", type: "user", text: "Run the fixture.", time: { created: 1 },
} satisfies Message
const final = {
  id: "msg_final", type: "assistant", agent: "fixture",
  model: { providerID: "fixture", id: "fixture" },
  time: { created: 6, completed: 7 }, finish: "stop",
  content: [{ type: "text", text: "Fixture finished." }],
} satisfies Message
const idle = {
  id: "msg_idle", type: "idle", outcome: "succeeded", time: { created: 8 },
} satisfies Message

const codemode: Synthetic = {
  id: "msg_background", type: "synthetic", time: { created: 5 },
  description: "Script", metadata: { source: "codemode", jobID: "cm_fixture", state: "completed" },
  text: '<background-result kind="codemode" id="cm_fixture" state="completed">\nFixture output.\n</background-result>',
}
const steer: Synthetic = {
  id: "msg_steer", type: "synthetic", time: { created: 5 }, text: "Steer to the next fixture.",
}
const subagent: Synthetic = {
  id: "msg_subagent", type: "synthetic", time: { created: 5 },
  description: "Fixture worker",
  text: '<background-result kind="subagent" sessionID="ses_child" state="succeeded" description="Fixture worker">\nFixture output.\n</background-result>',
  metadata: { source: "subagent", childID: "ses_child", agent: "fixture", state: "succeeded" },
}

for (const [label, input] of [
  ["Code Mode-shaped notification with caller-writable metadata", codemode],
  ["Code Mode-shaped text alone", { ...codemode, metadata: undefined }],
  ["steer", steer],
  ["subagent", subagent],
  ["unrelated synthetic", { ...steer, text: "Fixture notification.", metadata: { source: "fixture" } }],
] as const) {
  test(`synthetic-only execution ignores ${label}`, () => {
    expect(completedTurn(session, [input, final, idle])).toBeUndefined()
  })
}

test("background notifications after idle cannot borrow the previous execution's user input", () => {
  const previousFinal = { ...final, id: "msg_previous_final", time: { created: 2, completed: 3 } }
  const previousIdle = { ...idle, id: "msg_previous_idle", time: { created: 4 } }
  expect(completedTurn(session, [user, previousFinal, previousIdle, codemode, steer, final, idle])).toBeUndefined()
})

test("a current user prompt or linked inbox reply still makes the turn eligible", () => {
  expect(completedTurn(session, [codemode, user, final, idle])?.id).toBe(final.id)
  const reply: Synthetic = {
    ...steer, id: "msg_reply", text: "Use the fixture.",
    metadata: { source: "opencode-async-inbox", replyID: "msg_reply", threadID: "fixture-thread" },
  }
  expect(completedTurn(session, [reply, codemode, final, idle])?.replies).toEqual([
    { threadID: "fixture-thread", replyID: "msg_reply" },
  ])
})
