import { expect, test } from "bun:test"
import { queueHeads } from "../../src/inbox/queue"
import type { Message } from "../../src/inbox/model"

const row = (messageID: string, threadID = '["local","thread","one"]', createdAt = 1): Message => ({
  messageID, threadID, createdAt, sessionID:"same-session", revision:1,
  priority:"info", disposition:"open", body:messageID,
})

test("explicit qualified thread identity, immutable heads, deterministic ties and independent cards", () => {
  const first = row("a"), tied = row("b")
  const remote = row("remote", '["remote","thread","one"]')
  const separate = row("separate", "another-thread")
  const unknown = [row("missing-a", ""), row("missing-b", "")]
  const actions = (["question", "decision", "review", "checklist"] as const).map(kind =>
    ({...row(kind), card:{kind, brief:kind}} as Message))
  const priorities = (["ack", "async", "blocking"] as const).map(priority =>
    ({...row(priority), priority, card:{kind:"fyi" as const, brief:priority}}))
  const unavailable = {...row("unavailable-review"), queueIndependent:true, card:{kind:"fyi" as const, brief:"unavailable"}}
  const input = [tied, first, remote, separate, unavailable, ...unknown, ...actions, ...priorities]
  const before = structuredClone(input)
  const heads = queueHeads(input)
  expect(heads).toHaveLength(input.length - 1)
  expect(heads).toContain(first)
  expect(heads).not.toContain(tied)
  expect(new Set(queueHeads([...input].reverse()))).toEqual(new Set(heads))
  expect(input).toEqual(before)
})
