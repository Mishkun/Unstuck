import { expect, test } from "bun:test"
import { z } from "zod"
import { inspect, GuardFailure, type GuardPorts, type Handoff } from "../src/idle/guard"
import { classifierText, type Turn } from "../src/idle/turn"
import { captureTitle, capturePublication } from "../src/idle/capture"
import { agentPublishInput, publishInput } from "../src/plugin/rpc"
import { validateCard } from "../src/inbox/cards"

const original: Turn = { id: "assistant1", sessionID: "test-session", since: 1, finalText: "Which target do you want?", replies: [], nativeQuestion: false, stopped: false }
function fixture() {
  let turn: Turn | undefined = structuredClone(original)
  let coveredAsk = false
  const records = new Map<string, Handoff>(), published: { turnID: string; threads: string[] }[] = []
  const p: GuardPorts = {
    current: async () => turn,
    read: async id => records.has(id) ? structuredClone(records.get(id)!) : undefined,
    write: async r => { records.set(r.turnID, structuredClone(r)) },
    classify: async () => "ask",
    evidence: async (_turn, r) => ({ coveredAsk, missing: r.replies }),
    publish: async (r, missing) => { published.push({ turnID: r.turnID, threads: missing.map(m => m.threadID) }); coveredAsk = true },
  }
  return { p, records, published, setTurn(v: Turn | undefined) { turn = v }, cover() { coveredAsk = true } }
}

test("an uncovered ask is published once directly; duplicate idles add nothing", async () => {
  const f = fixture()
  await inspect(f.p); await inspect(f.p)
  expect(f.published).toEqual([{ turnID: original.id, threads: [] }])
  expect(f.records.get(original.id)?.state).toBe("published")
  expect(f.records.get(original.id)?.kind).toBe("ask")
})

test("a failed publication retries the same turn after restart", async () => {
  const f = fixture()
  let calls = 0
  f.p.publish = async () => { calls++; if (calls === 1) throw Error() }
  await inspect(f.p)
  expect(f.records.get(original.id)?.state).toBe("unavailable")
  await inspect(f.p)
  expect(calls).toBe(2)
  expect(f.records.get(original.id)?.state).toBe("published")
})

test("all-finals retry preserves its publication intent without classification", async () => {
  const f = fixture()
  f.p.classify = async () => { throw Error("unexpected classifier call") }
  const attempts: string[] = []
  f.p.publish = async item => {
    expect(f.records.get(item.turnID)?.state).toBe("publish-pending")
    attempts.push(`${item.sessionID}/${item.turnID}/${item.kind}`)
    if (attempts.length === 1) throw Error("publication unavailable")
  }
  await inspect(f.p, true)
  expect(f.records.get(original.id)?.state).toBe("unavailable")
  await inspect(f.p)
  await inspect(f.p, true)
  expect(attempts).toEqual(Array(2).fill(`${original.sessionID}/${original.id}/final`))
  expect(f.records.get(original.id)?.state).toBe("published")
})

test("all-finals keeps the privacy gate", async () => {
  const f = fixture()
  f.p.classify = async () => { throw Error("unexpected classifier call") }
  f.setTurn({ ...original, finalText: "fixture ".repeat(1100) })
  await inspect(f.p, true)
  expect(f.records.get(original.id)?.reason).toBe("assistant text withheld by privacy filter")
  expect(f.published).toEqual([])
})

test("optional, covered (agent already published), stopped, changed, unavailable Go: nothing published", async () => {
  for (const reason of ["optional", "covered", "stopped", "changed", "unavailable"]) {
    const f = fixture()
    if (reason === "covered") f.cover()
    if (reason === "stopped") f.setTurn({ ...original, stopped: true })
    f.p.classify = async () => {
      if (reason === "changed") f.setTurn(undefined)
      if (reason === "unavailable") throw new GuardFailure("exact model unavailable")
      return reason === "optional" ? "none" : "ask"
    }
    await inspect(f.p)
    expect(f.published.length).toBe(0)
    if (reason === "unavailable") expect(f.records.get(original.id)?.reason).toBe("exact model unavailable")
  }
})

