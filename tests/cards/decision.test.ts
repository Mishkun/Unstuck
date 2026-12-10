import { expect, test } from "bun:test"
import { z } from "zod"
import { Inbox } from "../../src/inbox/application"
import type { MessageRecord, Publish } from "../../src/inbox/model"
import { publishInput, updateInput } from "../../src/plugin/rpc"

import { decision as card, publication } from "./decision-fixture"

function fixture() {
  const rows = new Map<string, MessageRecord>()
  const inbox = new Inbox({
    get: async id => structuredClone(rows.get(id)), set: async r => { rows.set(r.messageID, structuredClone(r)) },
    async *all() { yield* rows.values() },
  }, async () => ({ sessionStatus: "known", projectStatus: "ok", title: "Inbox behavior", projects: [{ path: "projects/inbox", name: "Inbox" }] }))
  return { inbox }
}
test("one tool payload; original card identity survives revision and key reordering", async () => {
  expect(z.toJSONSchema(publishInput).properties).toHaveProperty("card")
  expect(publishInput.parse(publication)).toEqual(publication)
  const { inbox } = fixture()
  const ask = await inbox.publish("s1", publication)
  const revised = { ...card, recommendation: "Keep it until a same-thread FYI arrives." }
  await inbox.update("s1", ask.messageID, updateInput.parse({ messageID: ask.messageID, card: revised }))
  expect((await inbox.publish("s1", { ...publication, card: {
    choices: card.choices, recommendation: card.recommendation, brief: card.brief, kind: "decision",
  } })).card).toEqual(revised)
  await expect(inbox.publish("s1", { ...publication, card: revised })).rejects.toThrow("request ID")
  await expect(inbox.update("s1", ask.messageID, { priority: "info" })).rejects.toThrow("decision")
  expect((await inbox.update("s1", ask.messageID, { body: "What should remain visible?", priority: "blocking" })).card).toEqual(revised)
  expect((await inbox.publish("s1", { requestID: "legacy", priority: "info", body: "Plain update" }))).not.toHaveProperty("card")
})

test("bounded card fields, usable reviews, unique step IDs and correct merged priorities", async () => {
  const { inbox } = fixture()
  for (const invalid of [
    { ...publication, body: "Long\nparagraph" }, { ...publication, priority: "ack" },
    { ...publication, card: { ...card, brief: " ".repeat(20) } },
    { ...publication, card: { ...card, choices: [card.choices[0]!, card.choices[0]!] } },
    { ...publication, card: { kind: "review", brief: "Preview", url: "javascript:alert(1)" } },
    { ...publication, card: { kind: "checklist", brief: "Inspect", steps: [{ id: "x", label: "A" }, { id: "x", label: "B" }] } },
    { ...publication, card: { ...card, evidence: [{ kind: "video", caption: " ", source: "/fixture.mp4" }] } },
  ]) await expect(inbox.publish("s1", invalid as Publish)).rejects.toThrow()
  const ask = await inbox.publish("s1", publication)
  const fyi = await inbox.update("s1", ask.messageID, { card: { kind: "fyi", brief: "This decision was withdrawn." }, priority: "info" })
  expect(fyi.card?.kind).toBe("fyi")
})
