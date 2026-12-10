// Isolated macOS/OpenCode round trip: bun tests/projects/settlement-private.ts
import assert from "node:assert/strict"
import { mkdir, readFile, realpath, writeFile } from "node:fs/promises"
import { join, resolve } from "node:path"
import { connect } from "../../src/inbox/client"
import { projectWorkStore, workStatus } from "../../src/projects/work"
import { withFormsService } from "../forms/isolated"

const path = "projects/build-report"
let messageID = ""
await withFormsService(async ({ root, endpoint, client, toolOutputs }) => {
  const vault = join(await realpath(root), "vault")
  const note = join(vault, path, "README.md")
  await mkdir(join(vault, path), { recursive: true })
  assert.equal(await Bun.spawn(["git", "init", "-q", vault]).exited, 0)
  const connection = await connect(vault, endpoint)
  await connection.list()
  const session = await client.session.create({
    location: { directory: vault }, title: "Synthetic captain", model: { providerID: "local", id: "fake-model" },
  })
  const evidence = `---\ntype: project\ntitle: Build report\nstatus: in-progress\nareas: []\nopencode_sessions: ["[${session.id}](raycast://script-commands/opencode-session?arguments=${session.id})"]\nupdated: 2026-12-01\n---\n`
  await writeFile(note, evidence)
  await mkdir(join(vault, "projects/other"))
  await writeFile(join(vault, "projects/other/README.md"), evidence.replace("Build report", "Other work"))
  const wait = () => client.experimental.session.wait({ sessionID: session.id }, { signal: AbortSignal.timeout(15000) })
  const prompt = async (text: string) => {
    await client.session.prompt({ sessionID: session.id, delivery: "queue", text })
    await wait()
  }
  const store = projectWorkStore(vault, join(root, "state/opencode-async-inbox/projects"))
  const state = () => workStatus(store.all().get(path), "in-progress")
  await prompt("ASK_SETTLEMENT")
  const items = await connection.list()
  const decision = items.find(row => row.body === "Build report — is it done?")
  assert(decision, `Settlement decision missing; tool output: ${JSON.stringify(toolOutputs)}`)
  assert.equal(decision.priority, "async")
  assert(decision.card?.kind === "decision" && "choices" in decision.card)
  assert.deepEqual(decision.card.choices.map(({ label }) => label), ["Yes, it is done", "Not yet", "Drop it"])
  assert.equal(decision.card.recommendation, "Yes, it is done — Not yet was considered; the checked totals match.")
  assert(!decision.card.brief.includes(path))
  messageID = decision.messageID
  await prompt("APPLY_SETTLEMENT")
  assert(toolOutputs.some(output => output.includes("awaiting_owner")))
  assert.equal(state(), "active")
  const reply = await connection.reply(messageID, {
    kind: "answer", choice: "Yes, it is done", text: "", requestID: "synthetic-owner-reply",
  })
  assert.equal(reply.status, "admitted")
  await wait()
  await prompt("APPLY_SETTLEMENT")
  assert(toolOutputs.some(output => output.includes('"outcome":"done"')))
  assert.equal(state(), "done")
  assert.equal(store.all().has("projects/other"), false)
  assert.equal(await readFile(note, "utf8"), evidence)
  await prompt("APPLY_SETTLEMENT")
  assert(toolOutputs.some(output => output.includes('"replayed":true')))
  assert.equal(state(), "done")
  console.log("PASS: native tools published the ordinary async decision, refused early apply, applied the admitted owner choice, and replayed the same receipt.")

  await prompt("ASK_BUNDLE")
  const bundle = (await connection.list()).find(row => row.body === "Choose review settings")
  assert(bundle, "Bundle missing from the private queue")
  const first = { revision: bundle.revision, requestID: "bundle-first", answers: [{ key: "color", value: "blue" }] }
  const sent = await connection.sendQuestions(bundle.messageID, first)
  assert.equal(sent.status, "admitted")
  assert.equal(typeof sent.deliveredAt, "number")
  assert.deepEqual(await connection.sendQuestions(bundle.messageID, first), sent)
  const progress = await connection.getQuestions(bundle.messageID)
  assert.equal(progress.disposition, "open")
  assert.deepEqual(progress.answers, [{ key: "color", value: "blue", status: "admitted", deliveredAt: sent.deliveredAt }])
  const partial = (await connection.history(bundle.threadID)).find(row => row.activity?.type === "reply")?.activity
  assert(partial?.type === "reply")
  assert.equal(partial.reply.questionBundle, true)
  assert.equal(partial.reply.text, "Choose a color: Blue")
  assert.equal(partial.reply.deliveredAt, sent.deliveredAt)
  const last = await connection.sendQuestions(bundle.messageID, {
    revision: bundle.revision, requestID: "bundle-last", answers: [{ key: "note", value: "Use a neutral palette.", custom: true }],
  })
  assert.equal(last.status, "admitted")
  const completed = await connection.getQuestions(bundle.messageID)
  assert.equal(completed.disposition, "answered")
  assert.deepEqual(completed.answers[0], progress.answers[0])
  console.log("PASS: private bundle kept a stable timed receipt, formatted partial history, and closed after the remaining answer.")
}, resolve(import.meta.dir, "../.."), undefined, {
  selectTool(prompt, tools) {
    const text = JSON.stringify(prompt)
    if (text?.includes("ASK_SETTLEMENT")) {
      const name = "inbox_project_settlement"
      assert(tools.includes(name))
      return { name, args: { path, requestID: "verified", work: "Build report", recommend: "done",
        recommendation: "Not yet was considered; the checked totals match.",
        doneWhen: "Totals match.", checked: "Totals match the test export.", notChecked: "Live rollout." } }
    }
    if (text?.includes("APPLY_SETTLEMENT")) {
      const name = "inbox_apply_project_settlement"
      assert(tools.includes(name))
      return { name, args: { messageID } }
    }
    if (text?.includes("ASK_BUNDLE")) {
      const name = "inbox_publish"
      assert(tools.includes(name))
      return { name, args: {
        requestID: "review-settings", priority: "async", body: "Choose review settings",
        card: { kind: "decision", brief: "Two review settings.", questions: [
          { key: "color", title: "Choose a color", options: [{ label: "Blue", value: "blue" }, { label: "Red", value: "red" }] },
          { key: "note", title: "Add review guidance" },
        ] },
      } }
    }
  },
})