test("a result after a delivered reply is captured into each missing thread; a posted result suppresses it", async () => {
  const f = fixture(), replies = [{ replyID: "reply-1", threadID: "thread-1" }]
  f.setTurn({ ...original, replies, finalText: "Finished the sample build." })
  f.p.classify = async () => "result"
  await inspect(f.p)
  expect(f.published).toEqual([{ turnID: original.id, threads: ["thread-1"] }])
  expect(f.records.get(original.id)?.kind).toBe("result")

  const g = fixture()
  g.setTurn({ ...original, replies, finalText: "Finished the sample build." })
  g.p.evidence = async () => ({ coveredAsk: false, missing: [] })
  await inspect(g.p)
  expect(g.records.get(original.id)?.state).toBe("resolved")
  expect(g.published.length).toBe(0)
})

test("a reply turn that neither asks nor reports stays a private awaiting-result record", async () => {
  const f = fixture()
  f.setTurn({ ...original, replies: [{ replyID: "reply-1", threadID: "thread-1" }] })
  f.p.classify = async () => "none"
  await inspect(f.p)
  expect(f.records.get(original.id)?.state).toBe("awaiting-result")
  expect(f.published.length).toBe(0)
})

test("records of the retired prompt flow and prompt replies are left alone", async () => {
  const f = fixture()
  for (const state of ["reminded", "missing"] as const) {
    f.records.set(original.id, { sessionID: original.sessionID, turnID: original.id, state, reminderID: "msg_x", replies: [], since: 1, kind: "ask" })
    await inspect(f.p)
    expect(f.records.get(original.id)?.state).toBe(state)
  }
  f.records.clear()
  f.setTurn({ ...original, id: "assistant2", reminderFor: original.id, reminderInputID: "msg_x" })
  await inspect(f.p)
  expect(f.records.size).toBe(0)
  expect(f.published.length).toBe(0)
})

test("capture title is the first plain sentence after headings, capped with an ellipsis", () => {
  expect(captureTitle("## Decision needed\n\n**Which fixture target** do you choose? Options: `a` or `b`.")).toBe("Which fixture target do you choose?")
  expect(captureTitle("\n\n# Title\n---\n- Pick [the plan](https://x.invalid) _today_. Then more.")).toBe("Pick the plan today.")
  expect(captureTitle("Сделано: опубликовал версию 1.2. Дальше — тесты.")).toBe("Сделано: опубликовал версию 1.2.")
  expect(captureTitle("```sh\nls\n```\nRun it now")).toBe("Run it now")
  const long = captureTitle("word ".repeat(80))
  expect(long.length).toBeLessThanOrEqual(120)
  expect(long.endsWith("…")).toBe(true)
  expect(captureTitle("## Only a heading")).toBe("Message from the session")
})

test("capture publications are valid cards with the marker; agents cannot set the marker", () => {
  const ask = capturePublication("## H\n\nShould I ship it?\n\nDetails.", "ask")
  expect(ask).toEqual({ priority: "async", body: "Should I ship it?", card: { kind: "question", brief: "## H\n\nShould I ship it?\n\nDetails.", origin: "capture" } })
  validateCard(ask.card, ask.priority, ask.body)
  const result = capturePublication("Done. All green.", "result")
  expect(result.priority).toBe("info")
  expect(result.card).toEqual({ kind: "fyi", brief: "Done. All green.", origin: "capture" })
  validateCard(result.card, result.priority, result.body)
  const raw = { requestID: "r", priority: "info", body: "x", card: { kind: "fyi", brief: "b", origin: "capture" } }
  expect(publishInput.parse(raw).card).toEqual(raw.card)
  expect(() => agentPublishInput.parse(raw)).toThrow()
  expect(JSON.stringify(z.toJSONSchema(agentPublishInput))).not.toContain("origin")
})

test("classifier boundary omits common sensitive spans and withholds credential-like strings", () => {
  expect(classifierText("May I inspect /home/example/file or https://example.invalid/x?")).toBe("May I inspect [path] or [link]")
  expect(classifierText("Ask at demo@example.invalid")).toBe("Ask at [email]")
  expect(classifierText("token=mock-only")).toBeUndefined()
})
